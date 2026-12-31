use egui::{
    Align, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    Ui, Vec2,
};
use windust_catalog::{AppCategory, AppEntry, InstallKind};
use windust_core::{UpgradeStatus, i18n};
use windust_winops::InstallProbe;

use crate::present::{
    format_catalog_trust, format_probe, format_stars, format_tier, format_upgrade_status, tr,
};
use crate::state::{AppTierFilter, GuiState};
use crate::theme::{
    self, BG_SURFACE, BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Compact source tag for dense catalog table rows.
fn compact_app_source(app: &AppEntry) -> &'static str {
    match (&app.winget, &app.github_release) {
        (Some(_), Some(_)) => "WG+GH",
        (Some(_), None) => "WINGET",
        (None, Some(_)) => "GH-SHA",
        (None, None) => "NONE",
    }
}

/// Compact install probe tag for dense catalog table rows.
fn compact_probe_tag(probe: Option<&InstallProbe>) -> (&'static str, Tone) {
    match probe {
        Some(InstallProbe::ManagedByWinDust { .. }) => ("MANAGED", Tone::Ok),
        Some(InstallProbe::Preexisting { .. }) => ("PREEX", Tone::Warn),
        Some(InstallProbe::NotInstalled) => ("NEW", Tone::Neutral),
        None => ("--", Tone::Neutral),
    }
}

/// Short readable asset kind label for GitHub Release portable specs.
fn format_install_kind(kind: InstallKind) -> &'static str {
    match kind {
        InstallKind::PortableExe => "portable_exe",
        InstallKind::PortableZip => "portable_zip",
    }
}

