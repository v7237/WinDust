use egui::{Align, Button, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Stroke, Ui};
use windust_core::i18n;
use windust_winops::DriftGuardTrigger;

use crate::present::{
    describe_drift_item, format_drift_guard_status, format_drift_guard_trigger, tr,
};
use crate::state::{GuiState, PendingConfirm};
use crate::theme::{
    self, BG_BASE, BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Header actions for the `Doctor` view.
pub fn draw_header_actions(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let busy = state.is_busy();
    let s = i18n::strings(state.lang);
    let drift_count = state.drift_count();
    let requires_admin = state
        .doctor_report
        .as_ref()
        .is_some_and(|r| r.requires_admin_to_fix);

    if theme::primary_button(ui, s.action_repair, !busy && drift_count > 0).clicked() {
        state.pending_confirm = Some(PendingConfirm::RepairDrift {
            drift_count,
            requires_admin,
        });
    }

    if theme::secondary_button(ui, s.action_dry_run, !busy && drift_count > 0).clicked() {
        queue.push(QueuedCmd::new(
            tr(
                state.lang,
                "Running doctor dry-run...",
                "Ejecutando simulacion de reparacion...",
            ),
            WorkerCmd::DoctorFix { dry_run: true },
        ));
    }

    if theme::secondary_button(ui, s.action_refresh, !busy).clicked() {
        queue.push(QueuedCmd::new(
            tr(
                state.lang,
                "Scanning system drift...",
                "Escaneando desviaciones del sistema...",
            ),
            WorkerCmd::RefreshDoctor,
        ));
    }
}

/// Main body for the `Doctor` view (Hero health status banner, Drift Guard card, and Expected vs Actual diff cards).
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    ScrollArea::vertical()
        .id_salt("doctor_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if let Some(err) = &state.doctor_error {
                theme::banner_frame(Tone::Error).show(ui, |ui| {
                    ui.label(RichText::new(err).size(12.5).color(Tone::Error.fg()));
                });
                ui.add_space(10.0);
            }

            if let Some(fix) = &state.last_doctor_fix {
                let tone = if fix.warnings.is_empty() {
                    Tone::Ok
                } else {
                    Tone::Warn
                };
                theme::banner_frame(tone).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        theme::pill_badge(
                            ui,
                            if fix.dry_run {
                                "DRY-RUN FIX"
                            } else {
                                "REPAIR COMPLETED"
                            },
                            tone,
                        );
                        if let Some(id) = &fix.session_id {
                            ui.label(
                                RichText::new(format!("repair_session={id}"))
                                    .monospace()
                                    .size(11.0)
                                    .color(TEXT_SECONDARY),
                            );
                        }
                        if let Some(parent) = &fix.parent_apply_session_id {
                            ui.label(
                                RichText::new(format!("anchor_apply={parent}"))
                                    .monospace()
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                    });
                    ui.add_space(4.0);
                    let detail = if fix.dry_run {
                        format!(
                            "Dry-run: {} drift item(s) would be repaired.",
                            fix.report.drift_count()
                        )
                    } else {
                        format!("Repaired {} drift item(s).", fix.repaired_count)
                    };
                    ui.label(RichText::new(detail).size(12.0).color(TEXT_PRIMARY));
                    for warning in &fix.warnings {
                        ui.label(
                            RichText::new(format!("Warning: {warning}"))
                                .size(11.5)
                                .color(Tone::Warn.fg()),
                        );
                    }
                });
                ui.add_space(10.0);
            }

            // Hero Health Status Banner.
            if let Some(report) = state.doctor_report.clone() {
                let hero_tone = if report.is_clean() {
                    Tone::Ok
                } else {
                    Tone::Warn
                };
                let hero_resp = theme::banner_frame(hero_tone).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        if report.is_clean() {
                            theme::pill_badge(ui, "SYSTEM CLEAN", Tone::Ok);
                            ui.label(
                                RichText::new("Zero configuration drift detected")
                                    .size(14.5)
                                    .color(TEXT_PRIMARY)
                                    .strong(),
                            );
                        } else {
                            theme::pill_badge(
                                ui,
                                &format!("{} DRIFT ITEM(S)", report.drift_count()),
                                Tone::Warn,
                            );
                            ui.label(
                                RichText::new("Live Windows state diverged from active sessions")
                                    .size(14.5)
                                    .color(TEXT_PRIMARY)
                                    .strong(),
                            );
                        }
                        if report.requires_admin_to_fix {
                            theme::pill_badge(ui, "ADMIN REQUIRED TO FIX", Tone::Warn);
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        theme::metric_tile(
                            ui,
                            "SESSIONS CHECKED",
                            &report.checked_sessions.to_string(),
                            Tone::Neutral,
                        );
                        theme::metric_tile(
                            ui,
                            "DRIFT ITEMS",
                            &report.drift_count().to_string(),
                            if report.is_clean() {
                                Tone::Ok
                            } else {
                                Tone::Warn
                            },
                        );
                        if let Some(anchor) = &report.latest_apply_session_id {
                            theme::metric_tile(ui, "ANCHOR APPLY SESSION", anchor, Tone::Accent);
                        }
                    });
                });
                theme::paint_double_border_if_alert(ui, hero_resp.response.rect, hero_tone);

                ui.add_space(10.0);

                // Static ARPANET 1977 live audit topology schematic (0% idle CPU).
                crate::views::schematic::draw_doctor_topology_schematic(ui, state);
                ui.add_space(10.0);

                // Optional Drift Guard scheduled task card (\WinDust\DriftGuard, notify-only by default).
                draw_drift_guard_card(ui, state, queue);
                ui.add_space(12.0);

                if report.items.is_empty() {
                    theme::card_frame().show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Every applied registry policy, service state, IFEO rule, autostart entry, and managed app matches the active journal.",
                            )
                            .size(12.5)
                            .color(TEXT_SECONDARY),
                        );
                    });
                } else {
                    theme::section_header(
                        ui,
                        "CONFIGURATION DIFFS",
                        Some(&format!("{} item(s)", report.items.len())),
                    );
                    ui.add_space(5.0);

                    for item in &report.items {
                        let (kind_pill, title, expected, actual) = describe_drift_item(item);
                        theme::card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                theme::pill_badge(ui, kind_pill, Tone::Warn);
                                ui.label(
                                    RichText::new(title)
                                        .size(13.0)
                                        .color(TEXT_PRIMARY)
                                        .strong(),
                                );
                                if item.requires_admin() {
                                    theme::pill_badge(ui, "ADMIN", Tone::Warn);
                                }
                            });
                            ui.add_space(8.0);

                            // Side-by-side Expected vs Actual diff cards.
                            ui.columns(2, |cols| {
                                diff_value_box(&mut cols[0], "EXPECTED (DESIRED)", &expected, Tone::Ok);
                                diff_value_box(&mut cols[1], "ACTUAL (LIVE OS)", &actual, Tone::Error);
                            });
                        });
                        ui.add_space(6.0);
                    }
                }
            } else {
                draw_drift_guard_card(ui, state, queue);
                ui.add_space(10.0);
                theme::card_frame().show(ui, |ui| {
                    ui.label(
                        RichText::new("No doctor report yet. Click Scan Drift.")
                            .color(TEXT_MUTED),
                    );
                });
            }
        });
}

