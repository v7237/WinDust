use egui::{
    Align, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    Ui, Vec2,
};
use windust_core::{AppPresetId, LiveItemState, PresetBaseDir, i18n, preset_spec};
use windust_winops::{
    DnsPreset, InstallProbe, OptimizationAction, OptimizationCategory, OptimizationItem,
    OptimizationTier, PowerSchemePreset, all_optimizations, optimizations_by_category,
};

use crate::present::{
    describe_optimization_details, format_app_preset_desc, format_app_preset_title,
    format_dns_preset, format_live_state_for, format_optimization_tier,
    format_optimization_tooltip, format_power_scheme, format_preset_title, format_safety,
    is_home_gated_optimization, tr,
};
use crate::state::{GuiState, OptLiveStateFilter, OptSafetyFilter, OptSubMode, ProfileIoMode};
use crate::theme::{
    self, BG_BASE, BG_SURFACE, BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Compact console preset button labels (`[SAFE]`, `[BALANCED]`, `[PERF]`, `[RUST-EDGE]`).
fn short_preset_label(profile_id: &str) -> &'static str {
    match profile_id {
        "safe-debloat" => "SAFE",
        "stable" => "BALANCED",
        "performance" => "PERF",
        "rust-edge" => "RUST-EDGE",
        _ => "PRESET",
    }
}

/// Compact live-state tag for dense 1-line table rows.
fn compact_live_tag(state: LiveItemState) -> (&'static str, Tone) {
    match state {
        LiveItemState::WinDustApplied => ("WINDUST", Tone::Ok),
        LiveItemState::UserCustom => ("CUSTOM!", Tone::Warn),
        LiveItemState::Drifted => ("DRIFT!", Tone::Error),
        LiveItemState::WindowsDefault => ("DEFAULT", Tone::Neutral),
    }
}