/// Main body for `[F2] APPS`: compact 1-line filter bar + 3-pane console layout
/// (vertical scrollable Category index + dense ranked App table + NFO Inspector).
/// Zero horizontal clipping at both `1080x700` and `760x500`.
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let mut selection_changed = false;
    let enabled = !state.is_busy();
    let lang = state.lang;
    let s = i18n::strings(lang);

    // -------------------------------------------------------------------------
    // Top Compact Filter & Command Bar
    // -------------------------------------------------------------------------
    Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);

                for (filter, lbl) in [
                    (AppTierFilter::All, "ALL"),
                    (AppTierFilter::Stable, "STABLE"),
                    (AppTierFilter::RustEdge, "RUST-EDGE"),
                ] {
                    if theme::console_chip(ui, lbl, state.app_tier_filter == filter).clicked() {
                        state.app_tier_filter = filter;
                    }
                }

                let search_w = if ui.available_width() > 540.0 {
                    165.0
                } else {
                    120.0
                };
                theme::console_search_input(
                    ui,
                    &mut state.app_search_query,
                    tr(lang, "filter apps...", "filtrar apps..."),
                    search_w,
                );

                let sel_tag = format!("{}/{}", state.selected_apps.len(), state.catalog.apps.len());
                theme::console_tag(
                    ui,
                    &sel_tag,
                    if state.selected_apps.is_empty() {
                        Tone::Neutral
                    } else {
                        Tone::Accent
                    },
                    false,
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if theme::console_button(
                        ui,
                        tr(lang, "UPGRADE APPS", "ACTUALIZAR"),
                        false,
                        enabled,
                    )
                    .clicked()
                    {
                        queue.push(QueuedCmd::new(
                            tr(
                                lang,
                                "Upgrading managed apps...",
                                "Actualizando apps gestionadas...",
                            ),
                            WorkerCmd::UpgradeApps { dry_run: false },
                        ));
                    }
                    if theme::console_button(
                        ui,
                        tr(lang, "CHECK UPGRADES", "COMPROBAR"),
                        false,
                        enabled,
                    )
                    .clicked()
                    {
                        queue.push(QueuedCmd::new(
                            tr(
                                lang,
                                "Checking managed app upgrades...",
                                "Comprobando actualizaciones...",
                            ),
                            WorkerCmd::UpgradeApps { dry_run: true },
                        ));
                    }
                    if theme::console_button(ui, s.action_refresh, false, enabled).clicked() {
                        queue.push(QueuedCmd::new("Probing apps...", WorkerCmd::ProbeAll));
                    }
                });
            });
        });

    ui.add_space(6.0);

    // Optional compact upgrade report / error banner
    draw_upgrade_result_banner(ui, state);

    // -------------------------------------------------------------------------
    // Split-Pane Console Layout: Categories | Ranked Table | NFO Inspector
    // -------------------------------------------------------------------------
    let avail = ui.available_size();
    let gap = 6.0_f32;
    let pane_h = avail.y.max(180.0);
    let compact = avail.x < 880.0;

    let cat_w = if compact { 148.0 } else { 184.0 };
    let inspector_w = if compact { 216.0 } else { 276.0 };
    let table_w = (avail.x - cat_w - inspector_w - gap * 2.0).max(240.0);

    // Build visible categories and apps
    let categories_present = state.catalog.categories_present();
    let active_categories: Vec<AppCategory> = match state.selected_app_category {
        Some(cat) => vec![cat],
        None => categories_present.clone(),
    };

    let mut grouped_apps: Vec<(AppCategory, Vec<AppEntry>)> = Vec::new();
    let mut first_visible_app_id: Option<String> = None;
    for cat in active_categories {
        let apps: Vec<AppEntry> = state
            .catalog
            .apps_in_category(cat)
            .into_iter()
            .filter(|app| state.app_matches_filter(&app.id))
            .cloned()
            .collect();
        if !apps.is_empty() {
            if first_visible_app_id.is_none() {
                first_visible_app_id = Some(apps[0].id.clone());
            }
            grouped_apps.push((cat, apps));
        }
    }

    if state.focused_app_id.is_none()
        && let Some(first_id) = &first_visible_app_id
    {
        state.focused_app_id = Some(first_id.clone());
    }

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;

        // PANE 1: Vertical Category Index (ZERO horizontal clipping!)
        ui.allocate_ui_with_layout(
            Vec2::new(cat_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let total_apps = state.catalog.apps.len();
                theme::console_pane(ui, "CATEGORIES", Some(&total_apps.to_string()), |ui| {
                    let scroll_h = (ui.available_height() - 2.0).max(110.0);
                    ScrollArea::vertical()
                        .id_salt("apps_cat_index_scroll")
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            let all_active = state.selected_app_category.is_none();
                            let all_resp = theme::console_row_frame(
                                ui,
                                all_active,
                                false,
                                |ui, primary_fg, dim_fg| {
                                    let lbl_w = (ui.available_width() - 32.0).max(60.0);
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(lbl_w, 18.0),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.set_min_width(lbl_w);
                                            ui.set_max_width(lbl_w);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new("ALL")
                                                        .font(FontId::new(
                                                            10.5,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(primary_fg)
                                                        .strong(),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(26.0, 18.0),
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
                                            ui.set_min_width(26.0);
                                            ui.set_max_width(26.0);
                                            ui.label(
                                                RichText::new(format!("({total_apps})"))
                                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                                    .color(dim_fg),
                                            );
                                        },
                                    );
                                },
                            );
                            if all_resp.clicked() {
                                state.selected_app_category = None;
                            }

                            for cat in &categories_present {
                                let count = state.catalog.apps_in_category(*cat).len();
                                let active = state.selected_app_category == Some(*cat);
                                let resp = theme::console_row_frame(
                                    ui,
                                    active,
                                    false,
                                    |ui, primary_fg, dim_fg| {
                                        let lbl_w = (ui.available_width() - 30.0).max(60.0);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(lbl_w, 18.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_min_width(lbl_w);
                                                ui.set_max_width(lbl_w);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(cat.title())
                                                            .font(FontId::new(
                                                                10.0,
                                                                FontFamily::Monospace,
                                                            ))
                                                            .color(primary_fg),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        );
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(24.0, 18.0),
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.set_min_width(24.0);
                                                ui.set_max_width(24.0);
                                                ui.label(
                                                    RichText::new(format!("({count})"))
                                                        .font(FontId::new(
                                                            9.5,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(dim_fg),
                                                );
                                            },
                                        );
                                    },
                                );
                                if resp.clicked() {
                                    state.selected_app_category = Some(*cat);
                                }
                            }
                        });
                });
            },
        );

        // PANE 2: Dense Ranked App Table
        ui.allocate_ui_with_layout(
            Vec2::new(table_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let visible_count: usize = grouped_apps.iter().map(|(_, a)| a.len()).sum();
                let header_tag = format!(
                    "{visible_count} SHOWN | {}/{} SEL",
                    state.selected_apps.len(),
                    state.catalog.apps.len()
                );
                theme::console_pane(ui, "APP CATALOG", Some(&header_tag), |ui| {
                    let show_stack = table_w >= 410.0;
                    let stack_w = if show_stack { 68.0 } else { 0.0 };
                    let src_w = 50.0_f32;
                    let state_w = 58.0_f32;

                    if show_stack {
                        theme::console_table_header(
                            ui,
                            &[
                                ("SEL", 26.0),
                                ("#", 22.0),
                                ("APP", 0.0),
                                ("STACK", stack_w),
                                ("SRC", src_w),
                                ("STATE", state_w),
                            ],
                        );
                    } else {
                        theme::console_table_header(
                            ui,
                            &[
                                ("SEL", 26.0),
                                ("#", 22.0),
                                ("APP", 0.0),
                                ("SRC", src_w),
                                ("STATE", state_w),
                            ],
                        );
                    }

                    let scroll_h = (ui.available_height() - 2.0).max(110.0);
                    ScrollArea::vertical()
                        .id_salt("apps_console_table_scroll")
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            if grouped_apps.is_empty() {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(tr(
                                        lang,
                                        "No applications match the active filters.",
                                        "Ninguna aplicacion coincide con los filtros activos.",
                                    ))
                                    .font(FontId::new(10.8, FontFamily::Monospace))
                                    .color(TEXT_MUTED),
                                );
                                return;
                            }

                            let busy = state.is_busy();
                            for (cat, apps) in &grouped_apps {
                                theme::console_section_rule(
                                    ui,
                                    cat.title(),
                                    Some(cat.replaces_label()),
                                );

                                for app in apps {
                                    let mut checked = state.is_app_selected(&app.id);
                                    let focused =
                                        state.focused_app_id.as_deref() == Some(app.id.as_str());
                                    let highlighted = state.highlighted_app_id.as_deref()
                                        == Some(app.id.as_str());
                                    let (probe_lbl, probe_tone) =
                                        compact_probe_tag(state.app_probes.get(&app.id));

                                    let mut checkbox_toggled = false;
                                    let row_resp = theme::console_row_frame(
                                        ui,
                                        focused,
                                        highlighted,
                                        |ui, primary_fg, dim_fg| {
                                            // SEL
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(26.0, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(26.0);
                                                    ui.set_max_width(26.0);
                                                    if theme::console_checkbox(
                                                        ui,
                                                        &mut checked,
                                                        !busy,
                                                        focused,
                                                    )
                                                    .changed()
                                                    {
                                                        checkbox_toggled = true;
                                                    }
                                                },
                                            );

                                            // RANK
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(22.0, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(22.0);
                                                    ui.set_max_width(22.0);
                                                    let r_txt = format!("#{}", app.rank);
                                                    let rt = RichText::new(r_txt)
                                                        .font(FontId::new(
                                                            10.0,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(if app.rank <= 1 {
                                                            primary_fg
                                                        } else {
                                                            dim_fg
                                                        });
                                                    ui.label(if app.rank <= 1 {
                                                        rt.strong()
                                                    } else {
                                                        rt
                                                    });
                                                },
                                            );

                                            // APP NAME (flex)
                                            let fixed_right =
                                                if show_stack { stack_w + 6.0 } else { 0.0 }
                                                    + src_w
                                                    + state_w
                                                    + 12.0;
                                            let name_w =
                                                (ui.available_width() - fixed_right).max(60.0);
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(name_w, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(name_w);
                                                    ui.set_max_width(name_w);
                                                    let nt = RichText::new(&app.name)
                                                        .font(FontId::new(
                                                            10.8,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(primary_fg);
                                                    ui.add(
                                                        egui::Label::new(if focused || checked {
                                                            nt.strong()
                                                        } else {
                                                            nt
                                                        })
                                                        .truncate(),
                                                    );
                                                },
                                            );

                                            // STACK
                                            if show_stack {
                                                ui.allocate_ui_with_layout(
                                                    Vec2::new(stack_w, 18.0),
                                                    Layout::left_to_right(Align::Center),
                                                    |ui| {
                                                        ui.set_min_width(stack_w);
                                                        ui.set_max_width(stack_w);
                                                        let stack = if app.stack.is_empty() {
                                                            "Win32"
                                                        } else {
                                                            app.stack.as_str()
                                                        };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(stack)
                                                                    .font(FontId::new(
                                                                        9.5,
                                                                        FontFamily::Monospace,
                                                                    ))
                                                                    .color(dim_fg),
                                                            )
                                                            .truncate(),
                                                        );
                                                    },
                                                );
                                            }

                                            // SRC
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(src_w, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(src_w);
                                                    ui.set_max_width(src_w);
                                                    ui.label(
                                                        RichText::new(compact_app_source(app))
                                                            .font(FontId::new(
                                                                9.5,
                                                                FontFamily::Monospace,
                                                            ))
                                                            .color(dim_fg),
                                                    );
                                                },
                                            );

                                            // STATE
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(state_w, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_min_width(state_w);
                                                    ui.set_max_width(state_w);
                                                    theme::console_tag(
                                                        ui, probe_lbl, probe_tone, focused,
                                                    );
                                                },
                                            );
                                        },
                                    );

                                    if checkbox_toggled {
                                        state.focused_app_id = Some(app.id.clone());
                                        state.set_app_selected(&app.id, checked);
                                        selection_changed = true;
                                    } else if row_resp.double_clicked() {
                                        state.focused_app_id = Some(app.id.clone());
                                        if !busy {
                                            state.set_app_selected(&app.id, !checked);
                                            selection_changed = true;
                                        }
                                    } else if row_resp.clicked() {
                                        state.focused_app_id = Some(app.id.clone());
                                    }

                                    if state.scroll_to_app_id.as_deref() == Some(app.id.as_str()) {
                                        row_resp.scroll_to_me(Some(Align::Center));
                                        state.scroll_to_app_id = None;
                                    }
                                }
                            }
                        });
                });
            },
        );

        // PANE 3: NFO Inspector for focused application
        ui.allocate_ui_with_layout(
            Vec2::new(inspector_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let focused_app = state
                    .focused_app_id
                    .as_deref()
                    .and_then(|id| state.catalog.find_app(id).cloned())
                    .or_else(|| {
                        first_visible_app_id
                            .as_deref()
                            .and_then(|id| state.catalog.find_app(id).cloned())
                    });

                let tag = focused_app.as_ref().map(|a| a.id.as_str());
                theme::console_pane(ui, "INSPECTOR", tag, |ui| {
                    let scroll_h = (ui.available_height() - 2.0).max(110.0);
                    ScrollArea::vertical()
                        .id_salt("app_inspector_scroll")
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            let Some(app) = &focused_app else {
                                ui.label(
                                    RichText::new("Select an app row to inspect.")
                                        .font(FontId::new(10.5, FontFamily::Monospace))
                                        .color(TEXT_MUTED),
                                );
                                return;
                            };

                            draw_app_inspector(ui, state, app, &mut selection_changed);
                        });
                });
            },
        );
    });

    if selection_changed {
        queue.push(QueuedCmd::new("Updating plan...", state.refresh_plan_cmd()));
    }
}

