use egui::{
    Align, Button, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui,
};
use windust_core::{AppPresetId, LiveItemState, i18n};
use windust_winops::{
    DnsPreset, InstallProbe, OptimizationAction, OptimizationCategory, OptimizationTier,
    PowerSchemePreset, all_optimizations, optimizations_by_category,
};

use crate::present::{
    describe_optimization_details, format_app_preset_desc, format_app_preset_title,
    format_dns_preset, format_live_state_for, format_optimization_tier,
    format_optimization_tooltip, format_power_scheme, format_preset_title, format_safety,
    is_home_gated_optimization, tr,
};
use crate::state::{GuiState, OptLiveStateFilter, OptSafetyFilter, ProfileIoMode};
use crate::theme::{
    self, ACCENT, BG_ELEVATED, BG_HOVER, BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Header actions for the `Optimizations` view (`Refresh` live state, `Import` / `Export` `profile.toml`).
pub fn draw_header_actions(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let enabled = !state.is_busy();
    let lang = state.lang;
    let s = i18n::strings(lang);
    if theme::secondary_button(ui, s.action_refresh, enabled).clicked() {
        queue.push(QueuedCmd::new(
            tr(
                lang,
                "Inspecting live state...",
                "Inspeccionando estado en vivo...",
            ),
            WorkerCmd::RefreshLiveState,
        ));
    }
    if theme::secondary_button(ui, s.action_export, enabled).clicked() {
        state.open_profile_modal(ProfileIoMode::Export);
    }
    if theme::secondary_button(ui, s.action_import, enabled).clicked() {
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
                    let border = if active {
                        theme::BORDER_HIGH
                    } else {
                        BORDER_SUBTLE
                    };

                    let resp = Frame::new()
                        .fill(fill)
                        .stroke(Stroke::new(1.0_f32, border))
                        .corner_radius(CornerRadius::ZERO)
                        .inner_margin(Margin::symmetric(10, 8))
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

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(tr(state.lang, "Safety:", "Seguridad:"))
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
                    for filter in [
                        OptSafetyFilter::All,
                        OptSafetyFilter::Safe,
                        OptSafetyFilter::OptIn,
                    ] {
                        let active = state.opt_safety_filter == filter;
                        let fill = if active {
                            theme::INVERT_BG
                        } else {
                            BG_SURFACE
                        };
                        let border = if active {
                            theme::BORDER_HIGH
                        } else {
                            BORDER_SUBTLE
                        };
                        let text = if active {
                            theme::INVERT_FG
                        } else {
                            TEXT_SECONDARY
                        };
                        let label = filter.label_for(state.lang);
                        if ui
                            .add(
                                Button::new(RichText::new(label).size(11.0).color(text).strong())
                                    .fill(fill)
                                    .stroke(Stroke::new(1.0_f32, border))
                                    .corner_radius(CornerRadius::ZERO),
                            )
                            .clicked()
                        {
                            state.opt_safety_filter = filter;
                        }
                    }

                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(tr(state.lang, "Live State:", "Estado:"))
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
                    for live_filter in OptLiveStateFilter::ALL {
                        let active = state.opt_live_state_filter == *live_filter;
                        let (fill, border, text) = if active {
                            (theme::INVERT_BG, theme::BORDER_HIGH, theme::INVERT_FG)
                        } else {
                            (BG_SURFACE, BORDER_SUBTLE, TEXT_SECONDARY)
                        };
                        let count_suffix = state.live_state.as_ref().and_then(|snap| match live_filter {
                            OptLiveStateFilter::All => None,
                            OptLiveStateFilter::Drifted => {
                                Some(snap.count_by_state(LiveItemState::Drifted))
                            }
                            OptLiveStateFilter::Custom => {
                                Some(snap.count_by_state(LiveItemState::UserCustom))
                            }
                            OptLiveStateFilter::WinDust => {
                                Some(snap.count_by_state(LiveItemState::WinDustApplied))
                            }
                        });
                        let chip_label = match count_suffix {
                            Some(n) => format!("{} ({n})", live_filter.label(state.lang)),
                            None => live_filter.label(state.lang).to_owned(),
                        };
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(chip_label).size(11.0).color(text).strong(),
                                )
                                .fill(fill)
                                .stroke(Stroke::new(1.0_f32, border))
                                .corner_radius(CornerRadius::ZERO),
                            )
                            .clicked()
                        {
                            state.opt_live_state_filter = *live_filter;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            TextEdit::singleline(&mut state.opt_search_query)
                                .desired_width(185.0)
                                .hint_text(tr(
                                    state.lang,
                                    "Filter keys, services...",
                                    "Filtrar claves, servicios...",
                                )),
                        );
                    });
                });
            });

            ui.add_space(12.0);

            // 2b. Cohesion Presets, Power Scheme & DNS Presets (v0.4 Ecosystem Controls).
            draw_ecosystem_controls(ui, state, &mut selection_changed);

            ui.add_space(12.0);

            // 3. Collapsible Category Accordions split cleanly into Tier 0 (Safe/Offline) and Tier 1 (Opt-in).
            let search_active = !state.opt_search_query.trim().is_empty()
                || state.opt_live_state_filter != OptLiveStateFilter::All;
            let everything_available = state.is_app_selected("everything")
                || matches!(
                    state.app_probes.get("everything"),
                    Some(InstallProbe::Preexisting { .. } | InstallProbe::ManagedByWinDust { .. })
                );

            let tier0_categories: Vec<OptimizationCategory> = OptimizationCategory::ALL
                .iter()
                .copied()
                .filter(|cat| {
                    !matches!(
                        cat,
                        OptimizationCategory::Tier1AppxDebloat
                            | OptimizationCategory::Tier1OptionalFeatures
                    )
                })
                .collect();
            let tier1_categories: Vec<OptimizationCategory> = OptimizationCategory::ALL
                .iter()
                .copied()
                .filter(|cat| {
                    matches!(
                        cat,
                        OptimizationCategory::Tier1AppxDebloat
                            | OptimizationCategory::Tier1OptionalFeatures
                    )
                })
                .collect();

            let mut any_visible = false;

            theme::section_header(
                ui,
                "TIER 0 -- OFFLINE-REVERSIBLE POLICIES & TELEMETRY TASKS",
                Some("Defender, SmartScreen, Firewall, explorer.exe, UserChoice & Windows Update intact"),
            );
            ui.add_space(6.0);

            for category in tier0_categories {
                if draw_category_accordion(
                    ui,
                    state,
                    category,
                    false,
                    search_active,
                    everything_available,
                    &mut selection_changed,
                ) {
                    any_visible = true;
                }
            }

            ui.add_space(10.0);
            theme::hairline_divider(ui);
            ui.add_space(10.0);

            // Clearly separated Tier 1 (Opt-in) section header & explicit opt-in toggle.
            let tier1_selected_count = state.selected_tier1_optimization_ids().len();
            theme::banner_frame(Tone::Warn).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::pill_badge(ui, "TIER 1", Tone::Warn);
                    ui.label(
                        RichText::new("Tier 1 (Opt-in) -- Appx Debloat & Windows Optional Features")
                            .size(13.5)
                            .color(TEXT_PRIMARY)
                            .strong(),
                    );
                    if tier1_selected_count > 0 {
                        theme::pill_badge(
                            ui,
                            &format!("{tier1_selected_count} SELECTED"),
                            Tone::Warn,
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut allow = state.allow_tier1;
                        if theme::toggle_switch(ui, &mut allow, !state.is_busy()).changed() {
                            state.set_allow_tier1(allow);
                            selection_changed = true;
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Allow Tier 1")
                                .size(12.0)
                                .color(if state.allow_tier1 {
                                    Tone::Warn.fg()
                                } else {
                                    TEXT_SECONDARY
                                })
                                .strong(),
                        );
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Tier 1 items are never part of default Tier 0 presets. Appx removal rollback requires online Microsoft Store / WinGet connectivity; Windows Optional Features may require a reboot.",
                    )
                    .size(11.3)
                    .color(TEXT_SECONDARY),
                );
                if !state.allow_tier1 {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "Enable 'Allow Tier 1' above to unlock Appx Bloatware Removal and Windows Optional Features.",
                        )
                        .size(11.0)
                        .color(Tone::Warn.fg()),
                    );
                }
            });

            ui.add_space(8.0);

            for category in tier1_categories {
                if draw_category_accordion(
                    ui,
                    state,
                    category,
                    true,
                    search_active,
                    everything_available,
                    &mut selection_changed,
                ) {
                    any_visible = true;
                }
            }

            if !any_visible {
                theme::card_frame().show(ui, |ui| {
                    ui.label(
                        RichText::new(tr(
                            state.lang,
                            "No optimizations match the active safety, live-state, and search filters.",
                            "Ninguna optimizacion coincide con los filtros activos de seguridad, estado en vivo y busqueda.",
                        ))
                        .color(TEXT_SECONDARY),
                    );
                });
            }
        });

    if selection_changed {
        queue.push(QueuedCmd::new(
            tr(state.lang, "Updating plan...", "Actualizando plan..."),
            state.refresh_plan_cmd(),
        ));
    }
}