/// Main body for `[F1] OPTIMIZE`: compact 2-line console control bar + split-pane Tweaks table / NFO Inspector
/// (or crisp tabular Power / DNS / Cohesion Presets selector).
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let mut selection_changed = false;
    let total_opts = all_optimizations().len();
    let selected_opts = state.selected_optimizations.len();
    let admin_opts = state.selected_admin_optimization_count();
    let enabled = !state.is_busy();
    let lang = state.lang;
    let s = i18n::strings(lang);

    // -------------------------------------------------------------------------
    // Top Compact 2-Line Console Control Bar
    // -------------------------------------------------------------------------
    Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);

            // Line 1: Preset buttons | Sub-mode switch | Right-aligned Refresh/Import/Export
            ui.horizontal_wrapped(|ui| {
                let profile_ids: Vec<String> = state
                    .catalog
                    .profiles
                    .iter()
                    .map(|p| p.id.clone())
                    .collect();

                for id in &profile_ids {
                    let active = state.active_preset_id.as_deref() == Some(id.as_str());
                    if ui
                        .add_enabled(
                            enabled,
                            egui::Button::new(
                                RichText::new(format!("[{}]", short_preset_label(id)))
                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                    .color(if active {
                                        theme::INVERT_FG
                                    } else if enabled {
                                        TEXT_PRIMARY
                                    } else {
                                        TEXT_MUTED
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
                            .min_size(Vec2::new(0.0, 19.0)),
                        )
                        .on_hover_text(format_preset_title(id))
                        .clicked()
                        && state.select_builtin_preset(id)
                    {
                        selection_changed = true;
                    }
                }
                if state.active_preset_id.is_none() {
                    theme::console_tag(ui, "CUSTOM", Tone::Warn, false);
                }

                ui.label(
                    RichText::new("|")
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                );

                // Sub-mode switch: [TWEAKS (71)] [POWER/DNS/PRESETS]
                let tweaks_lbl = format!("TWEAKS ({total_opts})");
                if theme::console_chip(ui, &tweaks_lbl, state.opt_sub_mode == OptSubMode::Tweaks)
                    .clicked()
                {
                    state.opt_sub_mode = OptSubMode::Tweaks;
                }

                let eco_count = state.selected_app_presets.len()
                    + usize::from(state.selected_power_scheme.is_some())
                    + usize::from(state.selected_dns_preset.is_some());
                let eco_lbl = if eco_count > 0 {
                    format!("POWER/DNS/PRESETS ({eco_count})")
                } else {
                    "POWER/DNS/PRESETS".to_owned()
                };
                if theme::console_chip(
                    ui,
                    &eco_lbl,
                    state.opt_sub_mode == OptSubMode::PowerDnsPresets,
                )
                .clicked()
                {
                    state.opt_sub_mode = OptSubMode::PowerDnsPresets;
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if theme::console_button(ui, s.action_import, false, enabled).clicked() {
                        state.open_profile_modal(ProfileIoMode::Import);
                    }
                    if theme::console_button(ui, s.action_export, false, enabled).clicked() {
                        state.open_profile_modal(ProfileIoMode::Export);
                    }
                    if theme::console_button(ui, s.action_refresh, false, enabled).clicked() {
                        queue.push(QueuedCmd::new(
                            tr(
                                lang,
                                "Inspecting live state...",
                                "Inspeccionando estado en vivo...",
                            ),
                            WorkerCmd::RefreshLiveState,
                        ));
                    }
                });
            });

            theme::console_separator(ui);

            // Line 2: Filter chips + Tier 1 unlock + Compact search input
            if state.opt_sub_mode == OptSubMode::Tweaks {
                ui.horizontal_wrapped(|ui| {
                    let all_active = state.opt_safety_filter == OptSafetyFilter::All
                        && state.opt_live_state_filter == OptLiveStateFilter::All;
                    if theme::console_chip(ui, "ALL", all_active).clicked() {
                        state.opt_safety_filter = OptSafetyFilter::All;
                        state.opt_live_state_filter = OptLiveStateFilter::All;
                    }
                    if theme::console_chip(
                        ui,
                        "SAFE",
                        state.opt_safety_filter == OptSafetyFilter::Safe,
                    )
                    .clicked()
                    {
                        state.opt_safety_filter =
                            if state.opt_safety_filter == OptSafetyFilter::Safe {
                                OptSafetyFilter::All
                            } else {
                                OptSafetyFilter::Safe
                            };
                    }
                    if theme::console_chip(
                        ui,
                        "TIER1/OPT-IN",
                        state.opt_safety_filter == OptSafetyFilter::OptIn,
                    )
                    .clicked()
                    {
                        state.opt_safety_filter =
                            if state.opt_safety_filter == OptSafetyFilter::OptIn {
                                OptSafetyFilter::All
                            } else {
                                OptSafetyFilter::OptIn
                            };
                    }

                    let custom_count = state
                        .live_state
                        .as_ref()
                        .map(|snap| snap.count_by_state(LiveItemState::UserCustom));
                    let drift_count = state
                        .live_state
                        .as_ref()
                        .map(|snap| snap.count_by_state(LiveItemState::Drifted));
                    let windust_count = state
                        .live_state
                        .as_ref()
                        .map(|snap| snap.count_by_state(LiveItemState::WinDustApplied));

                    let custom_lbl = match custom_count {
                        Some(n) => format!("CUSTOM:{n}"),
                        None => "CUSTOM".to_owned(),
                    };
                    if theme::console_chip(
                        ui,
                        &custom_lbl,
                        state.opt_live_state_filter == OptLiveStateFilter::Custom,
                    )
                    .clicked()
                    {
                        state.opt_live_state_filter =
                            if state.opt_live_state_filter == OptLiveStateFilter::Custom {
                                OptLiveStateFilter::All
                            } else {
                                OptLiveStateFilter::Custom
                            };
                    }

                    let drift_lbl = match drift_count {
                        Some(n) => format!("DRIFT:{n}"),
                        None => "DRIFT".to_owned(),
                    };
                    if theme::console_chip(
                        ui,
                        &drift_lbl,
                        state.opt_live_state_filter == OptLiveStateFilter::Drifted,
                    )
                    .clicked()
                    {
                        state.opt_live_state_filter =
                            if state.opt_live_state_filter == OptLiveStateFilter::Drifted {
                                OptLiveStateFilter::All
                            } else {
                                OptLiveStateFilter::Drifted
                            };
                    }

                    let wd_lbl = match windust_count {
                        Some(n) => format!("WINDUST:{n}"),
                        None => "WINDUST".to_owned(),
                    };
                    if theme::console_chip(
                        ui,
                        &wd_lbl,
                        state.opt_live_state_filter == OptLiveStateFilter::WinDust,
                    )
                    .clicked()
                    {
                        state.opt_live_state_filter =
                            if state.opt_live_state_filter == OptLiveStateFilter::WinDust {
                                OptLiveStateFilter::All
                            } else {
                                OptLiveStateFilter::WinDust
                            };
                    }

                    let t1_label = if state.allow_tier1 {
                        "ALLOW T1:ON"
                    } else {
                        "ALLOW T1:OFF"
                    };
                    if ui
                        .add_enabled(
                            enabled,
                            egui::Button::new(
                                RichText::new(format!("[{t1_label}]"))
                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                    .color(if state.allow_tier1 {
                                        theme::INVERT_FG
                                    } else {
                                        TEXT_SECONDARY
                                    })
                                    .strong(),
                            )
                            .fill(if state.allow_tier1 {
                                theme::INVERT_BG
                            } else {
                                BG_BASE
                            })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if state.allow_tier1 {
                                    theme::BORDER_HIGH
                                } else {
                                    BORDER_SUBTLE
                                },
                            ))
                            .corner_radius(CornerRadius::ZERO)
                            .min_size(Vec2::new(0.0, 19.0)),
                        )
                        .clicked()
                    {
                        let next = !state.allow_tier1;
                        state.set_allow_tier1(next);
                        selection_changed = true;
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let search_w = if ui.available_width() > 200.0 {
                            155.0
                        } else {
                            115.0
                        };
                        theme::console_search_input(
                            ui,
                            &mut state.opt_search_query,
                            tr(lang, "filter...", "filtrar..."),
                            search_w,
                        );
                    });
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "COHESION PRESETS: {}/{} | POWER: {} | DNS: {}",
                            state.selected_app_presets.len(),
                            AppPresetId::STAR_COMBOS.len(),
                            format_power_scheme(state.selected_power_scheme, lang),
                            format_dns_preset(state.selected_dns_preset, lang),
                        ))
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(TEXT_SECONDARY),
                    );
                    if state.system.is_battery_device == Some(true) {
                        theme::console_tag(
                            ui,
                            tr(lang, "BATTERY/LAPTOP", "BATERIA/PORTATIL"),
                            Tone::Warn,
                            false,
                        );
                    }
                });
            }
        });

    ui.add_space(6.0);

    // -------------------------------------------------------------------------
    // Main Body: Split-Pane Tweaks Console OR Power/DNS/Presets Console
    // -------------------------------------------------------------------------
    match state.opt_sub_mode {
        OptSubMode::Tweaks => {
            draw_tweaks_split_pane(
                ui,
                state,
                selected_opts,
                total_opts,
                admin_opts,
                &mut selection_changed,
            );
        }
        OptSubMode::PowerDnsPresets => {
            draw_power_dns_presets_console(ui, state, &mut selection_changed);
        }
    }

    if selection_changed {
        queue.push(QueuedCmd::new(
            tr(state.lang, "Updating plan...", "Actualizando plan..."),
            state.refresh_plan_cmd(),
        ));
    }
}

