use egui::{
    Align, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    Ui,
};
use windust_core::{Engine, MaintenanceTaskInfo, i18n};

use crate::present::tr;
use crate::state::GuiState;
use crate::theme::{
    self, BG_BASE, BORDER_SUBTLE, STATUS_ERR, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;

/// Header actions for the 6th view (`Maintenance`).
///
/// Strict 0% idle CPU invariant: zero `request_repaint`, zero `Spinner`, zero polling timers.
pub fn draw_header_actions(ui: &mut Ui, state: &mut GuiState, _queue: &mut Vec<QueuedCmd>) {
    let s = i18n::strings(state.lang);
    if state.maintenance_running.is_some()
        && theme::danger_button(ui, s.action_cancel, true).clicked()
    {
        state.cancel_maintenance();
    }

    if theme::secondary_button(
        ui,
        tr(state.lang, "Clear Log", "Limpiar Log"),
        !state.maintenance_logs.is_empty(),
    )
    .clicked()
    {
        state.clear_maintenance_logs();
    }
}

/// Main body for the `Maintenance` view: 5 one-click task cards + monospace dark Live Log Console.
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let wide = ui.available_width() >= 760.0;
    let tasks = Engine::maintenance_tasks();

    // Latest result or error banner.
    if let Some(err) = &state.maintenance_error {
        theme::banner_frame(Tone::Warn).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::pill_badge(ui, "MAINTENANCE NOTICE", Tone::Warn);
                ui.label(RichText::new(err).size(12.0).color(Tone::Warn.fg()));
            });
        });
        ui.add_space(8.0);
    } else if let Some(res) = &state.last_maintenance_result {
        let tone = if !res.succeeded {
            Tone::Error
        } else if res.reboot_recommended {
            Tone::Warn
        } else {
            Tone::Ok
        };
        theme::banner_frame(tone).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::pill_badge(ui, if res.succeeded { "COMPLETED" } else { "FAILED" }, tone);
                ui.label(
                    RichText::new(res.task.title())
                        .size(12.5)
                        .color(TEXT_PRIMARY)
                        .strong(),
                );
                if let Some(code) = res.exit_code {
                    theme::pill_badge(ui, &format!("EXIT {code}"), Tone::Neutral);
                }
                if res.reboot_recommended {
                    theme::pill_badge(ui, "REBOOT RECOMMENDED", Tone::Warn);
                }
            });
            ui.add_space(3.0);
            ui.label(RichText::new(&res.summary).size(11.5).color(TEXT_SECONDARY));
        });
        ui.add_space(8.0);
    }

    // Top section: 1-click task cards.
    theme::section_header(
        ui,
        "1-CLICK MAINTENANCE TASKS",
        Some("All commands run with CREATE_NO_WINDOW and live pipe streaming"),
    );
    ui.add_space(6.0);

    if wide {
        for pair in tasks.chunks(2) {
            ui.columns(2, |cols| {
                if let Some(left) = pair.first() {
                    draw_task_card(&mut cols[0], state, left, queue);
                }
                if let Some(right) = pair.get(1) {
                    draw_task_card(&mut cols[1], state, right, queue);
                }
            });
            ui.add_space(6.0);
        }
    } else {
        for task in &tasks {
            draw_task_card(ui, state, task, queue);
            ui.add_space(6.0);
        }
    }

    ui.add_space(8.0);

    // Bottom section: Dark monospace Live Log Console (Consolas).
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(i18n::strings(state.lang).header_live_log)
                    .font(FontId::new(11.0, FontFamily::Monospace))
                    .color(TEXT_SECONDARY)
                    .strong(),
            );
            theme::pill_badge(
                ui,
                &format!("{} LINE(S)", state.maintenance_logs.len()),
                if state.maintenance_running.is_some() {
                    Tone::Accent
                } else {
                    Tone::Neutral
                },
            );
            if let Some(running) = state.maintenance_running {
                theme::pill_badge(ui, &format!("STREAMING: {}", running.as_str()), Tone::Warn);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::micro_button(ui, "Clear Log", false, !state.maintenance_logs.is_empty())
                    .clicked()
                {
                    state.clear_maintenance_logs();
                }
                if theme::micro_button(ui, "Copy Log", false, !state.maintenance_logs.is_empty())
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
            });
        });

        ui.add_space(6.0);

        let console_height = ui.available_height().max(180.0);
        Frame::new()
            .fill(BG_BASE)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(console_height);
                ScrollArea::vertical()
                    .id_salt("maintenance_live_log_scroll")
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .max_height(console_height)
                    .show(ui, |ui| {
                        if state.maintenance_logs.is_empty() {
                            ui.label(
                                RichText::new(
                                    "Console idle. Run any maintenance task above to stream live stdout/stderr here.",
                                )
                                .font(FontId::new(11.2, FontFamily::Monospace))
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
                                    format!("[{} stderr] ", entry.task.as_str())
                                } else {
                                    format!("[{}] ", entry.task.as_str())
                                };
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.label(
                                        RichText::new(prefix)
                                            .font(FontId::new(11.0, FontFamily::Monospace))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(&entry.line)
                                            .font(FontId::new(11.0, FontFamily::Monospace))
                                            .color(line_color),
                                    );
                                });
                            }
                        }
                    });
            });
    });
}

fn draw_task_card(
    ui: &mut Ui,
    state: &mut GuiState,
    task: &MaintenanceTaskInfo,
    queue: &mut Vec<QueuedCmd>,
) {
    let is_running = state.maintenance_running == Some(task.id);
    let is_highlighted = state.highlighted_maintenance_task == Some(task.id);
    let can_start = !state.is_busy() && state.maintenance_running.is_none();

    let resp = theme::highlighted_selectable_card_frame(is_running, is_highlighted)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(&task.title)
                        .size(13.0)
                        .color(TEXT_PRIMARY)
                        .strong(),
                );
                if task.requires_admin {
                    theme::pill_badge(ui, "ADMIN", Tone::Warn);
                } else {
                    theme::pill_badge(ui, "STANDARD", Tone::Ok);
                }
                if task.reboot_recommended {
                    theme::pill_badge(ui, "REBOOT", Tone::Warn);
                }
                if is_running {
                    theme::pill_badge(ui, "RUNNING", Tone::Accent);
                }
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new(&task.description)
                    .size(11.5)
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(7.0);

            ui.horizontal(|ui| {
                let s = i18n::strings(state.lang);
                if is_running {
                    if theme::danger_button(ui, s.action_cancel, true).clicked() {
                        state.cancel_maintenance();
                    }
                } else {
                    if theme::primary_button(ui, s.action_run, can_start).clicked() {
                        let cmd = state.start_maintenance_cmd(task.id, false);
                        queue.push(QueuedCmd::new(format!("Running {}...", task.title), cmd));
                    }
                    if theme::secondary_button(ui, s.action_dry_run, can_start).clicked() {
                        let cmd = state.start_maintenance_cmd(task.id, true);
                        queue.push(QueuedCmd::new(format!("Previewing {}...", task.title), cmd));
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(&task.slug)
                            .monospace()
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );
                });
            });
        })
        .response;

    if state.scroll_to_maintenance_task == Some(task.id) {
        resp.scroll_to_me(Some(Align::Center));
        state.scroll_to_maintenance_task = None;
    }
}