/// Renders the v0.4 Cohesion Presets (4 star combos), optional Power Scheme, and optional DNS preset selectors.
fn draw_ecosystem_controls(ui: &mut Ui, state: &mut GuiState, selection_changed: &mut bool) {
    let lang = state.lang;
    let s = i18n::strings(lang);
    let enabled = !state.is_busy();

    theme::section_header(ui, s.header_power_dns_presets, Some(s.presets_backup_hint));
    ui.add_space(5.0);

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());

        // 1. Curated Cohesion Presets (4 flagship combos).
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(s.presets_label)
                    .monospace()
                    .size(10.5)
                    .color(TEXT_SECONDARY)
                    .strong(),
            );
            theme::pill_badge(
                ui,
                &format!(
                    "{} / {}",
                    state.selected_app_presets.len(),
                    AppPresetId::STAR_COMBOS.len()
                ),
                if state.selected_app_presets.is_empty() {
                    Tone::Neutral
                } else {
                    Tone::Accent
                },
            );
        });
        ui.add_space(6.0);

        let star_combos = AppPresetId::STAR_COMBOS;
        ui.columns(2, |cols| {
            for (idx, &preset) in star_combos.iter().enumerate() {
                let col = &mut cols[idx % 2];
                let mut selected = state.is_app_preset_selected(preset);
                let tooltip = format!(
                    "{}\n{}",
                    format_app_preset_desc(preset, lang),
                    s.presets_backup_hint
                );
                let resp = theme::row_frame(selected)
                    .show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if theme::toggle_switch(ui, &mut selected, enabled).changed() {
                                state.set_app_preset_selected(preset, selected);
                                *selection_changed = true;
                            }
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format_app_preset_title(preset, lang))
                                        .size(12.2)
                                        .color(TEXT_PRIMARY)
                                        .strong(),
                                );
                                ui.label(
                                    RichText::new(format_app_preset_desc(preset, lang))
                                        .size(10.8)
                                        .color(TEXT_SECONDARY),
                                );
                            });
                        });
                    })
                    .response;
                resp.on_hover_text(tooltip);
                col.add_space(4.0);
            }
        });

        ui.add_space(6.0);
        theme::hairline_divider(ui);
        ui.add_space(8.0);

        // 2. Optional Power Scheme selector with battery laptop hint.
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(s.power_label)
                    .monospace()
                    .size(10.5)
                    .color(TEXT_SECONDARY)
                    .strong(),
            );
            if state.system.is_battery_device == Some(true) {
                theme::pill_badge(
                    ui,
                    tr(lang, "BATTERY / LAPTOP", "BATERIA / PORTATIL"),
                    Tone::Warn,
                );
            }
            for option in [
                None,
                Some(PowerSchemePreset::Balanced),
                Some(PowerSchemePreset::HighPerformance),
                Some(PowerSchemePreset::UltimatePerformance),
            ] {
                let active = state.selected_power_scheme == option;
                let fill = if active {
                    theme::INVERT_BG
                } else {
                    BG_SURFACE
                };
                let border = if active {
                    theme::BORDER_HIGH
                } else {
                    BORDER_SUBTLE
                };
                let text = if active {
                    theme::INVERT_FG
                } else {
                    TEXT_SECONDARY
                };
                let btn = ui.add_enabled(
                    enabled,
                    Button::new(
                        RichText::new(format_power_scheme(option, lang))
                            .size(11.0)
                            .color(text)
                            .strong(),
                    )
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::ZERO),
                );
                if btn.clicked() && !active {
                    state.set_power_scheme(option);
                    *selection_changed = true;
                }
            }
        });

        if let Some(scheme) = state.selected_power_scheme {
            ui.add_space(3.0);
            if scheme.warns_on_battery() {
                ui.label(
                    RichText::new(s.power_battery_hint)
                        .size(11.0)
                        .color(Tone::Warn.fg()),
                );
            } else {
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Reversible: active power scheme GUID is recorded in the WAL journal before switching.",
                        "Reversible: el GUID del plan de energia actual se guarda en el diario WAL antes de cambiar.",
                    ))
                    .size(11.0)
                    .color(TEXT_MUTED),
                );
            }
        }

        ui.add_space(8.0);
        theme::hairline_divider(ui);
        ui.add_space(8.0);

        // 3. Optional DNS preset selector (Cloudflare, Quad9, Mullvad, NextDNS, DHCP).
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(s.dns_label)
                    .monospace()
                    .size(10.5)
                    .color(TEXT_SECONDARY)
                    .strong(),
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
                let fill = if active {
                    theme::INVERT_BG
                } else {
                    BG_SURFACE
                };
                let border = if active {
                    theme::BORDER_HIGH
                } else {
                    BORDER_SUBTLE
                };
                let text = if active {
                    theme::INVERT_FG
                } else {
                    TEXT_SECONDARY
                };
                let btn = ui.add_enabled(
                    enabled,
                    Button::new(
                        RichText::new(format_dns_preset(option, lang))
                            .size(11.0)
                            .color(text)
                            .strong(),
                    )
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::ZERO),
                );
                if btn.clicked() && !active {
                    state.set_dns_preset(option);
                    *selection_changed = true;
                }
            }
        });

        if let Some(dns) = state.selected_dns_preset {
            ui.add_space(3.0);
            let servers_note = if dns.ipv4_servers().is_empty() {
                s.dns_admin_hint.to_owned()
            } else {
                format!(
                    "{}: {} -- {}",
                    format_dns_preset(Some(dns), lang),
                    dns.ipv4_servers().join(", "),
                    s.dns_admin_hint
                )
            };
            ui.label(RichText::new(servers_note).size(11.0).color(TEXT_MUTED));
        }
    });
}