fn draw_tweaks_split_pane(
    ui: &mut Ui,
    state: &mut GuiState,
    selected_opts: usize,
    total_opts: usize,
    admin_opts: usize,
    selection_changed: &mut bool,
) {
    let avail = ui.available_size();
    let gap = 6.0_f32;
    let left_w = ((avail.x - gap) * 0.64).clamp(360.0, (avail.x - gap - 220.0).max(360.0));
    let right_w = (avail.x - gap - left_w).max(200.0);
    let pane_h = avail.y.max(180.0);

    let everything_available = state.is_app_selected("everything")
        || matches!(
            state.app_probes.get("everything"),
            Some(InstallProbe::Preexisting { .. } | InstallProbe::ManagedByWinDust { .. })
        );

    // Pre-collect visible items grouped by category so we can fall back focused_opt_id cleanly.
    let mut visible_groups: Vec<(OptimizationCategory, Vec<OptimizationItem>)> = Vec::new();
    let mut first_visible_id: Option<&'static str> = None;
    for &cat in OptimizationCategory::ALL {
        let items: Vec<OptimizationItem> = optimizations_by_category(cat)
            .into_iter()
            .filter(|item| state.optimization_matches_filter(item))
            .collect();
        if !items.is_empty() {
            if first_visible_id.is_none() {
                first_visible_id = Some(items[0].id);
            }
            visible_groups.push((cat, items));
        }
    }

    // Ensure focused_opt_id points to an existing optimization (preferring a visible one if none set).
    if state.focused_opt_id.is_none()
        && let Some(first_id) = first_visible_id
    {
        state.focused_opt_id = Some(first_id.to_owned());
    }

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;

        // LEFT PANE (~64%): Dense 1-line Scrollable Optimization Table
        ui.allocate_ui_with_layout(
            Vec2::new(left_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let right_tag = format!("{selected_opts}/{total_opts} SEL | {admin_opts} ADM");
                theme::console_pane(ui, "OPTIMIZATIONS", Some(&right_tag), |ui| {
                    let state_col_w = if left_w >= 470.0 { 66.0 } else { 54.0 };
                    let adm_col_w = 40.0_f32;
                    theme::console_table_header(
                        ui,
                        &[
                            ("SEL", 26.0),
                            ("STATE", state_col_w),
                            ("OPTIMIZATION", 0.0),
                            ("ADM", adm_col_w),
                        ],
                    );

                    let scroll_h = (ui.available_height() - 2.0).max(120.0);
                    ScrollArea::vertical()
                        .id_salt("opt_console_table_scroll")
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            if visible_groups.is_empty() {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(tr(
                                        state.lang,
                                        "No optimizations match the active filters.",
                                        "Ninguna optimizacion coincide con los filtros activos.",
                                    ))
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(TEXT_MUTED),
                                );
                                return;
                            }

                            let is_home = state.is_windows_home();
                            let busy = state.is_busy();

                            for (cat, items) in &visible_groups {
                                let is_t1_cat = matches!(
                                    cat,
                                    OptimizationCategory::Tier1AppxDebloat
                                        | OptimizationCategory::Tier1OptionalFeatures
                                );
                                let (cat_sel, cat_tot) = state.category_selection_counts(*cat);
                                let tier1_unlocked = !is_t1_cat || state.allow_tier1;

                                // Dense 1-line category rule with bulk [ALL] / [NONE]
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    let cat_header = if is_t1_cat {
                                        format!("-- {} [T1] --", cat.title().to_ascii_uppercase())
                                    } else {
                                        format!("-- {} --", cat.title().to_ascii_uppercase())
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(cat_header)
                                                .font(FontId::new(10.0, FontFamily::Monospace))
                                                .color(if is_t1_cat && !state.allow_tier1 {
                                                    TEXT_MUTED
                                                } else {
                                                    TEXT_BRIGHT
                                                })
                                                .strong(),
                                        )
                                        .truncate(),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        if theme::micro_button(
                                            ui,
                                            "NONE",
                                            false,
                                            !busy && cat_sel > 0,
                                        )
                                        .clicked()
                                        {
                                            state.set_category_optimizations(*cat, false);
                                            *selection_changed = true;
                                        }
                                        if theme::micro_button(
                                            ui,
                                            "ALL",
                                            false,
                                            !busy && tier1_unlocked && cat_sel < cat_tot,
                                        )
                                        .clicked()
                                        {
                                            for it in optimizations_by_category(*cat) {
                                                if is_home && is_home_gated_optimization(it.id) {
                                                    continue;
                                                }
                                                state.set_optimization_selected(it.id, true);
                                            }
                                            *selection_changed = true;
                                        }
                                        ui.label(
                                            RichText::new(format!("{cat_sel}/{cat_tot}"))
                                                .font(FontId::new(9.5, FontFamily::Monospace))
                                                .color(TEXT_MUTED),
                                        );
                                    });
                                });

                                // Dense 1-line optimization rows
                                for item in items {
                                    let mut checked = state.is_optimization_selected(item.id);
                                    let focused = state.focused_opt_id.as_deref() == Some(item.id);
                                    let highlighted =
                                        state.highlighted_opt_id.as_deref() == Some(item.id);
                                    let item_is_tier1 = item.tier() == OptimizationTier::Tier1;
                                    let home_warn = state.home_edition_warning_for_opt(item.id);
                                    let toggle_enabled = !busy
                                        && (!item_is_tier1 || state.allow_tier1)
                                        && (home_warn.is_none() || checked);
                                    let live_state = state.live_optimization_state(item.id);

                                    let mut checkbox_toggled = false;
                                    let row_resp = theme::console_row_frame(
                                        ui,
                                        focused,
                                        highlighted,
                                        |ui, primary_fg, dim_fg| {
                                            // Col 1: SEL (26px)
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(26.0, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(26.0);
                                                    ui.set_max_width(26.0);
                                                    if theme::console_checkbox(
                                                        ui,
                                                        &mut checked,
                                                        toggle_enabled,
                                                        focused,
                                                    )
                                                    .changed()
                                                    {
                                                        checkbox_toggled = true;
                                                    }
                                                },
                                            );

                                            // Col 2: STATE (state_col_w)
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(state_col_w, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(state_col_w);
                                                    ui.set_max_width(state_col_w);
                                                    if let Some(live) = live_state {
                                                        let (lbl, tone) = compact_live_tag(live);
                                                        theme::console_tag(ui, lbl, tone, focused);
                                                    } else {
                                                        ui.label(
                                                            RichText::new("[--]")
                                                                .font(FontId::new(
                                                                    9.5,
                                                                    FontFamily::Monospace,
                                                                ))
                                                                .color(dim_fg),
                                                        );
                                                    }
                                                },
                                            );

                                            // Col 3: OPTIMIZATION (flex)
                                            let title_w =
                                                (ui.available_width() - adm_col_w - 6.0).max(60.0);
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(title_w, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(title_w);
                                                    ui.set_max_width(title_w);
                                                    let title_text = RichText::new(item.title)
                                                        .font(FontId::new(
                                                            10.8,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(if !toggle_enabled && !focused {
                                                            TEXT_MUTED
                                                        } else {
                                                            primary_fg
                                                        });
                                                    let title_text = if focused || checked {
                                                        title_text.strong()
                                                    } else {
                                                        title_text
                                                    };
                                                    ui.add(egui::Label::new(title_text).truncate());
                                                },
                                            );

                                            // Col 4: ADM / TIER (adm_col_w)
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(adm_col_w, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(adm_col_w);
                                                    ui.set_max_width(adm_col_w);
                                                    if item_is_tier1 {
                                                        theme::console_tag(
                                                            ui,
                                                            "T1",
                                                            Tone::Warn,
                                                            focused,
                                                        );
                                                    } else if item.requires_admin() {
                                                        theme::console_tag(
                                                            ui,
                                                            "ADM",
                                                            Tone::Warn,
                                                            focused,
                                                        );
                                                    } else {
                                                        ui.label(
                                                            RichText::new("USR")
                                                                .font(FontId::new(
                                                                    9.5,
                                                                    FontFamily::Monospace,
                                                                ))
                                                                .color(dim_fg),
                                                        );
                                                    }
                                                },
                                            );
                                        },
                                    );

                                    if checkbox_toggled {
                                        state.focused_opt_id = Some(item.id.to_owned());
                                        state.set_optimization_selected(item.id, checked);
                                        *selection_changed = true;
                                    } else if row_resp.double_clicked() {
                                        state.focused_opt_id = Some(item.id.to_owned());
                                        if toggle_enabled {
                                            state.set_optimization_selected(item.id, !checked);
                                            *selection_changed = true;
                                        }
                                    } else if row_resp.clicked() {
                                        state.focused_opt_id = Some(item.id.to_owned());
                                    }

                                    let row_resp = row_resp.on_hover_ui(|ui| {
                                        ui.label(
                                            RichText::new(format_optimization_tooltip(
                                                item, state.lang,
                                            ))
                                            .font(FontId::new(10.0, FontFamily::Monospace))
                                            .color(TEXT_PRIMARY),
                                        );
                                    });

                                    if state.scroll_to_opt_id.as_deref() == Some(item.id) {
                                        row_resp.scroll_to_me(Some(Align::Center));
                                        state.scroll_to_opt_id = None;
                                    }
                                }
                            }
                        });
                });
            },
        );

        // RIGHT PANE (~36%): ACiD NFO Inspector for focused optimization
        ui.allocate_ui_with_layout(
            Vec2::new(right_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let focused_item = state
                    .focused_opt_id
                    .as_deref()
                    .and_then(|id| all_optimizations().iter().find(|i| i.id == id))
                    .or_else(|| {
                        first_visible_id
                            .and_then(|id| all_optimizations().iter().find(|i| i.id == id))
                    });

                let right_tag = focused_item.map(|i| i.id);
                theme::console_pane(ui, "INSPECTOR", right_tag, |ui| {
                    let scroll_h = (ui.available_height() - 2.0).max(120.0);
                    ScrollArea::vertical()
                        .id_salt("opt_inspector_scroll")
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            let Some(item) = focused_item else {
                                ui.label(
                                    RichText::new("Select an optimization row to inspect.")
                                        .font(FontId::new(10.5, FontFamily::Monospace))
                                        .color(TEXT_MUTED),
                                );
                                return;
                            };

                            draw_optimization_inspector(
                                ui,
                                state,
                                item,
                                everything_available,
                                selection_changed,
                            );
                        });
                });
            },
        );
    });
}

