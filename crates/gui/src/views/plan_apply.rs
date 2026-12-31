use egui::{
    Align, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    Ui, Vec2,
};
use windust_core::{LiveItemState, PlanStep, i18n};

use crate::present::{describe_plan_step, format_severity, plan_step_group, tr};
use crate::state::{GuiState, ProfileIoMode};
use crate::theme::{
    self, BG_SURFACE, BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Main body for `[F3] PLAN`: ARPANET 1977 Logical Map transaction pipeline, compact command bar,
/// and 2-column shared-border console split (Pre-Flight Checks + Execution Options on the left,
/// numbered 1-line Execution Manifest on the right).
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let mut options_changed = false;
    let busy = state.is_busy();
    let lang = state.lang;
    let s = i18n::strings(lang);
    let has_plan = state.current_plan.is_some();
    let preflight_blocked = state
        .preflight
        .as_ref()
        .is_some_and(windust_core::PreflightReport::has_blocking);

    // 1. ARPANET 1977 Logical Map transaction pipeline (0% idle CPU).
    crate::views::schematic::draw_plan_pipeline_schematic(ui, state);
    ui.add_space(6.0);

    // 2. Compact Command Bar + Summary Stats (`50 STEPS | 37 OPT | 12 APP | ADMIN`)
    Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);

                if theme::console_button(ui, s.action_refresh, false, !busy).clicked() {
                    queue.push(QueuedCmd::new(
                        tr(lang, "Refreshing plan...", "Actualizando plan..."),
                        state.refresh_plan_cmd(),
                    ));
                }
                if theme::console_button(ui, s.action_dry_run, false, !busy && has_plan).clicked()
                    && let Some(plan) = state.current_plan.clone()
                {
                    let opts = state.apply_options(true);
                    queue.push(QueuedCmd::new(
                        tr(lang, "Running dry-run...", "Ejecutando simulacion..."),
                        WorkerCmd::Apply { plan, opts },
                    ));
                }
                if theme::console_button(
                    ui,
                    s.action_apply,
                    true,
                    !busy && has_plan && !preflight_blocked,
                )
                .clicked()
                    && let Some(plan) = &state.current_plan
                {
                    state.pending_confirm = Some(state.build_apply_confirm(plan));
                }
                if theme::console_button(ui, s.action_export_ps1, false, !busy && has_plan)
                    .clicked()
                {
                    state.open_profile_modal(ProfileIoMode::ExportPs1);
                }
                if theme::console_button(ui, s.action_import, false, !busy).clicked() {
                    state.open_profile_modal(ProfileIoMode::Import);
                }
                if theme::console_button(ui, s.action_export, false, !busy).clicked() {
                    state.open_profile_modal(ProfileIoMode::Export);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(plan) = &state.current_plan {
                        let priv_str = if plan.requires_admin { "ADMIN" } else { "USER" };
                        let stats = format!(
                            "{} STEPS | {} OPT | {} APP | {priv_str}",
                            plan.steps.len(),
                            plan.optimizations.len(),
                            plan.apps.len()
                        );
                        ui.label(
                            RichText::new(stats)
                                .font(FontId::new(10.0, FontFamily::Monospace))
                                .color(TEXT_BRIGHT)
                                .strong(),
                        );
                    } else {
                        ui.label(
                            RichText::new("NO PLAN LOADED")
                                .font(FontId::new(10.0, FontFamily::Monospace))
                                .color(TEXT_MUTED),
                        );
                    }
                });
            });
        });

    ui.add_space(6.0);

    // Optional compact post-apply banner
    if let Some(report) = state.last_apply.clone() {
        let banner_tone = if !report.warnings.is_empty() {
            Tone::Warn
        } else {
            Tone::Ok
        };
        let tag = if report.dry_run {
            "DRY-RUN RESULT"
        } else {
            "APPLY COMPLETED"
        };
        let summary = format!(
            "profile='{}' | {} step(s) | {} WAL entry/entries{}",
            report.plan.profile_name,
            report.steps_executed,
            report.entries_recorded,
            report
                .session_id
                .as_deref()
                .map(|id| format!(" | session={id}"))
                .unwrap_or_default()
        );
        theme::console_pane_alert(ui, tag, None, banner_tone, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(summary)
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(TEXT_PRIMARY),
                );
                if !report.dry_run && report.suggests_default_apps {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::console_button(ui, "OPEN DEFAULT APPS", false, !busy).clicked() {
                            queue.push(QueuedCmd::new(
                                "Opening Default Apps...",
                                WorkerCmd::OpenDefaultApps,
                            ));
                        }
                    });
                }
            });
            for warning in &report.warnings {
                ui.label(
                    RichText::new(format!("WARN: {warning}"))
                        .font(FontId::new(10.0, FontFamily::Monospace))
                        .color(Tone::Warn.fg()),
                );
            }
        });
        ui.add_space(6.0);
    }

    // 3. 2-Column Shared-Border Console Split: Pre-Flight + Options | Execution Manifest
    let avail = ui.available_size();
    let gap = 6.0_f32;
    let pane_h = avail.y.max(160.0);
    let left_w = ((avail.x - gap) * 0.40).clamp(260.0, 390.0);
    let right_w = (avail.x - gap - left_w).max(260.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;

        // LEFT PANE: Pre-Flight Checks + Execution Options
        ui.allocate_ui_with_layout(
            Vec2::new(left_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let pf_meta = state.preflight.as_ref().map(|p| {
                    if p.has_blocking() {
                        format!("{} BLOCK", p.blocking_checks().len())
                    } else if !p.warning_checks().is_empty() {
                        format!("{} WARN", p.warning_checks().len())
                    } else {
                        "READY".to_owned()
                    }
                });
                let pf_tone = if preflight_blocked {
                    Tone::Error
                } else if state
                    .preflight
                    .as_ref()
                    .is_some_and(|p| !p.warning_checks().is_empty())
                {
                    Tone::Warn
                } else {
                    Tone::Neutral
                };

                theme::console_pane_alert(
                    ui,
                    "PRE-FLIGHT CHECKS",
                    pf_meta.as_deref(),
                    pf_tone,
                    |ui| {
                        let scroll_h = (ui.available_height() - 2.0).max(110.0);
                        ScrollArea::vertical()
                            .id_salt("plan_preflight_scroll")
                            .auto_shrink([false, false])
                            .max_height(scroll_h)
                            .show(ui, |ui| {
                                theme::console_table_header(ui, &[("STAT", 52.0), ("CHECK", 0.0)]);

                                if let Some(preflight) = &state.preflight {
                                    for check in &preflight.checks {
                                        let (badge, tone) = format_severity(check.severity);
                                        ui.horizontal_top(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(52.0, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(52.0);
                                                    ui.set_max_width(52.0);
                                                    theme::console_tag(ui, badge, tone, false);
                                                },
                                            );
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 0.0;
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&check.title)
                                                            .font(FontId::new(
                                                                10.2,
                                                                FontFamily::Monospace,
                                                            ))
                                                            .color(TEXT_PRIMARY)
                                                            .strong(),
                                                    )
                                                    .wrap(),
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&check.message)
                                                            .font(FontId::new(
                                                                9.5,
                                                                FontFamily::Monospace,
                                                            ))
                                                            .color(TEXT_SECONDARY),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                        });
                                        ui.add_space(1.0);
                                        theme::console_separator(ui);
                                        ui.add_space(1.0);
                                    }
                                } else {
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(
                                            "Pre-flight checks pending. Click [REFRESH].",
                                        )
                                        .font(FontId::new(10.5, FontFamily::Monospace))
                                        .color(TEXT_MUTED),
                                    );
                                }

                                ui.add_space(2.0);
                                theme::console_section_rule(ui, "EXECUTION OPTIONS", None);
                                ui.add_space(1.0);

                                let enabled = !busy;
                                if console_option_row(
                                    ui,
                                    "Skip Restore Point",
                                    &mut state.skip_restore_point,
                                    enabled,
                                ) {
                                    options_changed = true;
                                }
                                console_option_row(
                                    ui,
                                    "Keep Partial on Error",
                                    &mut state.keep_partial,
                                    enabled,
                                );
                                if console_option_row(
                                    ui,
                                    "Force Pending Reboot",
                                    &mut state.force_pending_reboot,
                                    enabled,
                                ) {
                                    options_changed = true;
                                }
                                let mut allow_tier1 = state.allow_tier1;
                                if console_option_row(
                                    ui,
                                    "Allow Tier 1 (Opt-In)",
                                    &mut allow_tier1,
                                    enabled,
                                ) {
                                    state.set_allow_tier1(allow_tier1);
                                    options_changed = true;
                                }
                            });
                    },
                );
            },
        );

        // RIGHT PANE: Execution Manifest (numbered 1-line console table)
        ui.allocate_ui_with_layout(
            Vec2::new(right_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let manifest_tag = state
                    .current_plan
                    .as_ref()
                    .map(|p| format!("PROFILE: {} ({} STEPS)", p.profile_name, p.steps.len()));

                theme::console_pane(ui, "EXECUTION MANIFEST", manifest_tag.as_deref(), |ui| {
                    draw_manifest_body(ui, state);
                });
            },
        );
    });

    if options_changed {
        queue.push(QueuedCmd::new(
            "Refreshing plan...",
            state.refresh_plan_cmd(),
        ));
    }
}