fn draw_app_inspector(
    ui: &mut Ui,
    state: &mut GuiState,
    app: &AppEntry,
    selection_changed: &mut bool,
) {
    let busy = state.is_busy();
    let selected = state.is_app_selected(&app.id);
    let (tier_lbl, tier_tone) = format_tier(app.tier);
    let (probe_lbl, _) = format_probe(state.app_probes.get(&app.id));

    ui.add(
        egui::Label::new(
            RichText::new(&app.name)
                .font(FontId::new(12.0, FontFamily::Monospace))
                .color(TEXT_BRIGHT)
                .strong(),
        )
        .wrap(),
    );

    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let btn_lbl = if selected {
            "SELECTED [X]"
        } else {
            "SELECT [ ]"
        };
        if theme::console_button(ui, btn_lbl, selected, !busy).clicked() {
            state.set_app_selected(&app.id, !selected);
            *selection_changed = true;
        }
        theme::console_tag(ui, &format!("#{}", app.rank), Tone::Accent, false);
        theme::console_tag(ui, tier_lbl, tier_tone, false);
    });

    ui.add_space(5.0);
    theme::console_separator(ui);
    ui.add_space(4.0);

    let author = if app.author.is_empty() {
        "n/a"
    } else {
        app.author.as_str()
    };
    let stars = app
        .github_stars
        .map(format_stars)
        .unwrap_or_else(|| "Classic Win32".to_owned());
    let replaces = app
        .replaces
        .as_deref()
        .unwrap_or(app.category.replaces_label());
    let stack = if app.stack.is_empty() {
        "Win32"
    } else {
        app.stack.as_str()
    };

    theme::nfo_kv_line(ui, "AUTHOR", author, 10, false);
    theme::nfo_kv_line(ui, "STARS", &stars, 10, app.github_stars.is_some());
    theme::nfo_kv_line(ui, "STACK", stack, 10, false);
    theme::nfo_kv_line(ui, "LICENSE", &app.license, 10, false);
    theme::nfo_kv_line(ui, "REPLACES", replaces, 10, false);
    theme::nfo_kv_line(ui, "HOST", probe_lbl, 10, false);

    ui.add_space(5.0);
    theme::console_section_rule(ui, "SOURCES", None);
    ui.add_space(3.0);

    if let Some(wg) = &app.winget {
        theme::nfo_kv_line(ui, "WINGET", &wg.id, 10, true);
    }
    if let Some(gh) = &app.github_release {
        theme::nfo_kv_line(ui, "GH REPO", &gh.repo, 10, false);
        theme::nfo_kv_line(ui, "TAG", &gh.tag, 10, false);
        theme::nfo_kv_line(ui, "ASSET", format_install_kind(gh.install_kind), 10, false);
        theme::nfo_kv_line(ui, "EXEC", &gh.executable, 10, false);
        ui.add_space(2.0);
        ui.label(
            RichText::new("SHA-256:")
                .font(FontId::new(9.5, FontFamily::Monospace))
                .color(TEXT_MUTED),
        );
        ui.add(
            egui::Label::new(
                RichText::new(&gh.sha256)
                    .font(FontId::new(9.5, FontFamily::Monospace))
                    .color(TEXT_PRIMARY),
            )
            .wrap(),
        );
    }

    ui.add_space(5.0);
    theme::console_section_rule(ui, "DETAILS", None);
    ui.add_space(3.0);
    if !app.impact_note.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(&app.impact_note)
                    .font(FontId::new(10.5, FontFamily::Monospace))
                    .color(TEXT_PRIMARY),
            )
            .wrap(),
        );
        ui.add_space(3.0);
    }
    ui.add(
        egui::Label::new(
            RichText::new(&app.description)
                .font(FontId::new(10.0, FontFamily::Monospace))
                .color(TEXT_SECONDARY),
        )
        .wrap(),
    );
}