fn draw_optimization_inspector(
    ui: &mut Ui,
    state: &mut GuiState,
    item: &OptimizationItem,
    everything_available: bool,
    selection_changed: &mut bool,
) {
    let lang = state.lang;
    let busy = state.is_busy();
    let checked = state.is_optimization_selected(item.id);
    let item_is_tier1 = item.tier() == OptimizationTier::Tier1;
    let home_warn = state.home_edition_warning_for_opt(item.id);
    let is_custom_override = state.is_selected_custom_override(item.id);
    let live_status = state.live_optimization_status(item.id).cloned();
    let toggle_enabled =
        !busy && (!item_is_tier1 || state.allow_tier1) && (home_warn.is_none() || checked);
    let needs_everything = matches!(
        item.action,
        OptimizationAction::Service {
            requires_app: Some("everything"),
            ..
        }
    );

    // Header title + action toggle button
    ui.add(
        egui::Label::new(
            RichText::new(item.title)
                .font(FontId::new(12.0, FontFamily::Monospace))
                .color(TEXT_BRIGHT)
                .strong(),
        )
        .wrap(),
    );

    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if item_is_tier1 && !state.allow_tier1 {
            if theme::console_button(ui, "UNLOCK TIER 1", false, !busy).clicked() {
                state.set_allow_tier1(true);
                *selection_changed = true;
            }
        } else {
            let btn_lbl = if checked {
                "SELECTED [X]"
            } else {
                "SELECT [ ]"
            };
            if theme::console_button(ui, btn_lbl, checked, toggle_enabled).clicked() {
                state.set_optimization_selected(item.id, !checked);
                *selection_changed = true;
            }
        }
        let (tier_lbl, tier_tone) = format_optimization_tier(item.tier());
        theme::console_tag(ui, tier_lbl, tier_tone, false);
        let (safety_lbl, safety_tone) = format_safety(item.safety);
        theme::console_tag(ui, safety_lbl, safety_tone, false);
    });

    ui.add_space(5.0);
    theme::console_separator(ui);
    ui.add_space(4.0);

    // NFO dot-leader metadata block
    let live_label = live_status
        .as_ref()
        .map(|s| format_live_state_for(s.state, lang).0)
        .unwrap_or("UNSCANNED");
    let reversible_label = match &item.action {
        OptimizationAction::AppxDebloat { .. } => "ONLINE STORE / WINGET",
        OptimizationAction::OptionalFeature { .. } => "DISM WAL (REBOOT MAY APPLY)",
        _ => "100% WAL OFFLINE",
    };

    theme::nfo_kv_line(ui, "ID", item.id, 12, false);
    theme::nfo_kv_line(ui, "CATEGORY", item.category.title(), 12, false);
    theme::nfo_kv_line(
        ui,
        "TIER",
        if item_is_tier1 {
            "TIER 1 (OPT-IN)"
        } else {
            "TIER 0 (OFFLINE)"
        },
        12,
        item_is_tier1,
    );
    theme::nfo_kv_line(
        ui,
        "LIVE STATE",
        live_label,
        12,
        live_status
            .as_ref()
            .is_some_and(|s| matches!(s.state, LiveItemState::Drifted | LiveItemState::UserCustom)),
    );
    theme::nfo_kv_line(
        ui,
        "ADMIN",
        if item.requires_admin() {
            "REQUIRED"
        } else {
            "STANDARD USER"
        },
        12,
        item.requires_admin(),
    );
    theme::nfo_kv_line(ui, "REVERSIBLE", reversible_label, 12, false);

    ui.add_space(5.0);
    theme::console_section_rule(ui, "TECHNICAL TARGET", None);
    ui.add_space(3.0);

    for line in describe_optimization_details(item) {
        ui.add(
            egui::Label::new(
                RichText::new(format!("> {line}"))
                    .font(FontId::new(10.0, FontFamily::Monospace))
                    .color(TEXT_PRIMARY),
            )
            .wrap(),
        );
    }

    if let Some(status) = &live_status {
        ui.add_space(5.0);
        theme::console_section_rule(ui, "HOST vs TARGET", None);
        ui.add_space(3.0);
        let (lbl, tone) = format_live_state_for(status.state, lang);
        ui.horizontal_wrapped(|ui| {
            theme::console_tag(ui, lbl, tone, false);
            ui.add(
                egui::Label::new(
                    RichText::new(&status.detail)
                        .font(FontId::new(10.0, FontFamily::Monospace))
                        .color(TEXT_SECONDARY),
                )
                .wrap(),
            );
        });
    }

    ui.add_space(5.0);
    theme::console_section_rule(ui, "DESCRIPTION", None);
    ui.add_space(3.0);
    ui.add(
        egui::Label::new(
            RichText::new(item.description)
                .font(FontId::new(10.5, FontFamily::Monospace))
                .color(TEXT_PRIMARY),
        )
        .wrap(),
    );
    ui.add_space(3.0);
    ui.add(
        egui::Label::new(
            RichText::new(format!(
                "{}: {}",
                tr(lang, "IMPACT", "IMPACTO"),
                item.impact
            ))
            .font(FontId::new(10.0, FontFamily::Monospace))
            .color(TEXT_SECONDARY),
        )
        .wrap(),
    );

    // Inline safety / edition / override alerts
    if let Some(warning) = home_warn {
        ui.add_space(5.0);
        theme::console_banner(ui, Tone::Warn, "HOME EDITION", warning);
    } else if state.is_windows_home() && item.id == "feature_wsl2" {
        ui.add_space(5.0);
        theme::console_banner(
            ui,
            Tone::Ok,
            "HOME OK",
            "WSL2 is supported and selectable on Windows 11 Home.",
        );
    }

    if is_custom_override {
        ui.add_space(5.0);
        theme::console_banner(
            ui,
            Tone::Warn,
            "CUSTOM OVERRIDE",
            "Overrides a user-customized setting; exact prior value is saved to WAL before apply.",
        );
    }

    if needs_everything && checked && !everything_available {
        ui.add_space(5.0);
        theme::console_banner(
            ui,
            Tone::Error,
            "SAFETY GUARD",
            "Requires Everything selected in [F2] APPS or already installed before disabling WSearch.",
        );
    }
}

