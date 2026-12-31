use egui::{Align, Button, CornerRadius, Layout, RichText, ScrollArea, Stroke, TextEdit, Ui};
use windust_catalog::{AppCategory, AppEntry};
use windust_core::{UpgradeStatus, i18n};

use crate::present::{
    format_app_sources, format_catalog_trust, format_probe, format_rank_badge, format_stars,
    format_tier, format_upgrade_status, tr,
};
use crate::state::{AppTierFilter, GuiState};
use crate::theme::{
    self, BG_SURFACE, BORDER_SUBTLE, GOLD, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Header actions for the `App Replacements` view.
pub fn draw_header_actions(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let enabled = !state.is_busy();
    let s = i18n::strings(state.lang);
    if theme::secondary_button(
        ui,
        tr(state.lang, "Upgrade Apps", "Actualizar Apps"),
        enabled,
    )
    .clicked()
    {
        queue.push(QueuedCmd::new(
            tr(
                state.lang,
                "Upgrading managed apps...",
                "Actualizando apps gestionadas...",
            ),
            WorkerCmd::UpgradeApps { dry_run: false },
        ));
    }
    if theme::secondary_button(ui, tr(state.lang, "Check Upgrades", "Comprobar"), enabled).clicked()
    {
        queue.push(QueuedCmd::new(
            tr(
                state.lang,
                "Checking managed app upgrades...",
                "Comprobando actualizaciones...",
            ),
            WorkerCmd::UpgradeApps { dry_run: true },
        ));
    }
    if theme::secondary_button(ui, s.action_refresh, enabled).clicked() {
        queue.push(QueuedCmd::new("Probing apps...", WorkerCmd::ProbeAll));
    }
    theme::pill_badge(
        ui,
        &format!(
            "{}/{} SEL",
            state.selected_apps.len(),
            state.catalog.apps.len()
        ),
        if state.selected_apps.is_empty() {
            Tone::Neutral
        } else {
            Tone::Accent
        },
    );
}

/// Main body for the `App Replacements` view (Category filter bar + ranked responsive cards).
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let mut selection_changed = false;
    let available_width = ui.available_width();
    // 2-column responsive grid when central width >= 760px (corresponds to ~980px window width).
    let two_columns = available_width >= 760.0;

    // Top filter & search card.
    theme::card_frame().show(ui, |ui| {
        // Horizontal scrollable category chip bar.
        ScrollArea::horizontal()
            .id_salt("app_categories_bar")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    category_chip(
                        ui,
                        "All Categories",
                        state.selected_app_category.is_none(),
                        || {
                            state.selected_app_category = None;
                        },
                    );
                    for cat in state.catalog.categories_present() {
                        let active = state.selected_app_category == Some(cat);
                        category_chip(ui, cat.title(), active, || {
                            state.selected_app_category = Some(cat);
                        });
                    }
                });
            });

        ui.add_space(6.0);
        theme::hairline_divider(ui);
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            for tier_filter in [
                AppTierFilter::All,
                AppTierFilter::Stable,
                AppTierFilter::RustEdge,
            ] {
                let active = state.app_tier_filter == tier_filter;
                let fill = if active { theme::INVERT_BG } else { BG_SURFACE };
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
                if ui
                    .add(
                        Button::new(
                            RichText::new(tier_filter.label_for(state.lang))
                                .size(11.0)
                                .color(text)
                                .strong(),
                        )
                        .fill(fill)
                        .stroke(Stroke::new(1.0_f32, border))
                        .corner_radius(CornerRadius::ZERO),
                    )
                    .clicked()
                {
                    state.app_tier_filter = tier_filter;
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(
                    TextEdit::singleline(&mut state.app_search_query)
                        .desired_width(240.0)
                        .hint_text("Search apps, author, stack..."),
                );
            });
        });
    });

    ui.add_space(10.0);

    // Compact managed-app upgrade result panel when present.
    draw_upgrade_result_panel(ui, state);

    // Grouped bottleneck sections with ranked app cards.
    ScrollArea::vertical()
        .id_salt("apps_catalog_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let categories: Vec<AppCategory> = match state.selected_app_category {
                Some(cat) => vec![cat],
                None => state.catalog.categories_present(),
            };

            let mut any_rendered = false;

            for cat in categories {
                let apps: Vec<AppEntry> = state
                    .catalog
                    .apps_in_category(cat)
                    .into_iter()
                    .filter(|app| state.app_matches_filter(&app.id))
                    .cloned()
                    .collect();

                if apps.is_empty() {
                    continue;
                }
                any_rendered = true;

                // Bottleneck category section header.
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(cat.title())
                            .size(14.0)
                            .color(TEXT_PRIMARY)
                            .strong(),
                    );
                    ui.label(RichText::new("--").size(12.0).color(TEXT_MUTED));
                    ui.label(
                        RichText::new(cat.replaces_label())
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} option(s)", apps.len()))
                                .monospace()
                                .size(10.5)
                                .color(TEXT_MUTED),
                        );
                    });
                });
                ui.add_space(5.0);

                if two_columns {
                    for pair in apps.chunks(2) {
                        ui.columns(2, |cols| {
                            if let Some(left) = pair.first()
                                && draw_app_card(&mut cols[0], state, left)
                            {
                                selection_changed = true;
                            }
                            if let Some(right) = pair.get(1)
                                && draw_app_card(&mut cols[1], state, right)
                            {
                                selection_changed = true;
                            }
                        });
                        ui.add_space(6.0);
                    }
                } else {
                    for app in &apps {
                        if draw_app_card(ui, state, app) {
                            selection_changed = true;
                        }
                        ui.add_space(6.0);
                    }
                }

                ui.add_space(10.0);
            }

            if !any_rendered {
                theme::card_frame().show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "No applications match the active category, tier, or search query.",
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

fn draw_upgrade_result_panel(ui: &mut Ui, state: &mut GuiState) {
    if let Some(err) = state.upgrade_error.clone() {
        theme::banner_frame(Tone::Error).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::pill_badge(ui, "UPGRADE ERROR", Tone::Error);
                ui.label(RichText::new(err).size(12.0).color(Tone::Error.fg()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::micro_button(ui, "Dismiss", false, true).clicked() {
                        state.upgrade_error = None;
                    }
                });
            });
        });
        ui.add_space(8.0);
        return;
    }

    let Some(report) = state.last_upgrade.clone() else {
        return;
    };

    let has_failures = report
        .items
        .iter()
        .any(|i| matches!(i.status, UpgradeStatus::Failed(_)));
    let tone = if has_failures || !report.warnings.is_empty() {
        Tone::Warn
    } else {
        Tone::Ok
    };

    theme::banner_frame(tone).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            theme::pill_badge(
                ui,
                if report.dry_run {
                    "UPGRADE DRY-RUN"
                } else {
                    "MANAGED APP UPGRADES"
                },
                tone,
            );
            let (trust_label, trust_tone) = format_catalog_trust(&report.catalog_trust);
            theme::pill_badge(ui, &trust_label, trust_tone);
            ui.label(
                RichText::new(format!("{} app(s) inspected", report.items.len()))
                    .monospace()
                    .size(10.8)
                    .color(TEXT_SECONDARY),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::micro_button(ui, "Dismiss", false, true).clicked() {
                    state.last_upgrade = None;
                }
            });
        });

        for warning in &report.warnings {
            ui.add_space(3.0);
            ui.label(
                RichText::new(format!("Warning: {warning}"))
                    .size(11.2)
                    .color(Tone::Warn.fg()),
            );
        }

        if report.items.is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new("No WinDust-managed applications found to upgrade.")
                    .size(11.5)
                    .color(TEXT_SECONDARY),
            );
        } else {
            ui.add_space(6.0);
            for item in &report.items {
                let (status_label, status_tone) = format_upgrade_status(&item.status);
                theme::row_frame(false).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        theme::pill_badge(ui, status_label, status_tone);
                        ui.label(
                            RichText::new(&item.app_name)
                                .size(12.2)
                                .color(TEXT_PRIMARY)
                                .strong(),
                        );
                        theme::pill_badge(ui, &item.provider, Tone::Neutral);
                        if let (Some(curr), Some(target)) =
                            (&item.current_version, &item.target_version)
                        {
                            ui.label(
                                RichText::new(format!("{curr} -> {target}"))
                                    .monospace()
                                    .size(10.5)
                                    .color(TEXT_MUTED),
                            );
                        }
                    });
                    if let UpgradeStatus::Failed(reason) = &item.status {
                        ui.add_space(2.0);
                        ui.label(RichText::new(reason).size(11.2).color(Tone::Error.fg()));
                    }
                });
                ui.add_space(3.0);
            }
        }
    });
    ui.add_space(10.0);
}

