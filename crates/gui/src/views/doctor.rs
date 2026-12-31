use egui::{
    Align, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    Ui, Vec2,
};
use windust_core::i18n;
use windust_winops::DriftGuardTrigger;

use crate::present::{
    describe_drift_item, format_drift_guard_status, format_drift_guard_trigger, tr,
};
use crate::state::{GuiState, PendingConfirm};
use crate::theme::{
    self, BG_BASE, BG_SURFACE, BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Main body for `[F4] DOCTOR`: ARPANET 1977 Drift Audit Topology (double-line alert border when
/// drifted) + compact Doctor & Drift Guard console controls + dense Console Drift Table.
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let busy = state.is_busy();
    let lang = state.lang;
    let s = i18n::strings(lang);
    let drift_count = state.drift_count();
    let requires_admin = state
        .doctor_report
        .as_ref()
        .is_some_and(|r| r.requires_admin_to_fix);
    let is_guard_enabled = state.drift_guard_status.as_ref().is_some_and(|g| g.enabled);

    // 1. ARPANET 1977 Drift Audit Topology at the top (double-line alert frame when drifted!).
    let topo_resp = Frame::new()
        .fill(BG_BASE)
        .stroke(if drift_count > 0 {
            Stroke::new(1.5_f32, theme::BORDER_HIGH)
        } else {
            Stroke::NONE
        })
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(if drift_count > 0 {
            Margin::same(3)
        } else {
            Margin::same(0)
        })
        .show(ui, |ui| {
            crate::views::schematic::draw_doctor_topology_schematic(ui, state);
        });
    if drift_count > 0 {
        theme::paint_double_border_if_alert(ui, topo_resp.response.rect, Tone::Warn);
    }

    ui.add_space(6.0);

    // 2. Compact Doctor + Drift Guard Console Control Bar
    Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);

            // Row 1: Doctor Scan / Repair / Guard Install & Remove
            ui.horizontal_wrapped(|ui| {
                if theme::console_button(
                    ui,
                    tr(lang, "RUN DOCTOR", "ESCANEAR"),
                    drift_count == 0,
                    !busy,
                )
                .clicked()
                {
                    queue.push(QueuedCmd::new(
                        tr(
                            lang,
                            "Scanning system drift...",
                            "Escaneando desviaciones del sistema...",
                        ),
                        WorkerCmd::RefreshDoctor,
                    ));
                }

                if theme::console_button(
                    ui,
                    tr(lang, "REPAIR DRIFT", "REPARAR"),
                    drift_count > 0,
                    !busy && drift_count > 0,
                )
                .clicked()
                {
                    state.pending_confirm = Some(PendingConfirm::RepairDrift {
                        drift_count,
                        requires_admin,
                    });
                }

                if theme::console_button(ui, s.action_dry_run, false, !busy && drift_count > 0)
                    .clicked()
                {
                    queue.push(QueuedCmd::new(
                        tr(
                            lang,
                            "Running doctor dry-run...",
                            "Ejecutando simulacion de reparacion...",
                        ),
                        WorkerCmd::DoctorFix { dry_run: true },
                    ));
                }

                ui.label(
                    RichText::new("|")
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                );

                let guard_btn_lbl = if is_guard_enabled {
                    tr(lang, "UPDATE GUARD", "ACTUALIZAR GUARD")
                } else {
                    tr(lang, "INSTALL GUARD", "INSTALAR GUARD")
                };
                if theme::console_button(ui, guard_btn_lbl, false, !busy).clicked() {
                    let config = state.drift_guard_config();
                    queue.push(QueuedCmd::new(
                        "Configuring Drift Guard...",
                        WorkerCmd::EnableDriftGuard { config },
                    ));
                }

                if theme::console_button(
                    ui,
                    tr(lang, "REMOVE GUARD", "QUITAR GUARD"),
                    false,
                    !busy && is_guard_enabled,
                )
                .clicked()
                {
                    queue.push(QueuedCmd::new(
                        "Disabling Drift Guard...",
                        WorkerCmd::DisableDriftGuard,
                    ));
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(report) = &state.doctor_report {
                        if report.is_clean() {
                            theme::console_tag(ui, "SYSTEM CLEAN", Tone::Ok, false);
                        } else {
                            theme::console_tag(
                                ui,
                                &format!("{drift_count} DRIFT"),
                                Tone::Error,
                                false,
                            );
                        }
                        ui.label(
                            RichText::new(format!("SESSIONS:{}", report.checked_sessions))
                                .font(FontId::new(10.0, FontFamily::Monospace))
                                .color(TEXT_SECONDARY),
                        );
                    } else {
                        theme::console_tag(ui, "UNSCANNED", Tone::Neutral, false);
                    }
                });
            });

            theme::console_separator(ui);

            // Row 2: Drift Guard compact trigger & auto-fix options (`\WinDust\DriftGuard`)
            ui.horizontal_wrapped(|ui| {
                let (guard_lbl, guard_tone) =
                    format_drift_guard_status(state.drift_guard_status.as_ref());
                ui.label(
                    RichText::new("GUARD:")
                        .font(FontId::new(10.0, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                );
                theme::console_tag(ui, guard_lbl, guard_tone, false);

                ui.label(
                    RichText::new("TRIGGER:")
                        .font(FontId::new(10.0, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                );
                for trigger in [
                    DriftGuardTrigger::Logon,
                    DriftGuardTrigger::WindowsUpdate,
                    DriftGuardTrigger::Both,
                ] {
                    let active = state.drift_guard_trigger == trigger;
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(
                                RichText::new(format!(
                                    "[{}]",
                                    format_drift_guard_trigger(trigger).to_ascii_uppercase()
                                ))
                                .font(FontId::new(9.5, FontFamily::Monospace))
                                .color(if active {
                                    theme::INVERT_FG
                                } else {
                                    TEXT_SECONDARY
                                })
                                .strong(),
                            )
                            .fill(if active { theme::INVERT_BG } else { BG_BASE })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if active {
                                    theme::BORDER_HIGH
                                } else {
                                    BORDER_SUBTLE
                                },
                            ))
                            .corner_radius(CornerRadius::ZERO)
                            .min_size(Vec2::new(0.0, 18.0)),
                        )
                        .clicked()
                    {
                        state.drift_guard_trigger = trigger;
                    }
                }

                let mut auto_fix = state.drift_guard_auto_fix;
                if theme::console_checkbox(ui, &mut auto_fix, !busy, false).changed() {
                    state.drift_guard_auto_fix = auto_fix;
                }
                ui.label(
                    RichText::new(if state.drift_guard_auto_fix {
                        "AUTO-FIX (OPT-IN)"
                    } else {
                        "NOTIFY-ONLY"
                    })
                    .font(FontId::new(9.8, FontFamily::Monospace))
                    .color(if state.drift_guard_auto_fix {
                        TEXT_BRIGHT
                    } else {
                        TEXT_SECONDARY
                    }),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::micro_button(ui, "GUARD STAT", false, !busy).clicked() {
                        queue.push(QueuedCmd::new(
                            "Checking Drift Guard...",
                            WorkerCmd::RefreshDriftGuard,
                        ));
                    }
                });
            });
        });

    ui.add_space(6.0);

    // Optional error / fix report compact banners
    if let Some(err) = &state.doctor_error {
        theme::console_banner(ui, Tone::Error, "DOCTOR ERR", err);
        ui.add_space(4.0);
    }
    if let Some(err) = &state.drift_guard_error {
        theme::console_banner(ui, Tone::Error, "GUARD ERR", err);
        ui.add_space(4.0);
    }
    if let Some(fix) = &state.last_doctor_fix {
        let tone = if fix.warnings.is_empty() {
            Tone::Ok
        } else {
            Tone::Warn
        };
        let tag = if fix.dry_run {
            "DRY-RUN FIX"
        } else {
            "REPAIR DONE"
        };
        let msg = if fix.dry_run {
            format!(
                "Would repair {} drift item(s) (0 OS mutations).",
                fix.report.drift_count()
            )
        } else {
            format!(
                "Repaired {} drift item(s){}.",
                fix.repaired_count,
                fix.session_id
                    .as_deref()
                    .map(|id| format!(" | session={id}"))
                    .unwrap_or_default()
            )
        };
        theme::console_banner(ui, tone, tag, &msg);
        ui.add_space(4.0);
    }

    // 3. Dense Console Drift Table (`STATUS | ITEM | EXPECTED | ACTUAL`)
    let table_tone = if drift_count > 0 {
        Tone::Warn
    } else {
        Tone::Neutral
    };
    let table_tag = state.doctor_report.as_ref().map(|r| {
        if r.is_clean() {
            "0 DRIFT ITEMS".to_owned()
        } else if r.requires_admin_to_fix {
            format!("{} DRIFT | ADMIN REQUIRED", r.drift_count())
        } else {
            format!("{} DRIFT", r.drift_count())
        }
    });

    theme::console_pane_alert(
        ui,
        "DRIFT AUDIT TABLE",
        table_tag.as_deref(),
        table_tone,
        |ui| {
            let avail_w = ui.available_width();
            let val_w = if avail_w >= 820.0 { 170.0 } else { 120.0 };
            let status_w = 88.0_f32;

            theme::console_table_header(
                ui,
                &[
                    ("STATUS", status_w),
                    ("ITEM", 0.0),
                    ("EXPECTED", val_w),
                    ("ACTUAL", val_w),
                ],
            );

            let scroll_h = (ui.available_height() - 2.0).max(90.0);
            ScrollArea::vertical()
                .id_salt("doctor_drift_table_scroll")
                .auto_shrink([false, false])
                .max_height(scroll_h)
                .show(ui, |ui| {
                    let Some(report) = &state.doctor_report else {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("No doctor scan yet. Press [RUN DOCTOR] or [R].")
                                .font(FontId::new(10.5, FontFamily::Monospace))
                                .color(TEXT_MUTED),
                        );
                        return;
                    };

                    if report.items.is_empty() {
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "[OK] Zero configuration drift detected. Every applied registry policy, service, scheduled task, IFEO rule, power/DNS config, preset, and managed app matches the active WAL journal.",
                                )
                                .font(FontId::new(10.8, FontFamily::Monospace))
                                .color(TEXT_PRIMARY),
                            )
                            .wrap(),
                        );
                        ui.add_space(4.0);
                        if let Some(anchor) = &report.latest_apply_session_id {
                            theme::nfo_kv_line(ui, "ANCHOR APPLY", anchor, 14, false);
                        }
                        if let Some(dg) = &state.drift_guard_status {
                            theme::nfo_kv_line(
                                ui,
                                "GUARD TASK",
                                &dg.task_path,
                                14,
                                dg.enabled,
                            );
                            theme::nfo_kv_line(
                                ui,
                                "GUARD REPORT",
                                &dg.last_report_path.display().to_string(),
                                14,
                                false,
                            );
                        }
                        return;
                    }

                    let selected_key = egui::Id::new("doctor_selected_drift_idx");
                    let mut selected_idx: Option<usize> = ui.data(|d| d.get_temp(selected_key));

                    for (idx, item) in report.items.iter().enumerate() {
                        let (kind_pill, title, expected, actual) = describe_drift_item(item);
                        let focused = selected_idx == Some(idx);
                        let hover_detail = format!(
                            "{title}\nEXPECTED: {expected}\nACTUAL:   {actual}"
                        );

                        let row_resp = theme::console_row_frame(
                            ui,
                            focused,
                            false,
                            |ui, primary_fg, dim_fg| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(status_w, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_min_width(status_w);
                                        ui.set_max_width(status_w);
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        theme::console_tag(ui, kind_pill, Tone::Warn, focused);
                                        if item.requires_admin() {
                                            theme::console_tag(ui, "ADM", Tone::Error, focused);
                                        }
                                    },
                                );

                                let item_w =
                                    (ui.available_width() - val_w * 2.0 - 12.0).max(80.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(item_w, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_min_width(item_w);
                                        ui.set_max_width(item_w);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&title)
                                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                                    .color(primary_fg)
                                                    .strong(),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );

                                ui.allocate_ui_with_layout(
                                    Vec2::new(val_w, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_min_width(val_w);
                                        ui.set_max_width(val_w);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&expected)
                                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                                    .color(dim_fg),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );

                                ui.allocate_ui_with_layout(
                                    Vec2::new(val_w, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_min_width(val_w);
                                        ui.set_max_width(val_w);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&actual)
                                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                                    .color(primary_fg),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                            },
                        )
                        .on_hover_text(hover_detail);

                        if row_resp.clicked() {
                            selected_idx = Some(idx);
                        }
                    }

                    ui.data_mut(|d| d.insert_temp(selected_key, selected_idx));
                });
        },
    );
}