fn draw_drift_guard_card(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let busy = state.is_busy();
    let (status_label, status_tone) = format_drift_guard_status(state.drift_guard_status.as_ref());
    let is_enabled = state.drift_guard_status.as_ref().is_some_and(|s| s.enabled);

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(i18n::strings(state.lang).header_drift_guard)
                    .monospace()
                    .size(11.0)
                    .color(TEXT_SECONDARY)
                    .strong(),
            );
            theme::pill_badge(ui, status_label, status_tone);
            theme::pill_badge(ui, windust_core::DRIFT_GUARD_TASK_PATH, Tone::Neutral);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::micro_button(ui, "Refresh Status", false, !busy).clicked() {
                    queue.push(QueuedCmd::new(
                        "Checking Drift Guard...",
                        WorkerCmd::RefreshDriftGuard,
                    ));
                }
            });
        });

        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Optional lightweight scheduled task under \\WinDust\\DriftGuard that runs 'windust doctor' after Logon or Windows Update (Event ID 19). Operates in Notify-Only diagnostic mode by default.",
            )
            .size(11.5)
            .color(TEXT_SECONDARY),
        );

        if let Some(err) = &state.drift_guard_error {
            ui.add_space(4.0);
            ui.label(RichText::new(err).size(11.5).color(Tone::Error.fg()));
        }

        ui.add_space(8.0);
        theme::hairline_divider(ui);
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Trigger:")
                    .size(11.8)
                    .color(TEXT_SECONDARY)
                    .strong(),
            );
            for trigger in [
                DriftGuardTrigger::Logon,
                DriftGuardTrigger::WindowsUpdate,
                DriftGuardTrigger::Both,
            ] {
                let active = state.drift_guard_trigger == trigger;
                let fill = if active { theme::INVERT_BG } else { BG_SURFACE };
                let border = if active { theme::BORDER_HIGH } else { BORDER_SUBTLE };
                let text = if active { theme::INVERT_FG } else { TEXT_SECONDARY };
                if ui
                    .add_enabled(
                        !busy,
                        Button::new(
                            RichText::new(format_drift_guard_trigger(trigger))
                                .size(11.0)
                                .color(text)
                                .strong(),
                        )
                        .fill(fill)
                        .stroke(Stroke::new(1.0_f32, border))
                        .corner_radius(CornerRadius::ZERO),
                    )
                    .clicked()
                {
                    state.drift_guard_trigger = trigger;
                }
            }

            ui.add_space(12.0);
            ui.label(
                RichText::new("Auto-Fix (Opt-In):")
                    .size(11.8)
                    .color(if state.drift_guard_auto_fix {
                        Tone::Warn.fg()
                    } else {
                        TEXT_SECONDARY
                    })
                    .strong(),
            );
            theme::toggle_switch(ui, &mut state.drift_guard_auto_fix, !busy);
            if state.drift_guard_auto_fix {
                theme::pill_badge(ui, "MUTATES ON DRIFT", Tone::Warn);
            } else {
                theme::pill_badge(ui, "NOTIFY-ONLY DEFAULT", Tone::Ok);
            }
        });

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            let enable_label = if is_enabled {
                "Update Drift Guard"
            } else {
                "Enable Drift Guard"
            };
            if theme::primary_button(ui, enable_label, !busy).clicked() {
                let config = state.drift_guard_config();
                queue.push(QueuedCmd::new(
                    "Configuring Drift Guard...",
                    WorkerCmd::EnableDriftGuard { config },
                ));
            }
            if theme::secondary_button(ui, "Disable", !busy && is_enabled).clicked() {
                queue.push(QueuedCmd::new(
                    "Disabling Drift Guard...",
                    WorkerCmd::DisableDriftGuard,
                ));
            }
            if let Some(status) = &state.drift_guard_status {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("Report: {}", status.last_report_path.display()))
                            .monospace()
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );
                });
            }
        });
    });
}

fn diff_value_box(ui: &mut Ui, label: &str, value: &str, tone: Tone) {
    Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(label)
                    .monospace()
                    .size(10.0)
                    .color(TEXT_MUTED),
            );
            ui.add_space(2.0);
            ui.label(RichText::new(value).monospace().size(11.5).color(tone.fg()));
        });
}
