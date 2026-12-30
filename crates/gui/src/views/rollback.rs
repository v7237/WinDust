use egui::{Align, Layout, RichText, ScrollArea, Sense, Ui};
use windust_core::{RollbackTarget, SessionStatus, i18n};

use crate::present::{format_session_kind, format_session_status, tr};
use crate::state::{GuiState, PendingConfirm};
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Header actions for the `Rollback` view.
pub fn draw_header_actions(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let busy = state.is_busy();
    let s = i18n::strings(state.lang);
    let has_active = state.active_session_count() > 0;
    let selected_active = state.selected_session_id.as_ref().and_then(|id| {
        state
            .status_report
            .as_ref()?
            .history
            .iter()
            .find(|s| &s.id == id && s.status != SessionStatus::RolledBack)
            .map(|s| s.id.clone())
    });

    if theme::danger_button(
        ui,
        tr(state.lang, "Rollback All", "Revertir Todo"),
        !busy && has_active,
    )
    .clicked()
    {
        state.pending_confirm = Some(PendingConfirm::Rollback {
            target: RollbackTarget::All,
            description: format!(
                "Revert all {} active session(s) in strict LIFO order. Preexisting apps are never uninstalled.",
                state.active_session_count()
            ),
        });
    }

    if theme::primary_button(ui, s.action_rollback, !busy && has_active).clicked() {
        state.pending_confirm = Some(PendingConfirm::Rollback {
            target: RollbackTarget::Last,
            description: "Revert the latest active Apply session and any dependent Repair sessions, restoring the original pre-Apply state. Preexisting apps are preserved.".to_owned(),
        });
    }

    if theme::secondary_button(
        ui,
        tr(state.lang, "Rollback Selected", "Revertir Seleccionada"),
        !busy && selected_active.is_some(),
    )
    .clicked()
        && let Some(session_id) = selected_active.clone()
    {
        state.pending_confirm = Some(PendingConfirm::Rollback {
            target: RollbackTarget::Session(session_id.clone()),
            description: format!(
                "Revert journal session '{session_id}' (and any dependent Repair sessions if it is an Apply session). Preexisting apps are preserved."
            ),
        });
    }

    if theme::secondary_button(ui, s.action_dry_run, !busy && has_active).clicked() {
        let target = selected_active
            .map(RollbackTarget::Session)
            .unwrap_or(RollbackTarget::Last);
        queue.push(QueuedCmd::new(
            tr(
                state.lang,
                "Running rollback dry-run...",
                "Ejecutando simulacion de rollback...",
            ),
            WorkerCmd::Rollback {
                target,
                dry_run: true,
            },
        ));
    }

    if theme::secondary_button(ui, s.action_refresh, !busy).clicked() {
        queue.push(QueuedCmd::new(
            tr(
                state.lang,
                "Refreshing journal history...",
                "Actualizando historial del diario...",
            ),
            WorkerCmd::RefreshStatus,
        ));
    }
}