/// Crisp NFO tabular selectors for Cohesion Presets (4 items with config paths & backup note),
/// Power Scheme, and DNS Preset.
fn draw_power_dns_presets_console(ui: &mut Ui, state: &mut GuiState, selection_changed: &mut bool) {
    let lang = state.lang;
    let s = i18n::strings(lang);
    let enabled = !state.is_busy();
    let avail = ui.available_size();
    let wide = avail.x >= 720.0;
    let pane_h = avail.y.max(180.0);

    if wide {
        let gap = 6.0_f32;
        let left_w = (avail.x - gap) * 0.52;
        let right_w = (avail.x - gap - left_w).max(240.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            ui.allocate_ui_with_layout(
                Vec2::new(left_w, pane_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    draw_cohesion_presets_pane(ui, state, enabled, selection_changed);
                },
            );

            ui.allocate_ui_with_layout(
                Vec2::new(right_w, pane_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ScrollArea::vertical()
                        .id_salt("opt_power_dns_right_scroll")
                        .auto_shrink([false, false])
                        .max_height(pane_h)
                        .show(ui, |ui| {
                            draw_power_scheme_pane(ui, state, enabled, selection_changed);
                            ui.add_space(6.0);
                            draw_dns_preset_pane(ui, state, enabled, selection_changed);
                        });
                },
            );
        });
    } else {
        ScrollArea::vertical()
            .id_salt("opt_eco_stacked_scroll")
            .auto_shrink([false, false])
            .max_height(pane_h)
            .show(ui, |ui| {
                draw_cohesion_presets_pane(ui, state, enabled, selection_changed);
                ui.add_space(6.0);
                draw_power_scheme_pane(ui, state, enabled, selection_changed);
                ui.add_space(6.0);
                draw_dns_preset_pane(ui, state, enabled, selection_changed);
                let _ = s;
            });
    }
}