fn console_option_row(ui: &mut Ui, label: &str, value: &mut bool, enabled: bool) -> bool {
    let mut toggled = false;
    let resp = theme::console_row_frame(ui, false, *value, |ui, primary_fg, _dim_fg| {
        ui.allocate_ui_with_layout(
            Vec2::new(26.0, 18.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                if theme::console_checkbox(ui, value, enabled, false).changed() {
                    toggled = true;
                }
            },
        );
        ui.add(
            egui::Label::new(
                RichText::new(label)
                    .font(FontId::new(10.5, FontFamily::Monospace))
                    .color(if enabled { primary_fg } else { TEXT_MUTED }),
            )
            .truncate(),
        );
    });
    if !toggled && enabled && resp.clicked() {
        *value = !*value;
        toggled = true;
    }
    toggled
}

fn draw_manifest_body(ui: &mut Ui, state: &GuiState) {
    if let Some(err) = &state.plan_error {
        theme::console_banner(ui, Tone::Error, "PLAN ERROR", err);
        return;
    }

    let Some(plan) = &state.current_plan else {
        ui.label(
            RichText::new("No execution plan loaded yet. Click [REFRESH].")
                .font(FontId::new(10.5, FontFamily::Monospace))
                .color(TEXT_MUTED),
        );
        return;
    };

    let custom_overrides = state.custom_override_optimizations_for_plan(plan);
    if plan.has_tier1_steps {
        theme::console_banner(
            ui,
            Tone::Warn,
            "TIER 1 INCLUDED",
            "Plan includes opt-in Tier 1 actions (online Store restore / possible reboot).",
        );
        ui.add_space(4.0);
    }
    if !custom_overrides.is_empty() {
        theme::console_banner(
            ui,
            Tone::Warn,
            "CUSTOM OVERRIDE",
            &format!(
                "{} optimization(s) override user-customized settings (100% WAL reversible).",
                custom_overrides.len()
            ),
        );
        ui.add_space(4.0);
    }
    for warning in &plan.warnings {
        theme::console_banner(ui, Tone::Warn, "PLAN WARN", warning);
        ui.add_space(3.0);
    }

    if plan.steps.is_empty() {
        ui.label(
            RichText::new("No steps planned. Select optimizations or apps first.")
                .font(FontId::new(10.5, FontFamily::Monospace))
                .color(TEXT_SECONDARY),
        );
        return;
    }

    let selected_step_id = egui::Id::new("plan_manifest_selected_idx");
    let mut selected_idx: Option<usize> = ui.data(|d| d.get_temp(selected_step_id));

    theme::console_table_header(ui, &[("#", 24.0), ("OPERATION", 0.0), ("FLAGS", 82.0)]);

    let footer_reserve = if selected_idx.is_some() { 34.0 } else { 18.0 };
    let scroll_h = (ui.available_height() - footer_reserve).max(90.0);

    ScrollArea::vertical()
        .id_salt("plan_manifest_scroll")
        .auto_shrink([false, false])
        .max_height(scroll_h)
        .show(ui, |ui| {
            let mut last_group = "";
            for (idx, step) in plan.steps.iter().enumerate() {
                let group = plan_step_group(step);
                if group != last_group {
                    theme::console_section_rule(ui, group, None);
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
                let focused = selected_idx == Some(idx);

                let row_resp =
                    theme::console_row_frame(ui, focused, false, |ui, primary_fg, dim_fg| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(24.0, 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_min_width(24.0);
                                ui.set_max_width(24.0);
                                ui.label(
                                    RichText::new(format!("{:02}", idx + 1))
                                        .font(FontId::new(10.0, FontFamily::Monospace))
                                        .color(dim_fg),
                                );
                            },
                        );

                        let op_w = (ui.available_width() - 88.0).max(80.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(op_w, 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_min_width(op_w);
                                ui.set_max_width(op_w);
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
                            Vec2::new(82.0, 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_min_width(82.0);
                                ui.set_max_width(82.0);
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if step.requires_admin() {
                                    theme::console_tag(ui, "ADM", Tone::Warn, focused);
                                }
                                if step.is_tier1() {
                                    theme::console_tag(ui, "T1", Tone::Warn, focused);
                                }
                                if step_is_custom {
                                    theme::console_tag(ui, "CUST", Tone::Warn, focused);
                                }
                            },
                        );
                    })
                    .on_hover_text(&detail);

                if row_resp.clicked() {
                    selected_idx = Some(idx);
                }
            }
        });

    ui.data_mut(|d| d.insert_temp(selected_step_id, selected_idx));

    theme::console_separator(ui);
    ui.add_space(2.0);
    if let Some(idx) = selected_idx
        && let Some(step) = plan.steps.get(idx)
    {
        let (_, detail) = describe_plan_step(step);
        ui.add(
            egui::Label::new(
                RichText::new(format!("[{:02}] {detail}", idx + 1))
                    .font(FontId::new(9.8, FontFamily::Monospace))
                    .color(TEXT_PRIMARY),
            )
            .truncate(),
        );
    } else {
        ui.label(
            RichText::new(
                "Zero host changes occur until you confirm [APPLY]. Click any row to inspect.",
            )
            .font(FontId::new(9.8, FontFamily::Monospace))
            .color(TEXT_MUTED),
        );
    }
}
