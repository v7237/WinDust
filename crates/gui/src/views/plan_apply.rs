use egui::{Align, Layout, RichText, ScrollArea, Ui};
use windust_core::{LiveItemState, PlanStep, i18n};

use crate::present::{describe_plan_step, format_severity, plan_step_group, tr};
use crate::state::{GuiState, ProfileIoMode};
use crate::theme::{self, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Header actions for the `Plan & Apply` view.
pub fn draw_header_actions(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let busy = state.is_busy();
    let s = i18n::strings(state.lang);
    let has_plan = state.current_plan.is_some();
    let preflight_blocked = state
        .preflight
        .as_ref()
        .is_some_and(windust_core::PreflightReport::has_blocking);

    if theme::primary_button(ui, s.action_apply, !busy && has_plan && !preflight_blocked).clicked()
        && let Some(plan) = &state.current_plan
    {
        state.pending_confirm = Some(state.build_apply_confirm(plan));
    }

    if theme::secondary_button(ui, s.action_dry_run, !busy && has_plan).clicked()
        && let Some(plan) = state.current_plan.clone()
    {
        let opts = state.apply_options(true);
        queue.push(QueuedCmd::new(
            tr(state.lang, "Running dry-run...", "Ejecutando simulacion..."),
            WorkerCmd::Apply { plan, opts },
        ));
    }

    if theme::secondary_button(ui, s.action_export_ps1, !busy && has_plan).clicked() {
        state.open_profile_modal(ProfileIoMode::ExportPs1);
    }

    if theme::secondary_button(ui, s.action_refresh, !busy).clicked() {
        queue.push(QueuedCmd::new(
            tr(state.lang, "Refreshing plan...", "Actualizando plan..."),
            state.refresh_plan_cmd(),
        ));
    }
}

/// Main body for the `Plan & Apply` view (2-column dashboard: Left Pre-Flight & Options, Right Plan Steps).
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let mut options_changed = false;
    let wide = ui.available_width() >= 720.0;

    // Static ARPANET 1977 logical transaction pipeline schematic (0% idle CPU).
    crate::views::schematic::draw_plan_pipeline_schematic(ui, state);
    ui.add_space(10.0);

    // Post-apply result banner at the top when present.
    if let Some(report) = state.last_apply.clone() {
        let banner_tone = if !report.warnings.is_empty() {
            Tone::Warn
        } else {
            Tone::Ok
        };
        theme::banner_frame(banner_tone).show(ui, |ui| {
            ui.horizontal(|ui| {
                let heading = if report.dry_run {
                    "DRY-RUN RESULT"
                } else {
                    "APPLY COMPLETED"
                };
                theme::pill_badge(ui, heading, banner_tone);
                if let Some(id) = &report.session_id {
                    ui.label(
                        RichText::new(format!("session={id}"))
                            .monospace()
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !report.dry_run && report.suggests_default_apps {
                        // Strictly manual opt-in action; never opened automatically.
                        if theme::secondary_button(ui, "Open Default Apps", !state.is_busy())
                            .clicked()
                        {
                            queue.push(QueuedCmd::new(
                                "Opening Default Apps...",
                                WorkerCmd::OpenDefaultApps,
                            ));
                        }
                    }
                });
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Profile '{}': {} step(s) executed, {} journal entry/entries recorded.",
                    report.plan.profile_name, report.steps_executed, report.entries_recorded
                ))
                .size(12.0)
                .color(TEXT_PRIMARY),
            );

            for warning in &report.warnings {
                ui.label(
                    RichText::new(format!("Warning: {warning}"))
                        .size(11.5)
                        .color(Tone::Warn.fg()),
                );
            }
        });
        ui.add_space(10.0);
    }

    if wide {
        let left_width = 330.0_f32;
        let right_width = (ui.available_width() - left_width - 12.0).max(260.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::Vec2::new(left_width, ui.available_height()),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ScrollArea::vertical()
                        .id_salt("plan_left_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            draw_preflight_and_options(ui, state, &mut options_changed);
                        });
                },
            );

            ui.add_space(12.0);

            ui.allocate_ui_with_layout(
                egui::Vec2::new(right_width, ui.available_height()),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ScrollArea::vertical()
                        .id_salt("plan_right_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            draw_plan_steps_panel(ui, state, queue);
                        });
                },
            );
        });
    } else {
        ScrollArea::vertical()
            .id_salt("plan_stacked_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                draw_preflight_and_options(ui, state, &mut options_changed);
                ui.add_space(10.0);
                draw_plan_steps_panel(ui, state, queue);
            });
    }

    if options_changed {
        queue.push(QueuedCmd::new(
            "Refreshing plan...",
            state.refresh_plan_cmd(),
        ));
    }
}

