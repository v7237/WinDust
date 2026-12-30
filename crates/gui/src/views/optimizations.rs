use egui::{
    Align, Button, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui,
};
use windust_core::LiveItemState;
use windust_winops::{
    InstallProbe, OptimizationAction, OptimizationCategory, all_optimizations,
    optimizations_by_category,
};

use crate::present::{
    describe_optimization_details, format_live_state, format_preset_title, format_safety,
};
use crate::state::{GuiState, OptSafetyFilter, ProfileIoMode};
use crate::theme::{
    self, ACCENT, ACCENT_BORDER, ACCENT_TINT, BG_ELEVATED, BG_HOVER, BG_SURFACE, BORDER_SUBTLE,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Header actions for the `Optimizations` view (`Refresh` live state, `Import` / `Export` `profile.toml`).
pub fn draw_header_actions(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let enabled = !state.is_busy();
    if theme::secondary_button(ui, "Refresh", enabled).clicked() {
        queue.push(QueuedCmd::new(
            "Inspecting live state...",
            WorkerCmd::RefreshLiveState,
        ));
    }
    if theme::secondary_button(ui, "Export profile.toml", enabled).clicked() {
        state.open_profile_modal(ProfileIoMode::Export);
    }
    if theme::secondary_button(ui, "Import profile.toml", enabled).clicked() {
        state.open_profile_modal(ProfileIoMode::Import);
    }
}

/// Main body for the `Optimizations` view (Preset cards, summary metrics, collapsible category accordions).
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let mut selection_changed = false;
    let total_opts = all_optimizations().len();
    let selected_opts = state.selected_optimizations.len();
    let admin_opts = state.selected_admin_optimization_count();
    let custom_overrides = state.selected_custom_override_ids();

    ScrollArea::vertical()
        .id_salt("optimizations_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // 1. Top Preset Selector Cards (Safe Debloat, Balanced, Performance, Rust-Edge + Custom state).
            theme::section_header(
                ui,
                "PRESETS",
                Some(if state.active_preset_id.is_some() {
                    "Built-in profile active"
                } else {
                    "Custom selection active"
                }),
            );
            ui.add_space(5.0);

            let profiles: Vec<_> = state
                .catalog
                .profiles
                .iter()
                .map(|p| {
                    (
                        p.id.clone(),
                        format_preset_title(&p.id),
                        p.optimizations.len(),
                        p.apps.len(),
                    )
                })
                .collect();

            ui.columns(profiles.len().max(1), |cols| {
                for (col, (id, label, opt_count, app_count)) in cols.iter_mut().zip(profiles) {
                    let active = state.active_preset_id.as_deref() == Some(id.as_str());
                    let fill = if active { BG_HOVER } else { BG_ELEVATED };
                    let border = if active { ACCENT_BORDER } else { BORDER_SUBTLE };

                    let resp = Frame::new()
                        .fill(fill)
                        .stroke(Stroke::new(1.0_f32, border))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(11, 9))
                        .show(col, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(label)
                                        .size(13.0)
                                        .color(if active { ACCENT } else { TEXT_PRIMARY })
                                        .strong(),
                                );
                                if active {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        theme::pill_badge(ui, "ACTIVE", Tone::Accent);
                                    });
                                }
                            });
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(format!("{opt_count} tweaks | {app_count} apps"))
                                    .monospace()
                                    .size(10.5)
                                    .color(TEXT_MUTED),
                            );
                        })
                        .response
                        .interact(Sense::click());

                    if resp.clicked() && !state.is_busy() && state.select_builtin_preset(&id) {
                        selection_changed = true;
                    }
                }
            });

            ui.add_space(10.0);

            // 2. Live Summary Metrics Strip + Search & Safety Filter bar.
            theme::card_frame().show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    theme::metric_tile(
                        ui,
                        "SELECTED",
                        &format!("{selected_opts} / {total_opts}"),
                        Tone::Accent,
                    );
                    theme::metric_tile(
                        ui,
                        "ADMIN REQUIRED",
                        &format!("{admin_opts} item(s)"),
                        if admin_opts > 0 {
                            Tone::Warn
                        } else {
                            Tone::Ok
                        },
                    );
                    theme::metric_tile(ui, "SAFETY", "100% Reversible", Tone::Ok);
                    if let Some(snap) = &state.live_state {
                        let applied = snap.count_by_state(LiveItemState::WinDustApplied);
                        let custom = snap.count_by_state(LiveItemState::UserCustom);
                        let drifted = snap.count_by_state(LiveItemState::Drifted);
                        let live_tone = if drifted > 0 {
                            Tone::Error
                        } else if custom > 0 {
                            Tone::Warn
                        } else if applied > 0 {
                            Tone::Ok
                        } else {
                            Tone::Neutral
                        };
                        theme::metric_tile(
                            ui,
                            "LIVE STATE",
                            &format!("{applied} WinDust | {custom} custom | {drifted} drifted"),
                            live_tone,
                        );
                    }
                    if !custom_overrides.is_empty() {
                        theme::metric_tile(
                            ui,
                            "CUSTOM OVERRIDES",
                            &format!("{} selected", custom_overrides.len()),
                            Tone::Warn,
                        );
                    }
                    if state.active_preset_id.is_none() {
                        theme::metric_tile(
                            ui,
                            "MODE",
                            &format!("Custom ({})", state.custom_profile_name),
                            Tone::Accent,
                        );
                    }
                });

                ui.add_space(8.0);
                theme::hairline_divider(ui);
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    for filter in [
                        OptSafetyFilter::All,
                        OptSafetyFilter::Safe,
                        OptSafetyFilter::OptIn,
                    ] {
                        let active = state.opt_safety_filter == filter;
                        let fill = if active { ACCENT_TINT } else { BG_SURFACE };
                        let border = if active { ACCENT_BORDER } else { BORDER_SUBTLE };
                        let text = if active { ACCENT } else { TEXT_SECONDARY };
                        if ui
                            .add(
                                Button::new(RichText::new(filter.label()).size(11.5).color(text))
                                    .fill(fill)
                                    .stroke(Stroke::new(1.0_f32, border))
                                    .corner_radius(CornerRadius::same(5)),
                            )
                            .clicked()
                        {
                            state.opt_safety_filter = filter;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            TextEdit::singleline(&mut state.opt_search_query)
                                .desired_width(240.0)
                                .hint_text("Search optimizations, keys, services..."),
                        );
                    });
                });
            });

            ui.add_space(12.0);

            // 3. Collapsible Category Accordions across all 7 OptimizationCategory groups.
            let search_active = !state.opt_search_query.trim().is_empty();
            let everything_available = state.is_app_selected("everything")
                || matches!(
                    state.app_probes.get("everything"),
                    Some(InstallProbe::Preexisting { .. } | InstallProbe::ManagedByWinDust { .. })
                );

            let mut any_visible = false;

            for &category in OptimizationCategory::ALL {
                let matching_items: Vec<_> = optimizations_by_category(category)
                    .into_iter()
                    .filter(|item| state.optimization_matches_filter(item))
                    .collect();

                if matching_items.is_empty() {
                    continue;
                }
                any_visible = true;

                let (cat_selected, cat_total) = state.category_selection_counts(category);
                let expanded = search_active || state.is_category_expanded(category);

                theme::card_frame().show(ui, |ui| {
                    // Accordion Header Row
                    ui.horizontal(|ui| {
                        let header_click = ui
                            .horizontal(|ui| {
                                theme::draw_chevron(
                                    ui,
                                    expanded,
                                    if expanded { ACCENT } else { TEXT_MUTED },
                                );
                                theme::draw_category_icon(
                                    ui,
                                    category,
                                    if cat_selected > 0 {
                                        ACCENT
                                    } else {
                                        TEXT_SECONDARY
                                    },
                                );
                                ui.label(
                                    RichText::new(category.title())
                                        .size(13.5)
                                        .color(TEXT_PRIMARY)
                                        .strong(),
                                );
                                theme::pill_badge(
                                    ui,
                                    &format!("{cat_selected} / {cat_total}"),
                                    if cat_selected > 0 {
                                        Tone::Accent
                                    } else {
                                        Tone::Neutral
                                    },
                                );
                            })
                            .response
                            .interact(Sense::click());

                        if header_click.clicked() && !search_active {
                            state.toggle_category_expanded(category);
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::micro_button(ui, "None", false, !state.is_busy() && cat_selected > 0)
                                .clicked()
                            {
                                state.set_category_optimizations(category, false);
                                selection_changed = true;
                            }
                            if theme::micro_button(
                                ui,
                                "All",
                                false,
                                !state.is_busy() && cat_selected < cat_total,
                            )
                            .clicked()
                            {
                                state.set_category_optimizations(category, true);
                                selection_changed = true;
                            }
                        });
                    });

                    ui.label(
                        RichText::new(category.description())
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );

                    if expanded {
                        ui.add_space(8.0);
                        theme::hairline_divider(ui);
                        ui.add_space(6.0);

                        for item in matching_items {
                            let mut checked = state.is_optimization_selected(item.id);
                            let details_open = state.is_opt_details_expanded(item.id);
                            let (safety_label, safety_tone) = format_safety(item.safety);
                            let live_status = state.live_optimization_status(item.id).cloned();
                            let live_state = live_status.as_ref().map(|s| s.state);
                            let is_custom_override = state.is_selected_custom_override(item.id);
                            let is_highlighted =
                                state.highlighted_opt_id.as_deref() == Some(item.id);
                            let needs_everything = matches!(
                                item.action,
                                OptimizationAction::Service {
                                    requires_app: Some("everything"),
                                    ..
                                }
                            );

                            let row_resp = theme::highlighted_row_frame(checked, is_highlighted)
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if theme::toggle_switch(ui, &mut checked, !state.is_busy())
                                            .changed()
                                        {
                                            state.set_optimization_selected(item.id, checked);
                                            selection_changed = true;
                                        }

                                        ui.add_space(4.0);

                                        ui.vertical(|ui| {
                                            ui.horizontal_wrapped(|ui| {
                                                ui.label(
                                                    RichText::new(item.title)
                                                        .size(13.0)
                                                        .color(TEXT_PRIMARY)
                                                        .strong(),
                                                );
                                                if let Some(live) = live_state {
                                                    let (live_label, live_tone) =
                                                        format_live_state(live);
                                                    theme::pill_badge(ui, live_label, live_tone);
                                                }
                                                theme::pill_badge(ui, safety_label, safety_tone);
                                                if item.requires_admin() {
                                                    theme::pill_badge(ui, "ADMIN", Tone::Warn);
                                                }
                                                if needs_everything
                                                    && checked
                                                    && !everything_available
                                                {
                                                    theme::pill_badge(
                                                        ui,
                                                        "REQUIRES EVERYTHING",
                                                        Tone::Error,
                                                    );
                                                }

                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if theme::micro_button(
                                                            ui,
                                                            if details_open {
                                                                "Hide Details"
                                                            } else {
                                                                "Details"
                                                            },
                                                            details_open,
                                                            true,
                                                        )
                                                        .clicked()
                                                        {
                                                            state.toggle_opt_details(item.id);
                                                        }
                                                    },
                                                );
                                            });

                                            ui.label(
                                                RichText::new(item.description)
                                                    .size(11.5)
                                                    .color(TEXT_SECONDARY),
                                            );

                                            ui.horizontal_wrapped(|ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "Impact: {}",
                                                        item.impact
                                                    ))
                                                    .size(11.0)
                                                    .color(TEXT_MUTED),
                                                );
                                            });

                                            if is_custom_override {
                                                ui.add_space(3.0);
                                                ui.label(
                                                    RichText::new(
                                                        "Custom setting notice: this option overrides a user-customized setting (100% reversible via Rollback).",
                                                    )
                                                    .size(11.0)
                                                    .color(Tone::Warn.fg()),
                                                );
                                            }

                                            if details_open {
                                                ui.add_space(5.0);
                                                Frame::new()
                                                    .fill(theme::BG_BASE)
                                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                                    .corner_radius(CornerRadius::same(5))
                                                    .inner_margin(Margin::symmetric(10, 7))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "ID: {} (exact prior values saved to WAL journal before apply)",
                                                                item.id
                                                            ))
                                                            .monospace()
                                                            .size(10.5)
                                                            .color(TEXT_MUTED),
                                                        );
                                                        if let Some(status) = &live_status {
                                                            let (lbl, tone) =
                                                                format_live_state(status.state);
                                                            ui.add_space(2.0);
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "Live state: {lbl} -- {}",
                                                                    status.detail
                                                                ))
                                                                .monospace()
                                                                .size(10.5)
                                                                .color(tone.fg()),
                                                            );
                                                        }
                                                        ui.add_space(3.0);
                                                        for line in
                                                            describe_optimization_details(&item)
                                                        {
                                                            ui.label(
                                                                RichText::new(line)
                                                                    .monospace()
                                                                    .size(10.8)
                                                                    .color(TEXT_PRIMARY),
                                                            );
                                                        }
                                                    });
                                            }
                                        });
                                    });
                                })
                                .response;

                            if state.scroll_to_opt_id.as_deref() == Some(item.id) {
                                row_resp.scroll_to_me(Some(Align::Center));
                                state.scroll_to_opt_id = None;
                            }
                            ui.add_space(4.0);
                        }
                    }
                });

                ui.add_space(8.0);
            }

            if !any_visible {
                theme::card_frame().show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "No optimizations match the active safety filter and search query.",
                        )
                        .color(TEXT_SECONDARY),
                    );
                });
            }
        });

    if selection_changed {
        queue.push(QueuedCmd::new("Updating plan...", state.refresh_plan_cmd()));
    }
}