fn draw_cohesion_presets_pane(
    ui: &mut Ui,
    state: &mut GuiState,
    enabled: bool,
    selection_changed: &mut bool,
) {
    let lang = state.lang;
    let s = i18n::strings(lang);
    let tag = format!(
        "{}/{} SEL",
        state.selected_app_presets.len(),
        AppPresetId::STAR_COMBOS.len()
    );
    theme::console_pane(ui, s.presets_label, Some(&tag), |ui| {
        ui.add(
            egui::Label::new(
                RichText::new(s.presets_backup_hint)
                    .font(FontId::new(10.0, FontFamily::Monospace))
                    .color(TEXT_SECONDARY),
            )
            .wrap(),
        );
        ui.add_space(4.0);
        theme::console_table_header(
            ui,
            &[("SEL", 26.0), ("PRESET", 0.0), ("TARGET CONFIG", 170.0)],
        );

        let scroll_h = (ui.available_height() - 4.0).max(110.0);
        ScrollArea::vertical()
            .id_salt("cohesion_presets_scroll")
            .auto_shrink([false, false])
            .max_height(scroll_h)
            .show(ui, |ui| {
                for &preset in AppPresetId::STAR_COMBOS {
                    let mut selected = state.is_app_preset_selected(preset);
                    let spec = preset_spec(preset);
                    let base_env = match spec.base_dir {
                        PresetBaseDir::AppData => "%APPDATA%",
                        PresetBaseDir::LocalAppData => "%LOCALAPPDATA%",
                    };
                    let config_path = format!(r"{base_env}\{}", spec.relative_path);

                    let mut toggled = false;
                    let row_resp =
                        theme::console_row_frame(ui, false, selected, |ui, primary_fg, _dim_fg| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(26.0, 18.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    if theme::console_checkbox(ui, &mut selected, enabled, false)
                                        .changed()
                                    {
                                        toggled = true;
                                    }
                                },
                            );
                            let name_w = (ui.available_width() - 176.0).max(90.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(name_w, 18.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format_app_preset_title(preset, lang))
                                                .font(FontId::new(10.8, FontFamily::Monospace))
                                                .color(primary_fg)
                                                .strong(),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                            ui.allocate_ui_with_layout(
                                Vec2::new(170.0, 18.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(spec.file_name)
                                                .font(FontId::new(10.0, FontFamily::Monospace))
                                                .color(TEXT_SECONDARY),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                        });

                    if toggled || (enabled && row_resp.clicked()) {
                        let next = if toggled { selected } else { !selected };
                        state.set_app_preset_selected(preset, next);
                        *selection_changed = true;
                    }

                    // Compact 2-line path + description footer under each preset
                    ui.indent(preset.as_str(), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("PATH: {config_path}"))
                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                    .color(TEXT_MUTED),
                            )
                            .wrap(),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(format_app_preset_desc(preset, lang))
                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                    .color(TEXT_SECONDARY),
                            )
                            .wrap(),
                        );
                    });
                    ui.add_space(4.0);
                }
            });
    });
}