fn draw_preflight_and_options(ui: &mut Ui, state: &mut GuiState, options_changed: &mut bool) {
    // Pre-Flight Readiness card.
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let meta = state.preflight.as_ref().map(|p| {
            if p.has_blocking() {
                format!("{} blocking", p.blocking_checks().len())
            } else if !p.warning_checks().is_empty() {
                format!("{} warning(s)", p.warning_checks().len())
            } else {
                "Ready".to_owned()
            }
        });
        theme::section_header(
            ui,
            i18n::strings(state.lang).header_preflight,
            meta.as_deref(),
        );
        ui.add_space(6.0);

        if let Some(preflight) = &state.preflight {
            for check in &preflight.checks {
                let (badge, tone) = format_severity(check.severity);
                theme::row_frame(false).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        theme::pill_badge(ui, badge, tone);
                        ui.label(
                            RichText::new(&check.title)
                                .size(12.0)
                                .color(TEXT_PRIMARY)
                                .strong(),
                        );
                    });
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(&check.message)
                            .size(11.2)
                            .color(TEXT_SECONDARY),
                    );
                });
                ui.add_space(4.0);
            }
        } else {
            ui.label(
                RichText::new("Pre-flight checks have not run yet.")
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
        }
    });

    ui.add_space(10.0);

    // Execution Options card with modern pill toggle switches.
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_header(ui, "EXECUTION OPTIONS", None);
        ui.add_space(6.0);

        let enabled = !state.is_busy();

        if option_toggle_row(
            ui,
            "Skip Restore Point",
            "Bypass best-effort System Restore Point creation.",
            &mut state.skip_restore_point,
            enabled,
        ) {
            *options_changed = true;
        }
        ui.add_space(5.0);

        option_toggle_row(
            ui,
            "Keep Partial on Error",
            "Disable automatic LIFO rollback if a step fails mid-apply.",
            &mut state.keep_partial,
            enabled,
        );
        ui.add_space(5.0);

        if option_toggle_row(
            ui,
            "Force Pending Reboot",
            "Override blocking CBS/Windows Update reboot pre-flight gate.",
            &mut state.force_pending_reboot,
            enabled,
        ) {
            *options_changed = true;
        }
        ui.add_space(5.0);

        let mut allow_tier1 = state.allow_tier1;
        if option_toggle_row(
            ui,
            "Allow Tier 1 (Opt-In)",
            "Permit Appx removal (online Store restore) and Windows Optional Features.",
            &mut allow_tier1,
            enabled,
        ) {
            state.set_allow_tier1(allow_tier1);
            *options_changed = true;
        }
    });
}

fn option_toggle_row(
    ui: &mut Ui,
    title: &str,
    desc: &str,
    value: &mut bool,
    enabled: bool,
) -> bool {
    let mut changed = false;
    theme::row_frame(*value).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(title).size(12.2).color(TEXT_PRIMARY).strong());
                ui.label(RichText::new(desc).size(11.0).color(TEXT_MUTED));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::toggle_switch(ui, value, enabled).changed() {
                    changed = true;
                }
            });
        });
    });
    changed
}

