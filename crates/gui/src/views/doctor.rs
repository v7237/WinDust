use egui::{CornerRadius, Frame, Margin, RichText, ScrollArea, Stroke, Ui};

use crate::present::describe_drift_item;
use crate::state::{GuiState, PendingConfirm};
use crate::theme::{self, BG_BASE, BORDER_SUBTLE, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Header actions for the `Doctor` view.
pub fn draw_header_actions(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let busy = state.is_busy();
    let drift_count = state.drift_count();
    let requires_admin = state
        .doctor_report
        .as_ref()
        .is_some_and(|r| r.requires_admin_to_fix);

    if theme::primary_button(ui, "Repair Drift", !busy && drift_count > 0).clicked() {
        state.pending_confirm = Some(PendingConfirm::RepairDrift {
            drift_count,
            requires_admin,
        });
    }

    if theme::secondary_button(ui, "Dry Run Fix", !busy && drift_count > 0).clicked() {
        queue.push(QueuedCmd::new(
            "Running doctor dry-run...",
            WorkerCmd::DoctorFix { dry_run: true },
        ));
    }

    if theme::secondary_button(ui, "Scan Drift", !busy).clicked() {
        queue.push(QueuedCmd::new(
            "Scanning system drift...",
            WorkerCmd::RefreshDoctor,
        ));
    }
}

/// Main body for the `Doctor` view (Hero health status banner + side-by-side Expected vs Actual diff cards).
pub fn draw(ui: &mut Ui, state: &mut GuiState, _queue: &mut Vec<QueuedCmd>) {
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
            if let Some(report) = &state.doctor_report {
                let hero_tone = if report.is_clean() {
                    Tone::Ok
                } else {
                    Tone::Warn
                };
                theme::banner_frame(hero_tone).show(ui, |ui| {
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
                theme::card_frame().show(ui, |ui| {
                    ui.label(
                        RichText::new("No doctor report yet. Click Scan Drift.")
                            .color(TEXT_MUTED),
                    );
                });
            }
        });
}

fn diff_value_box(ui: &mut Ui, label: &str, value: &str, tone: Tone) {
    Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(5))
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