fn draw_category_accordion(
    ui: &mut Ui,
    state: &mut GuiState,
    category: OptimizationCategory,
    is_tier1_section: bool,
    search_active: bool,
    everything_available: bool,
    selection_changed: &mut bool,
) -> bool {
    let matching_items: Vec<_> = optimizations_by_category(category)
        .into_iter()
        .filter(|item| state.optimization_matches_filter(item))
        .collect();

    if matching_items.is_empty() {
        return false;
    }

    let (cat_selected, cat_total) = state.category_selection_counts(category);
    let expanded = search_active || state.is_category_expanded(category);
    let tier1_unlocked = !is_tier1_section || state.allow_tier1;
    let is_home = state.is_windows_home();

    theme::card_frame().show(ui, |ui| {
        // Accordion Header Row
        ui.horizontal(|ui| {
            let header_click = ui
                .horizontal(|ui| {
                    theme::draw_chevron(ui, expanded, if expanded { ACCENT } else { TEXT_MUTED });
                    theme::draw_category_icon(
                        ui,
                        category,
                        if is_tier1_section {
                            Tone::Warn.fg()
                        } else if cat_selected > 0 {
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
                    if is_tier1_section {
                        theme::pill_badge(ui, "TIER 1", Tone::Warn);
                    }
                    theme::pill_badge(
                        ui,
                        &format!("{cat_selected} / {cat_total}"),
                        if cat_selected > 0 {
                            if is_tier1_section {
                                Tone::Warn
                            } else {
                                Tone::Accent
                            }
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
                    *selection_changed = true;
                }
                if theme::micro_button(
                    ui,
                    "All",
                    false,
                    !state.is_busy() && tier1_unlocked && cat_selected < cat_total,
                )
                .clicked()
                {
                    for item in optimizations_by_category(category) {
                        if is_home && is_home_gated_optimization(item.id) {
                            continue;
                        }
                        state.set_optimization_selected(item.id, true);
                    }
                    *selection_changed = true;
                }
            });
        });

        ui.label(
            RichText::new(category.description())
                .size(11.5)
                .color(TEXT_MUTED),
        );

        // Inline Windows 11 Home edition notice on WUfB or Optional Features categories.
        if is_home && category == OptimizationCategory::WindowsUpdatePolicy {
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Windows 11 Home notice: WUfB deferral policies (Security-Only) require Windows 11 Pro, Enterprise, or Education and are blocked by pre-flight on Home.",
                )
                .size(11.2)
                .color(Tone::Warn.fg()),
            );
        } else if is_home && category == OptimizationCategory::Tier1OptionalFeatures {
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Windows 11 Home notice: Windows Sandbox and Hyper-V require Windows 11 Pro/Enterprise/Education, while WSL2 remains supported and selectable on Home.",
                )
                .size(11.2)
                .color(Tone::Warn.fg()),
            );
        }

        if expanded {
            ui.add_space(8.0);
            theme::hairline_divider(ui);
            ui.add_space(6.0);

            for item in matching_items {
                let mut checked = state.is_optimization_selected(item.id);
                let details_open = state.is_opt_details_expanded(item.id);
                let (safety_label, safety_tone) = format_safety(item.safety);
                let item_is_tier1 = item.tier() == OptimizationTier::Tier1;
                let (tier_label, tier_tone) = format_optimization_tier(item.tier());
                let live_status = state.live_optimization_status(item.id).cloned();
                let live_state = live_status.as_ref().map(|s| s.state);
                let is_custom_override = state.is_selected_custom_override(item.id);
                let home_warning = state.home_edition_warning_for_opt(item.id);
                let is_highlighted = state.highlighted_opt_id.as_deref() == Some(item.id);
                let needs_everything = matches!(
                    item.action,
                    OptimizationAction::Service {
                        requires_app: Some("everything"),
                        ..
                    }
                );
                let toggle_enabled = !state.is_busy()
                    && (!item_is_tier1 || state.allow_tier1)
                    && (home_warning.is_none() || checked);

                let tooltip = format_optimization_tooltip(&item, state.lang);
                let row_resp = theme::highlighted_row_frame(checked, is_highlighted)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if theme::toggle_switch(ui, &mut checked, toggle_enabled).changed() {
                                state.set_optimization_selected(item.id, checked);
                                *selection_changed = true;
                            }

                            ui.add_space(4.0);

                            ui.vertical(|ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(item.title)
                                            .size(13.0)
                                            .color(TEXT_PRIMARY)
                                            .strong(),
                                    )
                                    .on_hover_text(&tooltip);
                                    if item_is_tier1 {
                                        theme::pill_badge(ui, tier_label, tier_tone);
                                    }
                                    if let Some(live) = live_state {
                                        let (live_label, live_tone) =
                                            format_live_state_for(live, state.lang);
                                        theme::pill_badge(ui, live_label, live_tone);
                                    }
                                    theme::pill_badge(ui, safety_label, safety_tone);
                                    if item.requires_admin() {
                                        theme::pill_badge(ui, "ADMIN", Tone::Warn);
                                    }
                                    if home_warning.is_some() {
                                        theme::pill_badge(ui, "PRO / ENT REQUIRED", Tone::Warn);
                                    } else if is_home && item.id == "feature_wsl2" {
                                        theme::pill_badge(ui, "HOME OK", Tone::Ok);
                                    }
                                    if needs_everything && checked && !everything_available {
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

                                // Inline metadata for Tier 1 Appx (PackageFamilyName + StoreId + online rollback note).
                                if let OptimizationAction::AppxDebloat {
                                    package_family_name,
                                    store_id,
                                    ..
                                } = item.action
                                {
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "PFN: {package_family_name}  |  StoreId: {store_id}"
                                        ))
                                        .monospace()
                                        .size(10.5)
                                        .color(TEXT_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(
                                            "Online rollback note: restoring this package via Rollback requires Microsoft Store / WinGet internet connectivity.",
                                        )
                                        .size(10.8)
                                        .color(Tone::Warn.fg()),
                                    );
                                }

                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}: {}",
                                            tr(state.lang, "Impact", "Impacto"),
                                            item.impact
                                        ))
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                    )
                                    .on_hover_text(&tooltip);
                                });

                                if let Some(warning) = home_warning {
                                    ui.add_space(3.0);
                                    ui.label(
                                        RichText::new(warning)
                                            .size(11.0)
                                            .color(Tone::Warn.fg()),
                                    );
                                }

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
                                        .corner_radius(CornerRadius::ZERO)
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.label(
                                                RichText::new(format!(
                                                    "ID: {} (exact prior state saved to WAL journal before apply)",
                                                    item.id
                                                ))
                                                .monospace()
                                                .size(10.5)
                                                .color(TEXT_MUTED),
                                            );
                                            if let Some(status) = &live_status {
                                                let (lbl, tone) =
                                                    format_live_state_for(status.state, state.lang);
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
                                            for line in describe_optimization_details(&item) {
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
    true
}