fn category_chip(ui: &mut Ui, label: &str, active: bool, mut on_click: impl FnMut()) {
    let fill = if active { theme::INVERT_BG } else { BG_SURFACE };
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
    if ui
        .add(
            Button::new(RichText::new(label).size(11.0).color(text).strong())
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, border))
                .corner_radius(CornerRadius::ZERO),
        )
        .clicked()
    {
        on_click();
    }
}

/// Renders an executive ranked replacement app card. Returns `true` if toggled.
fn draw_app_card(ui: &mut Ui, state: &mut GuiState, app: &AppEntry) -> bool {
    let mut selected = state.is_app_selected(&app.id);
    let mut toggled = false;
    let (rank_label, rank_tone) = format_rank_badge(app.rank);
    let (tier_label, tier_tone) = format_tier(app.tier);
    let (probe_label, probe_tone) = format_probe(state.app_probes.get(&app.id));
    let is_highlighted = state.highlighted_app_id.as_deref() == Some(app.id.as_str());

    let card_resp = theme::highlighted_selectable_card_frame(selected, is_highlighted)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Row 1: Rank badge + App Name + Author on left; Probe dot + Toggle switch on right.
            ui.horizontal(|ui| {
                theme::pill_badge(ui, &rank_label, rank_tone);
                ui.label(
                    RichText::new(&app.name)
                        .size(13.5)
                        .color(TEXT_PRIMARY)
                        .strong(),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::toggle_switch(ui, &mut selected, !state.is_busy()).changed() {
                        state.set_app_selected(&app.id, selected);
                        toggled = true;
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(probe_label).size(10.8).color(probe_tone.fg()));
                    theme::status_dot(ui, probe_tone.fg());
                });
            });

            // Author line
            if !app.author.is_empty() {
                ui.label(
                    RichText::new(format!("by {}", app.author))
                        .size(11.0)
                        .color(TEXT_MUTED),
                );
            }

            ui.add_space(4.0);

            // Row 2: GitHub Stars (5-point vector star) | Stack pill | Tier pill | Source pill.
            ui.horizontal_wrapped(|ui| {
                if let Some(stars) = app.github_stars {
                    theme::draw_star_icon(ui, GOLD);
                    ui.label(
                        RichText::new(format_stars(stars))
                            .monospace()
                            .size(11.0)
                            .color(GOLD),
                    );
                } else {
                    theme::pill_badge(ui, "Classic Win32", Tone::Neutral);
                }

                if !app.stack.is_empty() {
                    theme::pill_badge(ui, &app.stack, Tone::Neutral);
                }
                theme::pill_badge(ui, tier_label, tier_tone);
                theme::pill_badge(ui, format_app_sources(app), Tone::Neutral);
            });

            ui.add_space(5.0);

            // Row 3: Concise impact note explaining why it outperforms the Windows default.
            let note = if app.impact_note.is_empty() {
                app.description.as_str()
            } else {
                app.impact_note.as_str()
            };
            ui.label(RichText::new(note).size(11.8).color(TEXT_SECONDARY));
        })
        .response;

    if state.scroll_to_app_id.as_deref() == Some(app.id.as_str()) {
        card_resp.scroll_to_me(Some(Align::Center));
        state.scroll_to_app_id = None;
    }

    toggled
}