/// Main body for the `Rollback` view (Metrics strip + session timeline cards).
pub fn draw(ui: &mut Ui, state: &mut GuiState, _queue: &mut Vec<QueuedCmd>) {
    ScrollArea::vertical()
        .id_salt("rollback_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if let Some(err) = &state.status_error {
                theme::banner_frame(Tone::Error).show(ui, |ui| {
                    ui.label(RichText::new(err).size(12.5).color(Tone::Error.fg()));
                });
                ui.add_space(10.0);
            }

            let sessions: Vec<_> = state
                .sessions_newest_first()
                .into_iter()
                .cloned()
                .collect();

            // Summary metrics & safety contract card.
            theme::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    theme::metric_tile(
                        ui,
                        "ACTIVE SESSIONS",
                        &state.active_session_count().to_string(),
                        if state.active_session_count() > 0 {
                            Tone::Accent
                        } else {
                            Tone::Neutral
                        },
                    );
                    theme::metric_tile(
                        ui,
                        "TOTAL HISTORY",
                        &sessions.len().to_string(),
                        Tone::Neutral,
                    );
                    theme::metric_tile(
                        ui,
                        "PREEXISTING PROTECTED",
                        &state.preexisting_protected_count().to_string(),
                        Tone::Ok,
                    );
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Rollback Last reverts the latest active Apply session plus dependent Repair sessions without overwriting degraded post-drift values. Preexisting apps are never uninstalled.",
                    )
                    .size(11.5)
                    .color(TEXT_SECONDARY),
                );
            });

            ui.add_space(10.0);

            // Latest rollback report card.
            if let Some(report) = &state.last_rollback {
                let tone = if report.warnings.is_empty() {
                    Tone::Ok
                } else {
                    Tone::Warn
                };
                theme::banner_frame(tone).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        theme::pill_badge(
                            ui,
                            if report.dry_run {
                                "DRY-RUN ROLLBACK"
                            } else {
                                "ROLLBACK COMPLETED"
                            },
                            tone,
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} session(s), {} action(s)",
                                report.reverted_sessions.len(),
                                report.actions.len()
                            ))
                            .size(12.0)
                            .color(TEXT_PRIMARY),
                        );
                    });
                    if !report.skipped_preexisting.is_empty() {
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(format!(
                                "Preserved preexisting apps: {}",
                                report.skipped_preexisting.join(", ")
                            ))
                            .size(11.5)
                            .color(Tone::Warn.fg()),
                        );
                    }
                    for warning in &report.warnings {
                        ui.label(
                            RichText::new(format!("Warning: {warning}"))
                                .size(11.5)
                                .color(Tone::Warn.fg()),
                        );
                    }
                    if !report.actions.is_empty() {
                        ui.add_space(4.0);
                        for action in report.actions.iter().take(12) {
                            let prefix = if action.skipped { "[SKIP] " } else { "" };
                            ui.label(
                                RichText::new(format!(
                                    "{prefix}{}: {}",
                                    action.kind, action.detail
                                ))
                                .monospace()
                                .size(10.5)
                                .color(TEXT_SECONDARY),
                            );
                        }
                        if report.actions.len() > 12 {
                            ui.label(
                                RichText::new(format!(
                                    "... and {} more action(s).",
                                    report.actions.len() - 12
                                ))
                                .size(11.0)
                                .color(TEXT_MUTED),
                            );
                        }
                    }
                });
                ui.add_space(10.0);
            }

            // Session timeline cards (newest first).
            theme::section_header(
                ui,
                "SESSION TIMELINE",
                Some(&format!("{} recorded", sessions.len())),
            );
            ui.add_space(5.0);

            if sessions.is_empty() {
                theme::card_frame().show(ui, |ui| {
                    ui.label(
                        RichText::new("No journal sessions recorded yet.")
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                });
            } else {
                for session in sessions {
                    let selected = state.selected_session_id.as_deref() == Some(session.id.as_str());
                    let (kind_label, kind_tone) = format_session_kind(session.session_kind);
                    let (status_label, status_tone) = format_session_status(session.status);

                    let resp = theme::selectable_card_frame(selected)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                theme::pill_badge(ui, kind_label, kind_tone);
                                theme::pill_badge(ui, status_label, status_tone);
                                ui.label(
                                    RichText::new(&session.profile_name)
                                        .size(13.0)
                                        .color(TEXT_PRIMARY)
                                        .strong(),
                                );

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(
                                            session
                                                .created_at
                                                .format("%Y-%m-%d %H:%M:%S UTC")
                                                .to_string(),
                                        )
                                        .monospace()
                                        .size(10.8)
                                        .color(TEXT_MUTED),
                                    );
                                });
                            });

                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("id={}", session.id))
                                        .monospace()
                                        .size(10.8)
                                        .color(TEXT_SECONDARY),
                                );
                                theme::pill_badge(
                                    ui,
                                    &format!("{} ENTRIES", session.entry_count),
                                    Tone::Neutral,
                                );
                                if session.warning_count > 0 {
                                    theme::pill_badge(
                                        ui,
                                        &format!("{} WARN", session.warning_count),
                                        Tone::Warn,
                                    );
                                }
                                if let Some(parent) = &session.parent_apply_session_id {
                                    theme::pill_badge(
                                        ui,
                                        &format!("PARENT APPLY: {parent}"),
                                        Tone::Accent,
                                    );
                                }
                            });
                        })
                        .response
                        .interact(Sense::click());

                    if resp.clicked() {
                        state.selected_session_id = Some(session.id);
                    }
                    ui.add_space(5.0);
                }
            }
        });
}