fn draw_plan_steps_panel(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    if let Some(err) = &state.plan_error {
        theme::banner_frame(Tone::Error).show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::section_header(ui, "PLAN VALIDATION ERROR", None);
            ui.add_space(4.0);
            ui.label(RichText::new(err).size(12.5).color(Tone::Error.fg()));
        });
        return;
    }

    let Some(plan) = state.current_plan.clone() else {
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("No execution plan loaded yet. Click Refresh Plan.")
                    .color(TEXT_MUTED),
            );
        });
        return;
    };

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let meta = format!(
            "{} step(s) | {} opt(s) | {} app(s)",
            plan.steps.len(),
            plan.optimizations.len(),
            plan.apps.len()
        );
        theme::section_header(ui, i18n::strings(state.lang).header_plan, Some(&meta));
        ui.add_space(6.0);

        let custom_overrides = state.custom_override_optimizations_for_plan(&plan);

        ui.horizontal_wrapped(|ui| {
            theme::pill_badge(ui, &format!("PROFILE: {}", plan.profile_name), Tone::Accent);
            if plan.requires_admin {
                theme::pill_badge(ui, "ADMIN REQUIRED", Tone::Warn);
            } else {
                theme::pill_badge(ui, "STANDARD USER OK", Tone::Ok);
            }
            if plan.has_tier1_steps {
                theme::pill_badge(ui, "TIER 1 INCLUDED", Tone::Warn);
            }
            if !custom_overrides.is_empty() {
                theme::pill_badge(
                    ui,
                    &format!("{} CUSTOM OVERRIDE(S)", custom_overrides.len()),
                    Tone::Warn,
                );
            }
        });

        if plan.has_tier1_steps {
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Tier 1 notice: this plan includes opt-in Tier 1 actions (Appx removal requires online Microsoft Store/WinGet to roll back; Optional Features may require a reboot).",
                )
                .size(11.5)
                .color(Tone::Warn.fg()),
            );
        }

        if !custom_overrides.is_empty() {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "Custom setting notice: {} planned optimization(s) will override user-customized settings (100% reversible via Rollback).",
                    custom_overrides.len()
                ))
                .size(11.5)
                .color(Tone::Warn.fg()),
            );
        }

        if !plan.warnings.is_empty() {
            ui.add_space(6.0);
            for warning in &plan.warnings {
                ui.label(
                    RichText::new(format!("Warning: {warning}"))
                        .size(11.5)
                        .color(Tone::Warn.fg()),
                );
            }
        }

        ui.add_space(8.0);
        theme::hairline_divider(ui);
        ui.add_space(8.0);

        if plan.steps.is_empty() {
            ui.label(
                RichText::new(
                    "No steps planned. Enable at least one optimization or application first.",
                )
                .size(12.0)
                .color(TEXT_SECONDARY),
            );
        } else {
            let mut last_group = "";
            for (idx, step) in plan.steps.iter().enumerate() {
                let group = plan_step_group(step);
                if group != last_group {
                    if !last_group.is_empty() {
                        ui.add_space(6.0);
                    }
                    ui.label(
                        RichText::new(group)
                            .monospace()
                            .size(10.5)
                            .color(TEXT_MUTED)
                            .strong(),
                    );
                    ui.add_space(2.0);
                    last_group = group;
                }

                let (title, detail) = describe_plan_step(step);
                let step_opt_id = match step {
                    PlanStep::ApplyOptimization {
                        optimization_id, ..
                    }
                    | PlanStep::ConfigureService {
                        optimization_id, ..
                    }
                    | PlanStep::ConfigureScheduledTask {
                        optimization_id, ..
                    }
                    | PlanStep::RemoveAppxPackage {
                        optimization_id, ..
                    }
                    | PlanStep::ConfigureOptionalFeature {
                        optimization_id, ..
                    } => Some(optimization_id.as_str()),
                    _ => None,
                };
                let step_is_custom = step_opt_id.is_some_and(|id| {
                    state.live_optimization_state(id) == Some(LiveItemState::UserCustom)
                });
                theme::row_frame(false).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{:02}", idx + 1))
                                .monospace()
                                .size(11.0)
                                .color(TEXT_MUTED),
                        );
                        ui.vertical(|ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(title).size(12.5).color(TEXT_PRIMARY).strong(),
                                );
                                if step.is_tier1() {
                                    theme::pill_badge(ui, "TIER 1", Tone::Warn);
                                }
                                if step_is_custom {
                                    theme::pill_badge(ui, "CUSTOM", Tone::Warn);
                                }
                                if step.requires_admin() {
                                    theme::pill_badge(ui, "ADMIN", Tone::Warn);
                                }
                            });
                            ui.label(
                                RichText::new(detail)
                                    .monospace()
                                    .size(10.8)
                                    .color(TEXT_SECONDARY),
                            );
                        });
                    });
                });
                ui.add_space(4.0);
            }
        }

        // Action footer bar inside Execution Plan card.
        ui.add_space(8.0);
        theme::hairline_divider(ui);
        ui.add_space(8.0);
        let busy = state.is_busy();
        let preflight_blocked = state
            .preflight
            .as_ref()
            .is_some_and(windust_core::PreflightReport::has_blocking);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Zero host changes occur until you confirm Apply Plan.")
                    .size(11.2)
                    .color(TEXT_MUTED),
            );
            let s = i18n::strings(state.lang);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::primary_button(ui, s.action_apply, !busy && !preflight_blocked).clicked() {
                    state.pending_confirm = Some(state.build_apply_confirm(&plan));
                }
                if theme::secondary_button(ui, s.action_dry_run, !busy).clicked() {
                    let opts = state.apply_options(true);
                    queue.push(QueuedCmd::new(
                        tr(state.lang, "Running dry-run...", "Ejecutando simulacion..."),
                        WorkerCmd::Apply { plan, opts },
                    ));
                }
                if theme::secondary_button(ui, s.action_export_ps1, !busy).clicked() {
                    state.open_profile_modal(ProfileIoMode::ExportPs1);
                }
            });
        });
    });
}