fn draw_upgrade_result_banner(ui: &mut Ui, state: &mut GuiState) {
    if let Some(err) = state.upgrade_error.clone() {
        theme::console_pane_alert(ui, "UPGRADE ERROR", None, Tone::Error, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(err)
                            .font(FontId::new(10.5, FontFamily::Monospace))
                            .color(Tone::Error.fg()),
                    )
                    .wrap(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::micro_button(ui, "DISMISS", false, true).clicked() {
                        state.upgrade_error = None;
                    }
                });
            });
        });
        ui.add_space(6.0);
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
    let title = if report.dry_run {
        "UPGRADE DRY-RUN"
    } else {
        "MANAGED APP UPGRADES"
    };
    let (trust_lbl, _) = format_catalog_trust(&report.catalog_trust);
    let right_tag = format!("{} INSPECTED | {trust_lbl}", report.items.len());

    theme::console_pane_alert(ui, title, Some(&right_tag), tone, |ui| {
        ui.horizontal(|ui| {
            if report.items.is_empty() {
                ui.label(
                    RichText::new("No WinDust-managed applications found to upgrade.")
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(TEXT_SECONDARY),
                );
            } else {
                ui.label(
                    RichText::new(format!("{} managed app(s) evaluated:", report.items.len()))
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(TEXT_PRIMARY),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::micro_button(ui, "DISMISS", false, true).clicked() {
                    state.last_upgrade = None;
                }
            });
        });

        for warning in &report.warnings {
            ui.label(
                RichText::new(format!("WARN: {warning}"))
                    .font(FontId::new(10.0, FontFamily::Monospace))
                    .color(Tone::Warn.fg()),
            );
        }

        for item in report.items.iter().take(6) {
            let (status_lbl, status_tone) = format_upgrade_status(&item.status);
            ui.horizontal_wrapped(|ui| {
                theme::console_tag(ui, status_lbl, status_tone, false);
                ui.label(
                    RichText::new(&item.app_name)
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(TEXT_PRIMARY)
                        .strong(),
                );
                ui.label(
                    RichText::new(format!("[{}]", item.provider))
                        .font(FontId::new(9.5, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                );
                if let (Some(curr), Some(target)) = (&item.current_version, &item.target_version) {
                    ui.label(
                        RichText::new(format!("{curr} -> {target}"))
                            .font(FontId::new(9.5, FontFamily::Monospace))
                            .color(TEXT_SECONDARY),
                    );
                }
                if let UpgradeStatus::Failed(reason) = &item.status {
                    ui.label(
                        RichText::new(format!("-- {reason}"))
                            .font(FontId::new(9.8, FontFamily::Monospace))
                            .color(Tone::Error.fg()),
                    );
                }
            });
        }
        if report.items.len() > 6 {
            ui.label(
                RichText::new(format!("... +{} more app(s)", report.items.len() - 6))
                    .font(FontId::new(9.5, FontFamily::Monospace))
                    .color(TEXT_MUTED),
            );
        }
    });
    ui.add_space(6.0);
}