fn draw_power_scheme_pane(
    ui: &mut Ui,
    state: &mut GuiState,
    enabled: bool,
    selection_changed: &mut bool,
) {
    let lang = state.lang;
    let s = i18n::strings(lang);
    let right_tag = format_power_scheme(state.selected_power_scheme, lang);

    theme::console_pane(ui, s.power_label, Some(right_tag), |ui| {
        theme::console_table_header(
            ui,
            &[("SEL", 26.0), ("SCHEME", 0.0), ("GUID / NOTE", 145.0)],
        );

        for option in [
            None,
            Some(PowerSchemePreset::Balanced),
            Some(PowerSchemePreset::HighPerformance),
            Some(PowerSchemePreset::UltimatePerformance),
        ] {
            let active = state.selected_power_scheme == option;
            let mut checked = active;
            let note = match option {
                None => "unchanged",
                Some(p) => p.guid(),
            };
            let mut clicked = false;
            let resp = theme::console_row_frame(ui, active, false, |ui, primary_fg, dim_fg| {
                ui.allocate_ui_with_layout(
                    Vec2::new(26.0, 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if theme::console_checkbox(ui, &mut checked, enabled, active).changed() {
                            clicked = true;
                        }
                    },
                );
                let name_w = (ui.available_width() - 151.0).max(80.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(name_w, 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format_power_scheme(option, lang))
                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                    .color(primary_fg)
                                    .strong(),
                            )
                            .truncate(),
                        );
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(145.0, 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(note)
                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                    .color(dim_fg),
                            )
                            .truncate(),
                        );
                    },
                );
            });
            if (clicked || (enabled && resp.clicked())) && !active {
                state.set_power_scheme(option);
                *selection_changed = true;
            }
        }

        if let Some(scheme) = state.selected_power_scheme {
            ui.add_space(4.0);
            if scheme.warns_on_battery() {
                theme::console_banner(ui, Tone::Warn, "BATTERY", s.power_battery_hint);
            } else {
                ui.add(
                    egui::Label::new(
                        RichText::new(tr(
                            lang,
                            "Reversible: prior power scheme GUID is saved in WAL before switch.",
                            "Reversible: el GUID previo se guarda en WAL antes de cambiar.",
                        ))
                        .font(FontId::new(9.8, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                    )
                    .wrap(),
                );
            }
        }
    });
}

