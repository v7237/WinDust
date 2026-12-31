use egui::{
    Align, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    Ui, Vec2,
};
use windust_core::{Engine, i18n};
use windust_winops::MaintenanceTaskId;

use crate::present::tr;
use crate::state::GuiState;
use crate::theme::{
    self, BG_BASE, BG_SURFACE, BORDER_SUBTLE, STATUS_ERR, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;

/// Exact Windows command preview shown in the Maintenance Console Runner inspector.
fn command_preview_for(task: MaintenanceTaskId) -> &'static str {
    match task {
        MaintenanceTaskId::DismRestoreHealth => "dism.exe /Online /Cleanup-Image /RestoreHealth",
        MaintenanceTaskId::SfcScanNow => "sfc.exe /scannow",
        MaintenanceTaskId::NetworkReset => {
            "ipconfig /flushdns; netsh winsock reset; netsh int ip reset"
        }
        MaintenanceTaskId::WindowsUpdateCacheReset => {
            "stop wuauserv,bits -> rename SoftwareDistribution,catroot2 to .bak.<ts> -> restart"
        }
        MaintenanceTaskId::StoreAndWingetRepair => "winget source reset --force; wsreset.exe",
    }
}

/// Main body for `[F6] MAINT`: Split-Pane Console Runner.
/// Left = 5 non-destructive maintenance tools selectable list with exact command preview &
/// `[DRY-RUN]` `[RUN]` `[CANCEL]`; Right = monochrome terminal output buffer (`$ ...` streaming,
/// strict 0% idle CPU).
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let tasks = Engine::maintenance_tasks();
    let lang = state.lang;
    let s = i18n::strings(lang);
    let focused_id = state.focused_maintenance_task;
    let is_any_running = state.maintenance_running.is_some();
    let can_start = !state.is_busy() && !is_any_running;

    // 1. Top Compact Action & Status Bar
    Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);

                if let Some(running) = state.maintenance_running {
                    if theme::console_danger_button(ui, s.action_cancel, true).clicked() {
                        state.cancel_maintenance();
                    }
                    theme::console_tag(
                        ui,
                        &format!("RUNNING: {}", running.as_str().to_ascii_uppercase()),
                        Tone::Accent,
                        false,
                    );
                } else {
                    if theme::console_button(ui, s.action_dry_run, false, can_start).clicked() {
                        let cmd = state.start_maintenance_cmd(focused_id, true);
                        queue.push(QueuedCmd::new(
                            format!("Previewing {}...", focused_id.title()),
                            cmd,
                        ));
                    }
                    if theme::console_button(ui, s.action_run, true, can_start).clicked() {
                        let cmd = state.start_maintenance_cmd(focused_id, false);
                        queue.push(QueuedCmd::new(
                            format!("Running {}...", focused_id.title()),
                            cmd,
                        ));
                    }
                }

                ui.label(
                    RichText::new("|")
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                );

                let has_logs = !state.maintenance_logs.is_empty();
                if theme::console_button(ui, tr(lang, "COPY LOG", "COPIAR"), false, has_logs)
                    .clicked()
                {
                    let combined = state
                        .maintenance_logs
                        .iter()
                        .map(|entry| {
                            let stream = if entry.is_stderr { "ERR" } else { "OUT" };
                            format!("[{}:{}] {}", entry.task.as_str(), stream, entry.line)
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    ui.ctx().copy_text(combined);
                }
                if theme::console_button(ui, tr(lang, "CLEAR LOG", "LIMPIAR"), false, has_logs)
                    .clicked()
                {
                    state.clear_maintenance_logs();
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(res) = &state.last_maintenance_result {
                        let tone = if !res.succeeded {
                            Tone::Error
                        } else if res.reboot_recommended {
                            Tone::Warn
                        } else {
                            Tone::Ok
                        };
                        let code_str = res
                            .exit_code
                            .map(|c| format!(" EXIT:{c}"))
                            .unwrap_or_default();
                        theme::console_tag(
                            ui,
                            &format!("{}{code_str}", if res.succeeded { "OK" } else { "FAILED" }),
                            tone,
                            false,
                        );
                    } else {
                        ui.label(
                            RichText::new("CREATE_NO_WINDOW | NON-DESTRUCTIVE")
                                .font(FontId::new(9.8, FontFamily::Monospace))
                                .color(TEXT_MUTED),
                        );
                    }
                });
            });
        });

    ui.add_space(6.0);

    // Optional error / completion notice banner
    if let Some(err) = &state.maintenance_error {
        theme::console_banner(ui, Tone::Warn, "MAINT NOTICE", err);
        ui.add_space(4.0);
    } else if let Some(res) = &state.last_maintenance_result {
        let tone = if !res.succeeded {
            Tone::Error
        } else if res.reboot_recommended {
            Tone::Warn
        } else {
            Tone::Ok
        };
        let tag = if res.succeeded {
            if res.reboot_recommended {
                "DONE (REBOOT REC)"
            } else {
                "COMPLETED"
            }
        } else {
            "FAILED"
        };
        theme::console_banner(
            ui,
            tone,
            tag,
            &format!("{}: {}", res.task.title(), res.summary),
        );
        ui.add_space(4.0);
    }

    // 2. Split-Pane Console Runner: Left = Tool List + Command Inspector, Right = Monochrome Terminal Output
    let avail = ui.available_size();
    let gap = 6.0_f32;
    let pane_h = avail.y.max(170.0);
    let left_w = ((avail.x - gap) * 0.43).clamp(275.0, 420.0);
    let right_w = (avail.x - gap - left_w).max(260.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;

        // LEFT PANE: 5 Tools List + Focused Command Preview
        ui.allocate_ui_with_layout(
            Vec2::new(left_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                theme::console_pane(ui, "MAINTENANCE TOOLS", Some("5 TOOLS"), |ui| {
                    theme::console_table_header(
                        ui,
                        &[("TOOL", 0.0), ("PRIV", 56.0)],
                    );

                    for task in &tasks {
                        let focused = state.focused_maintenance_task == task.id;
                        let is_running = state.maintenance_running == Some(task.id);
                        let highlighted = state.highlighted_maintenance_task == Some(task.id);

                        let row_resp = theme::console_row_frame(
                            ui,
                            focused,
                            highlighted,
                            |ui, primary_fg, _dim_fg| {
                                let name_w = (ui.available_width() - 62.0).max(80.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(name_w, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_min_width(name_w);
                                        ui.set_max_width(name_w);
                                        let prefix = if is_running { ">> " } else { "" };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!("{prefix}{}", task.title))
                                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                                    .color(primary_fg)
                                                    .strong(),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                                ui.allocate_ui_with_layout(
                                    Vec2::new(56.0, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_min_width(56.0);
                                        ui.set_max_width(56.0);
                                        if is_running {
                                            theme::console_tag(ui, "RUN", Tone::Accent, focused);
                                        } else if task.requires_admin {
                                            theme::console_tag(ui, "ADMIN", Tone::Warn, focused);
                                        } else {
                                            theme::console_tag(ui, "USER", Tone::Ok, focused);
                                        }
                                    },
                                );
                            },
                        );

                        if row_resp.clicked() {
                            state.focused_maintenance_task = task.id;
                        }
                        if state.scroll_to_maintenance_task == Some(task.id) {
                            state.focused_maintenance_task = task.id;
                            row_resp.scroll_to_me(Some(Align::Center));
                            state.scroll_to_maintenance_task = None;
                        }
                    }

                    ui.add_space(6.0);
                    theme::console_section_rule(ui, "COMMAND PREVIEW", Some(focused_id.as_str()));
                    ui.add_space(4.0);

                    let scroll_h = (ui.available_height() - 2.0).max(60.0);
                    ScrollArea::vertical()
                        .id_salt("maint_cmd_inspector_scroll")
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            theme::nfo_kv_line(ui, "TASK", focused_id.title(), 10, true);
                            theme::nfo_kv_line(
                                ui,
                                "PRIVILEGE",
                                if focused_id.requires_admin() {
                                    "ADMINISTRATOR"
                                } else {
                                    "STANDARD USER"
                                },
                                10,
                                focused_id.requires_admin(),
                            );
                            theme::nfo_kv_line(
                                ui,
                                "REBOOT",
                                if focused_id.reboot_recommended() {
                                    "RECOMMENDED"
                                } else {
                                    "NOT REQUIRED"
                                },
                                10,
                                focused_id.reboot_recommended(),
                            );

                            ui.add_space(4.0);
                            Frame::new()
                                .fill(BG_BASE)
                                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .corner_radius(CornerRadius::ZERO)
                                .inner_margin(Margin::symmetric(6, 4))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "$ {}",
                                                command_preview_for(focused_id)
                                            ))
                                            .font(FontId::new(10.0, FontFamily::Monospace))
                                            .color(TEXT_BRIGHT),
                                        )
                                        .wrap(),
                                    );
                                });

                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(focused_id.description())
                                        .font(FontId::new(10.0, FontFamily::Monospace))
                                        .color(TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                        });
                });
            },
        );

        // RIGHT PANE: Authentic Monochrome Terminal Output Buffer (0% idle CPU)
        ui.allocate_ui_with_layout(
            Vec2::new(right_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let tag = if let Some(running) = state.maintenance_running {
                    format!("STREAMING: {} | {} LINES", running.as_str(), state.maintenance_logs.len())
                } else {
                    format!("{} LINE(S) | IDLE", state.maintenance_logs.len())
                };
                theme::console_pane(ui, "TERMINAL OUTPUT", Some(&tag), |ui| {
                    let console_h = (ui.available_height() - 2.0).max(110.0);
                    Frame::new()
                        .fill(BG_BASE)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(CornerRadius::ZERO)
                        .inner_margin(Margin::symmetric(6, 4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(console_h);
                            ScrollArea::vertical()
                                .id_salt("maintenance_live_log_scroll")
                                .auto_shrink([false, false])
                                .stick_to_bottom(true)
                                .max_height(console_h)
                                .show(ui, |ui| {
                                    if state.maintenance_logs.is_empty() {
                                        ui.label(
                                            RichText::new(format!(
                                                "$ {}  (idle -- select tool and press [DRY-RUN] or [RUN])",
                                                command_preview_for(focused_id)
                                            ))
                                            .font(FontId::new(10.5, FontFamily::Monospace))
                                            .color(TEXT_MUTED),
                                        );
                                    } else {
                                        for entry in &state.maintenance_logs {
                                            let line_color = if entry.is_stderr {
                                                STATUS_ERR
                                            } else {
                                                TEXT_PRIMARY
                                            };
                                            let prefix = if entry.is_stderr {
                                                format!("$ [{} ERR] ", entry.task.as_str())
                                            } else {
                                                format!("$ [{}] ", entry.task.as_str())
                                            };
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing.x = 0.0;
                                                ui.label(
                                                    RichText::new(prefix)
                                                        .font(FontId::new(
                                                            10.5,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(TEXT_MUTED),
                                                );
                                                ui.label(
                                                    RichText::new(&entry.line)
                                                        .font(FontId::new(
                                                            10.5,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(line_color),
                                                );
                                            });
                                        }
                                    }
                                });
                        });
                });
            },
        );
    });
}