fn draw_dns_preset_pane(
    ui: &mut Ui,
    state: &mut GuiState,
    enabled: bool,
    selection_changed: &mut bool,
) {
    let lang = state.lang;
    let s = i18n::strings(lang);
    let right_tag = format_dns_preset(state.selected_dns_preset, lang);

    theme::console_pane(ui, s.dns_label, Some(right_tag), |ui| {
        theme::console_table_header(
            ui,
            &[("SEL", 26.0), ("PRESET", 0.0), ("IPV4 SERVERS", 145.0)],
        );

        for option in [
            None,
            Some(DnsPreset::Cloudflare),
            Some(DnsPreset::Quad9),
            Some(DnsPreset::Mullvad),
            Some(DnsPreset::NextDns),
            Some(DnsPreset::Dhcp),
        ] {
            let active = state.selected_dns_preset == option;
            let mut checked = active;
            let servers = match option {
                None => "unchanged".to_owned(),
                Some(p) if p.ipv4_servers().is_empty() => "DHCP automatic".to_owned(),
                Some(p) => p.ipv4_servers().join(", "),
            };
            let mut clicked = false;
            let resp = theme::console_row_frame(ui, active, false, |ui, primary_fg, dim_fg| {
                ui.allocate_ui_with_layout(
                    Vec2::new(26.0, 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if theme::console_checkbox(ui, &mut checked, enabled, active).changed() {
                            clicked = true;
                        }
                    },
                );
                let name_w = (ui.available_width() - 151.0).max(80.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(name_w, 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format_dns_preset(option, lang))
                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                    .color(primary_fg)
                                    .strong(),
                            )
                            .truncate(),
                        );
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(145.0, 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&servers)
                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                    .color(dim_fg),
                            )
                            .truncate(),
                        );
                    },
                );
            });
            if (clicked || (enabled && resp.clicked())) && !active {
                state.set_dns_preset(option);
                *selection_changed = true;
            }
        }

        if state.selected_dns_preset.is_some() {
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(s.dns_admin_hint)
                        .font(FontId::new(9.8, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                )
                .wrap(),
            );
        }
    });
}
