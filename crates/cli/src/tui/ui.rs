use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Gauge, List, ListItem, ListState, Paragraph, Tabs, Wrap,
};
use windust_catalog::CatalogTrustState;
use windust_core::i18n;
use windust_core::{CheckSeverity, LiveItemState, SessionKind, SessionStatus};
use windust_winops::{InstallProbe, OptimizationSafety, OptimizationTier};

use crate::commands::{
    describe_drift_item, describe_plan_step, format_probe, format_session_kind,
    format_session_status,
};
use crate::tui::app::{CatalogRow, Tab, TuiApp, describe_journal_entry};

// Strict pure-monochrome ACiD NFO / console palette (Black / DarkGray / Gray / White only).
const STYLE_CANVAS: Style = Style::new().fg(Color::Gray).bg(Color::Black);
const STYLE_BORDER: Style = Style::new().fg(Color::DarkGray).bg(Color::Black);
const STYLE_BORDER_ALERT: Style = Style::new()
    .fg(Color::White)
    .bg(Color::Black)
    .add_modifier(Modifier::BOLD);
const STYLE_TITLE: Style = Style::new()
    .fg(Color::White)
    .bg(Color::Black)
    .add_modifier(Modifier::BOLD);
const STYLE_BRIGHT: Style = Style::new()
    .fg(Color::White)
    .bg(Color::Black)
    .add_modifier(Modifier::BOLD);
const STYLE_TEXT: Style = Style::new().fg(Color::Gray).bg(Color::Black);
const STYLE_DIM: Style = Style::new().fg(Color::DarkGray).bg(Color::Black);
const STYLE_INVERTED: Style = Style::new()
    .fg(Color::Black)
    .bg(Color::White)
    .add_modifier(Modifier::BOLD);

const HOTKEY_FOOTER: &str = " [1-4/Tab] [↑↓] [Space] [d] Dry-Run [a] Apply [r] Refresh [q] Quit";

/// Renders the full 4-tab WinDust TUI frame in pure-monochrome ACiD NFO console style.
pub fn draw(frame: &mut Frame<'_>, app: &TuiApp<'_>) {
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        return;
    }

    // Paint clean pure-black monochrome canvas across the entire viewport.
    frame.render_widget(Block::default().style(STYLE_CANVAS), area);

    let header_h = if area.height >= 8 { 3 } else { 1 };
    let footer_h = if area.height >= 10 {
        3
    } else if area.height >= 5 {
        2
    } else {
        1
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_h),
            Constraint::Min(0),
            Constraint::Length(footer_h),
        ])
        .split(area);

    draw_tabs(frame, app, chunks[0]);

    if chunks[1].height > 0 {
        match app.active_tab {
            Tab::Catalog => draw_catalog_tab(frame, app, chunks[1]),
            Tab::PlanApply => draw_plan_apply_tab(frame, app, chunks[1]),
            Tab::Doctor => draw_doctor_tab(frame, app, chunks[1]),
            Tab::Rollback => draw_rollback_tab(frame, app, chunks[1]),
        }
    }

    draw_footer(frame, app, chunks[2]);
}

fn pane_block(title: String, alert: bool) -> Block<'static> {
    let mut block = Block::default()
        .borders(Borders::ALL)
        .style(STYLE_CANVAS)
        .border_style(if alert {
            STYLE_BORDER_ALERT
        } else {
            STYLE_BORDER
        })
        .title(Span::styled(title, STYLE_TITLE));
    if alert {
        block = block.border_type(BorderType::Double);
    }
    block
}

fn draw_tabs(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let titles: Vec<Line<'_>> = Tab::ALL
        .iter()
        .map(|tab| Line::from(Span::raw(format!(" {} ", tab.title(app.lang)))))
        .collect();

    let priv_tag = if app.is_elevated { "ADMIN" } else { "USER" };
    let cat_tag = match app.catalog_trust {
        CatalogTrustState::Embedded => "EMBEDDED",
        CatalogTrustState::SignedCache { .. } => "SIGNED",
    };
    let lang_tag = app.lang.as_str().to_ascii_uppercase();
    let header_title = if area.width >= 76 {
        format!(
            " WINDUST // v{} | PRIV:{priv_tag} | CAT:{cat_tag} | [{lang_tag}] ",
            env!("CARGO_PKG_VERSION")
        )
    } else {
        format!(" WINDUST v{} [{priv_tag}] ", env!("CARGO_PKG_VERSION"))
    };

    let mut tabs = Tabs::new(titles)
        .select(app.active_tab as usize)
        .divider(Span::styled("│", STYLE_DIM))
        .style(STYLE_TEXT)
        .highlight_style(STYLE_INVERTED);

    if area.height >= 3 {
        tabs = tabs.block(pane_block(header_title, false));
    }

    frame.render_widget(tabs, area);
}

fn draw_catalog_tab(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let top_h = if area.height >= 12 {
        4
    } else if area.height >= 8 {
        3
    } else {
        0
    };
    let detail_h = if area.height >= 14 {
        4
    } else if area.height >= 10 {
        3
    } else {
        0
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(top_h),
            Constraint::Min(1),
            Constraint::Length(detail_h),
        ])
        .split(area);

    if top_h > 0 {
        draw_catalog_control_bar(frame, app, chunks[0]);
    }

    draw_catalog_list(frame, app, chunks[1]);

    if detail_h > 0 {
        draw_catalog_inspector(frame, app, chunks[2]);
    }
}

fn draw_catalog_control_bar(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let mut profile_spans: Vec<Span<'_>> = vec![Span::styled("PROFILE: ", STYLE_DIM)];
    for (idx, id) in app.profile_ids.iter().enumerate() {
        let selected = idx == app.selected_profile_idx;
        let style = if selected { STYLE_INVERTED } else { STYLE_TEXT };
        profile_spans.push(Span::styled(format!(" {id} "), style));
        profile_spans.push(Span::styled(" ", STYLE_CANVAS));
    }
    profile_spans.push(Span::styled(
        format!(
            "│ VIEW:[{}] │ SEL:{}O/{}A/{}P",
            app.catalog_filter.label(app.lang),
            app.selected_optimizations.len(),
            app.selected_apps.len(),
            app.selected_presets.len()
        ),
        STYLE_BRIGHT,
    ));

    let power_label = app
        .power_scheme
        .map_or("UNCHANGED", windust_winops::PowerSchemePreset::as_str);
    let dns_label = app
        .dns_preset
        .map_or("UNCHANGED", windust_winops::DnsPreset::as_str);

    let live_line = Line::from(vec![
        Span::styled(format!("LIVE({}): ", app.live_summary.total), STYLE_BRIGHT),
        Span::styled(
            format!("DEF:{} ", app.live_summary.windows_default),
            STYLE_DIM,
        ),
        Span::styled(
            format!("WD:{} ", app.live_summary.windust_applied),
            STYLE_BRIGHT,
        ),
        Span::styled(format!("CUS:{} ", app.live_summary.user_custom), STYLE_TEXT),
        Span::styled(
            format!("DRF:{}", app.live_summary.drifted),
            if app.live_summary.drifted > 0 {
                STYLE_INVERTED
            } else {
                STYLE_DIM
            },
        ),
        Span::styled(" │ ", STYLE_DIM),
        Span::styled(format!("[w] PWR:{power_label}"), STYLE_TEXT),
        Span::styled(" │ ", STYLE_DIM),
        Span::styled(format!("[n] DNS:{dns_label}"), STYLE_TEXT),
    ]);

    let title = if area.width >= 76 {
        " PROFILES & LIVE STATE ([p/←→] profile | [v] view | [w] power | [n] dns | [e] export) "
    } else {
        " PROFILES & LIVE STATE "
    };

    let lines = if area.height >= 4 {
        vec![Line::from(profile_spans), live_line]
    } else {
        vec![Line::from(profile_spans)]
    };

    let bar = Paragraph::new(lines).block(pane_block(title.to_owned(), false));
    frame.render_widget(bar, area);
}

fn draw_catalog_list(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let visible = app.visible_catalog_indices();
    let items: Vec<ListItem<'_>> = if visible.is_empty() {
        vec![ListItem::new(Line::from(Span::styled(
            "  (no items match active filter — press [v] to cycle view)",
            STYLE_DIM,
        )))]
    } else {
        visible
            .iter()
            .enumerate()
            .filter_map(|(vis_idx, &row_idx)| {
                let row = app.catalog_rows.get(row_idx)?;
                let is_cursor = vis_idx == app.catalog_cursor;
                Some(build_catalog_list_item(app, row, is_cursor))
            })
            .collect()
    };

    let title = format!(
        " CATALOG ({}/{} shown | [Space] toggle | [v] filter) ",
        visible.len(),
        app.catalog_rows.len()
    );
    let list = List::new(items).block(pane_block(title, false));
    let mut list_state = ListState::default();
    if !visible.is_empty() {
        list_state.select(Some(app.catalog_cursor));
    }
    frame.render_stateful_widget(list, area, &mut list_state);
}

fn build_catalog_list_item<'a>(
    app: &TuiApp<'_>,
    row: &CatalogRow,
    is_cursor: bool,
) -> ListItem<'a> {
    let prefix = if is_cursor { "> " } else { "  " };
    let line = match row {
        CatalogRow::Optimization {
            id,
            category_title,
            title,
            safety,
            tier,
            requires_admin,
            live_state,
            ..
        } => {
            let checked = app.selected_optimizations.contains(*id);
            let check_str = if checked { "[X]" } else { "[ ]" };
            let live_tag = match live_state {
                LiveItemState::WindowsDefault => "[DEF]",
                LiveItemState::WinDustApplied => "[WD ]",
                LiveItemState::UserCustom => "[CUS]",
                LiveItemState::Drifted => "[DRF]",
            };
            let safety_tag = match safety {
                OptimizationSafety::Safe => "[SAFE]",
                OptimizationSafety::OptIn => "[OPT ]",
            };
            let tier_tag = if *tier == OptimizationTier::Tier1 {
                " [T1]"
            } else {
                ""
            };
            let admin_tag = if *requires_admin { " [ADM]" } else { "" };

            if is_cursor {
                Line::from(Span::styled(
                    format!(
                        "{prefix}{check_str} {live_tag} {safety_tag}{tier_tag} [{category_title}] {title} ({id}){admin_tag}"
                    ),
                    STYLE_INVERTED,
                ))
            } else {
                let check_style = if checked { STYLE_BRIGHT } else { STYLE_DIM };
                let live_style = match live_state {
                    LiveItemState::WindowsDefault => STYLE_DIM,
                    LiveItemState::WinDustApplied => STYLE_BRIGHT,
                    LiveItemState::UserCustom => STYLE_TEXT,
                    LiveItemState::Drifted => STYLE_INVERTED,
                };
                Line::from(vec![
                    Span::styled(prefix, STYLE_DIM),
                    Span::styled(check_str, check_style),
                    Span::styled(" ", STYLE_CANVAS),
                    Span::styled(live_tag, live_style),
                    Span::styled(" ", STYLE_CANVAS),
                    Span::styled(safety_tag, STYLE_DIM),
                    Span::styled(tier_tag, STYLE_BRIGHT),
                    Span::styled(format!(" [{category_title}] "), STYLE_DIM),
                    Span::styled(format!("{title} "), STYLE_TEXT),
                    Span::styled(format!("({id})"), STYLE_DIM),
                    Span::styled(admin_tag, STYLE_BRIGHT),
                ])
            }
        }
        CatalogRow::App {
            id,
            name,
            category_title,
            tier_badge,
            probe,
            ..
        } => {
            let checked = app.selected_apps.contains(id);
            let check_str = if checked { "[X]" } else { "[ ]" };
            let probe_tag = match probe {
                InstallProbe::ManagedByWinDust { .. } => "[MANAGED]",
                InstallProbe::Preexisting { .. } => "[PREEX]  ",
                InstallProbe::NotInstalled => "[--]     ",
            };
            if is_cursor {
                Line::from(Span::styled(
                    format!(
                        "{prefix}{check_str} [APP] {probe_tag} {tier_badge} [{category_title}] {name} ({id})"
                    ),
                    STYLE_INVERTED,
                ))
            } else {
                let check_style = if checked { STYLE_BRIGHT } else { STYLE_DIM };
                let probe_style = match probe {
                    InstallProbe::ManagedByWinDust { .. } => STYLE_BRIGHT,
                    InstallProbe::Preexisting { .. } => STYLE_TEXT,
                    InstallProbe::NotInstalled => STYLE_DIM,
                };
                Line::from(vec![
                    Span::styled(prefix, STYLE_DIM),
                    Span::styled(check_str, check_style),
                    Span::styled(" [APP] ", STYLE_BRIGHT),
                    Span::styled(probe_tag, probe_style),
                    Span::styled(format!(" {tier_badge} "), STYLE_DIM),
                    Span::styled(format!("[{category_title}] "), STYLE_DIM),
                    Span::styled(format!("{name} "), STYLE_TEXT),
                    Span::styled(format!("({id})"), STYLE_DIM),
                ])
            }
        }
        CatalogRow::Preset { id, title, .. } => {
            let checked = app.selected_presets.contains(id);
            let check_str = if checked { "[X]" } else { "[ ]" };
            if is_cursor {
                Line::from(Span::styled(
                    format!("{prefix}{check_str} [PRESET] {title} ({})", id.as_str()),
                    STYLE_INVERTED,
                ))
            } else {
                let check_style = if checked { STYLE_BRIGHT } else { STYLE_DIM };
                Line::from(vec![
                    Span::styled(prefix, STYLE_DIM),
                    Span::styled(check_str, check_style),
                    Span::styled(" [PRESET] ", STYLE_BRIGHT),
                    Span::styled(format!("{title} "), STYLE_TEXT),
                    Span::styled(format!("({})", id.as_str()), STYLE_DIM),
                ])
            }
        }
    };

    let row_style = if is_cursor {
        STYLE_INVERTED
    } else {
        STYLE_CANVAS
    };
    ListItem::new(line).style(row_style)
}

fn draw_catalog_inspector(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let lines = match app.focused_catalog_row() {
        Some(CatalogRow::Optimization {
            id,
            category_title,
            title,
            description,
            tier,
            requires_admin,
            live_state,
            live_detail,
            ..
        }) => {
            let state_label = i18n::live_state_label(*live_state, app.lang);
            let tier_label = if *tier == OptimizationTier::Tier1 {
                "TIER1"
            } else {
                "TIER0"
            };
            let admin_label = if *requires_admin { "ADMIN" } else { "USER" };
            let detail_line = if live_detail.is_empty() {
                (*description).to_owned()
            } else {
                format!("{description} | Live: {live_detail}")
            };
            vec![
                Line::from(vec![
                    Span::styled(format!("[{category_title}] "), STYLE_DIM),
                    Span::styled(format!("{title} "), STYLE_BRIGHT),
                    Span::styled(
                        format!("({id} | {tier_label} | {admin_label} | {state_label})"),
                        STYLE_TEXT,
                    ),
                ]),
                Line::from(Span::styled(detail_line, STYLE_TEXT)),
            ]
        }
        Some(CatalogRow::App {
            id,
            name,
            category_title,
            tier_badge,
            description,
            probe,
        }) => vec![
            Line::from(vec![
                Span::styled(format!("[{category_title}] "), STYLE_DIM),
                Span::styled(format!("{name} "), STYLE_BRIGHT),
                Span::styled(
                    format!("({id} | {tier_badge} | {})", format_probe(probe)),
                    STYLE_TEXT,
                ),
            ]),
            Line::from(Span::styled(description.clone(), STYLE_TEXT)),
        ],
        Some(CatalogRow::Preset {
            id,
            title,
            description,
        }) => vec![
            Line::from(vec![
                Span::styled("[COHESION PRESET] ", STYLE_DIM),
                Span::styled(format!("{title} "), STYLE_BRIGHT),
                Span::styled(
                    format!("({} | backup before write)", id.as_str()),
                    STYLE_TEXT,
                ),
            ]),
            Line::from(Span::styled(*description, STYLE_TEXT)),
        ],
        None => vec![Line::from(Span::styled("No item selected.", STYLE_DIM))],
    };

    let detail = Paragraph::new(lines)
        .wrap(Wrap { trim: true })
        .block(pane_block(" INSPECTOR ".to_owned(), false));
    frame.render_widget(detail, area);
}

fn draw_plan_apply_tab(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let gauge_h = if area.height >= 10 { 3 } else { 0 };
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(gauge_h)])
        .split(area);

    let main_area = outer[0];
    if main_area.width >= 100 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(main_area);
        draw_preflight_pane(frame, app, cols[0]);
        draw_plan_steps_pane(frame, app, cols[1]);
    } else {
        let preflight_h = if main_area.height >= 14 {
            6
        } else if main_area.height >= 8 {
            4
        } else {
            0
        };
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(preflight_h), Constraint::Min(1)])
            .split(main_area);
        if preflight_h > 0 {
            draw_preflight_pane(frame, app, rows[0]);
        }
        draw_plan_steps_pane(frame, app, rows[1]);
    }

    if gauge_h > 0 {
        let gauge_label = if app.pending_default_apps_offer {
            "COMPLETE — press [o] to open ms-settings:defaultapps".to_owned()
        } else {
            format!(
                "EXECUTION: {}% | [s] RestorePt:{} | [t] Tier1:{}",
                app.last_apply_progress_pct,
                if app.skip_restore_point { "SKIP" } else { "ON" },
                if app.allow_tier1 { "ON" } else { "OFF" }
            )
        };
        let gauge = Gauge::default()
            .block(pane_block(" EXECUTION ".to_owned(), false))
            .style(STYLE_CANVAS)
            .gauge_style(
                Style::new()
                    .fg(Color::White)
                    .bg(Color::DarkGray)
                    .add_modifier(Modifier::BOLD),
            )
            .percent(app.last_apply_progress_pct)
            .label(gauge_label);
        frame.render_widget(gauge, outer[1]);
    }
}

fn draw_preflight_pane(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let has_blocking = app.current_preflight.has_blocking();
    let preflight_items: Vec<ListItem<'_>> = app
        .current_preflight
        .checks
        .iter()
        .map(|c| {
            let (badge, style) = match c.severity {
                CheckSeverity::Ok => ("[OK]   ", STYLE_DIM),
                CheckSeverity::Warn => ("[WARN] ", STYLE_BRIGHT),
                CheckSeverity::Blocking => ("[BLOCK]", STYLE_INVERTED),
            };
            ListItem::new(Line::from(vec![
                Span::styled(badge, style),
                Span::styled(format!(" {}: ", c.title), STYLE_BRIGHT),
                Span::styled(c.message.clone(), STYLE_TEXT),
            ]))
            .style(STYLE_CANVAS)
        })
        .collect();

    let title = if has_blocking {
        " PRE-FLIGHT CHECKS [BLOCKED] ".to_owned()
    } else {
        " PRE-FLIGHT CHECKS ".to_owned()
    };
    let list = List::new(preflight_items).block(pane_block(title, has_blocking));
    frame.render_widget(list, area);
}

fn draw_plan_steps_pane(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let step_count = app.current_plan.as_ref().map_or(0, |p| p.steps.len());
    let plan_title = if area.width >= 68 {
        format!(
            " EXECUTION MANIFEST ({step_count} steps | [s] RP:{} | [t] T1:{}) ",
            if app.skip_restore_point { "OFF" } else { "ON" },
            if app.allow_tier1 { "ON" } else { "OFF" }
        )
    } else {
        format!(" PLAN ({step_count} steps) ")
    };

    if let Some(err) = &app.plan_error {
        let p = Paragraph::new(Line::from(Span::styled(
            format!("[ERROR] {err}"),
            STYLE_INVERTED,
        )))
        .wrap(Wrap { trim: true })
        .block(pane_block(plan_title, true));
        frame.render_widget(p, area);
        return;
    }

    let Some(plan) = &app.current_plan else {
        let p = Paragraph::new(Line::from(Span::styled(
            "No execution plan built.",
            STYLE_DIM,
        )))
        .block(pane_block(plan_title, false));
        frame.render_widget(p, area);
        return;
    };

    let items: Vec<ListItem<'_>> = if plan.steps.is_empty() {
        vec![ListItem::new(Line::from(Span::styled(
            "  No steps selected. Toggle optimizations, apps, or presets in [1] CATALOG.",
            STYLE_DIM,
        )))]
    } else {
        plan.steps
            .iter()
            .enumerate()
            .map(|(idx, step)| {
                let is_cursor = idx == app.plan_cursor;
                let prefix = if is_cursor { "> " } else { "  " };
                let tier1 = if step.is_tier1() { " [T1]" } else { "" };
                let admin = if step.requires_admin() { " [ADM]" } else { "" };
                let desc = describe_plan_step(step);
                if is_cursor {
                    ListItem::new(Line::from(Span::styled(
                        format!("{prefix}{:02}. {desc}{tier1}{admin}", idx + 1),
                        STYLE_INVERTED,
                    )))
                    .style(STYLE_INVERTED)
                } else {
                    ListItem::new(Line::from(vec![
                        Span::styled(format!("{prefix}{:02}. ", idx + 1), STYLE_DIM),
                        Span::styled(desc, STYLE_TEXT),
                        Span::styled(tier1, STYLE_BRIGHT),
                        Span::styled(admin, STYLE_BRIGHT),
                    ]))
                    .style(STYLE_CANVAS)
                }
            })
            .collect()
    };

    let list = List::new(items).block(pane_block(plan_title, false));
    let mut list_state = ListState::default();
    if !plan.steps.is_empty() {
        list_state.select(Some(app.plan_cursor));
    }
    frame.render_stateful_widget(list, area, &mut list_state);
}

fn draw_doctor_tab(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let summary_h = if area.height >= 10 { 3 } else { 0 };
    let detail_h = if area.height >= 12 { 3 } else { 0 };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(summary_h),
            Constraint::Min(1),
            Constraint::Length(detail_h),
        ])
        .split(area);

    let drift_count = app.doctor_report.as_ref().map_or(0, |r| r.drift_count());
    let has_drift = drift_count > 0;

    if summary_h > 0 {
        let checked = app.doctor_report.as_ref().map_or(0, |r| r.checked_sessions);
        let admin_needed = app
            .doctor_report
            .as_ref()
            .is_some_and(|r| r.requires_admin_to_fix);
        let guard_text = match &app.drift_guard_status {
            Some(g) if g.enabled && g.auto_fix => "AUTO-FIX",
            Some(g) if g.enabled => "NOTIFY-ONLY",
            Some(_) => "DISABLED",
            None => "UNKNOWN",
        };
        let status_span = if has_drift {
            Span::styled(format!(" DRIFT:{drift_count} "), STYLE_INVERTED)
        } else {
            Span::styled(" CLEAN ", STYLE_BRIGHT)
        };
        let line = Line::from(vec![
            status_span,
            Span::styled(format!(" │ SESSIONS:{checked}"), STYLE_TEXT),
            Span::styled(
                format!(" │ ADMIN:{}", if admin_needed { "YES" } else { "NO" }),
                STYLE_TEXT,
            ),
            Span::styled(format!(" │ DRIFT GUARD:{guard_text}"), STYLE_TEXT),
        ]);
        let summary = Paragraph::new(line).block(pane_block(
            " DOCTOR TOPOLOGY & DRIFT GUARD ".to_owned(),
            has_drift,
        ));
        frame.render_widget(summary, chunks[0]);
    }

    let items: Vec<ListItem<'_>> = match &app.doctor_report {
        None => vec![ListItem::new(Line::from(Span::styled(
            "  No doctor report available.",
            STYLE_DIM,
        )))],
        Some(report) if report.is_clean() => vec![ListItem::new(Line::from(vec![
            Span::styled("  [OK] ", STYLE_BRIGHT),
            Span::styled(
                format!(
                    "CLEAN — checked {} active session(s), 0 drift items detected.",
                    report.checked_sessions
                ),
                STYLE_TEXT,
            ),
        ]))],
        Some(report) => report
            .items
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let is_cursor = idx == app.doctor_cursor;
                let prefix = if is_cursor { "> " } else { "  " };
                let text = format!("{prefix}[DRIFT] {}", describe_drift_item(item));
                if is_cursor {
                    ListItem::new(Line::from(Span::styled(text, STYLE_INVERTED)))
                        .style(STYLE_INVERTED)
                } else {
                    ListItem::new(Line::from(Span::styled(text, STYLE_BRIGHT))).style(STYLE_CANVAS)
                }
            })
            .collect(),
    };

    let list_title = if area.width >= 66 {
        " DRIFT ITEMS ([f/a] repair | [d] dry-run | [r] re-scan) "
    } else {
        " DRIFT ITEMS ([f] fix | [d] dry) "
    };
    let list = List::new(items).block(pane_block(list_title.to_owned(), has_drift));
    let mut list_state = ListState::default();
    if has_drift {
        list_state.select(Some(app.doctor_cursor));
    }
    frame.render_stateful_widget(list, chunks[1], &mut list_state);

    if detail_h > 0 {
        let inspector_text = app
            .doctor_report
            .as_ref()
            .and_then(|r| r.items.get(app.doctor_cursor))
            .map_or_else(
                || "System matches active WAL journal. Press [r] to re-scan.".to_owned(),
                describe_drift_item,
            );
        let detail = Paragraph::new(Line::from(Span::styled(inspector_text, STYLE_TEXT)))
            .wrap(Wrap { trim: true })
            .block(pane_block(" DRIFT INSPECTOR ".to_owned(), false));
        frame.render_widget(detail, chunks[2]);
    }
}

fn draw_rollback_tab(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    if area.width >= 96 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
            .split(area);
        draw_rollback_sessions_pane(frame, app, cols[0]);
        draw_rollback_inspector_pane(frame, app, cols[1]);
    } else if area.height >= 12 {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(area);
        draw_rollback_sessions_pane(frame, app, rows[0]);
        draw_rollback_inspector_pane(frame, app, rows[1]);
    } else {
        draw_rollback_sessions_pane(frame, app, area);
    }
}

fn draw_rollback_sessions_pane(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let items: Vec<ListItem<'_>> = if app.history_rows.is_empty() {
        vec![ListItem::new(Line::from(Span::styled(
            "  No journal sessions recorded yet. Apply a profile in [2] PLAN & APPLY.",
            STYLE_DIM,
        )))]
    } else {
        app.history_rows
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let is_cursor = idx == app.history_cursor;
                let prefix = if is_cursor { "> " } else { "  " };
                let kind_str = format_session_kind(s.session_kind);
                let status_str = format_session_status(s.status);
                let ts = s.created_at.format("%Y-%m-%d %H:%M");
                if is_cursor {
                    ListItem::new(Line::from(Span::styled(
                        format!(
                            "{prefix}[{kind_str}] {ts} | {} | {status_str} ({} ops)",
                            s.profile_name, s.entry_count
                        ),
                        STYLE_INVERTED,
                    )))
                    .style(STYLE_INVERTED)
                } else {
                    let kind_style = match s.session_kind {
                        SessionKind::Apply => STYLE_BRIGHT,
                        SessionKind::Repair => STYLE_TEXT,
                    };
                    let status_style = match s.status {
                        SessionStatus::Applied => STYLE_BRIGHT,
                        SessionStatus::RolledBack => STYLE_DIM,
                        SessionStatus::PartialFailed => STYLE_INVERTED,
                        SessionStatus::InProgress => STYLE_TEXT,
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(prefix, STYLE_DIM),
                        Span::styled(format!("[{kind_str}] "), kind_style),
                        Span::styled(format!("{ts} "), STYLE_DIM),
                        Span::styled(format!("{} ", s.profile_name), STYLE_TEXT),
                        Span::styled(format!("[{status_str}]"), status_style),
                        Span::styled(format!(" ({} ops)", s.entry_count), STYLE_DIM),
                    ]))
                    .style(STYLE_CANVAS)
                }
            })
            .collect()
    };

    let title = if area.width >= 56 {
        format!(
            " WAL SESSIONS ({} | [x] revert | [l] last | [d] dry) ",
            app.history_rows.len()
        )
    } else {
        format!(" WAL SESSIONS ({}) ", app.history_rows.len())
    };
    let list = List::new(items).block(pane_block(title, false));
    let mut list_state = ListState::default();
    if !app.history_rows.is_empty() {
        list_state.select(Some(app.history_cursor));
    }
    frame.render_stateful_widget(list, area, &mut list_state);
}

fn draw_rollback_inspector_pane(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let Some(session) = &app.selected_session_detail else {
        let p = Paragraph::new(Line::from(Span::styled(
            "  Select a WAL session to inspect recorded journal entries.",
            STYLE_DIM,
        )))
        .block(pane_block(" SESSION INSPECTOR ".to_owned(), false));
        frame.render_widget(p, area);
        return;
    };

    let mut items = Vec::with_capacity(session.entries.len() + 3);
    items.push(
        ListItem::new(Line::from(vec![
            Span::styled("ID: ", STYLE_DIM),
            Span::styled(session.id.clone(), STYLE_BRIGHT),
            Span::styled(
                format!(
                    " | ADMIN:{}",
                    if session.rollback_requires_admin() {
                        "YES"
                    } else {
                        "NO"
                    }
                ),
                STYLE_TEXT,
            ),
        ]))
        .style(STYLE_CANVAS),
    );
    if let Some(parent) = &session.parent_apply_session_id {
        items.push(
            ListItem::new(Line::from(vec![
                Span::styled("PARENT: ", STYLE_DIM),
                Span::styled(parent.clone(), STYLE_TEXT),
            ]))
            .style(STYLE_CANVAS),
        );
    }
    for (idx, entry) in session.entries.iter().enumerate() {
        items.push(
            ListItem::new(Line::from(vec![
                Span::styled(format!("{:02}. ", idx + 1), STYLE_DIM),
                Span::styled(describe_journal_entry(entry), STYLE_TEXT),
            ]))
            .style(STYLE_CANVAS),
        );
    }
    if session.entries.is_empty() {
        items.push(
            ListItem::new(Line::from(Span::styled(
                "  (no journal entries)",
                STYLE_DIM,
            )))
            .style(STYLE_CANVAS),
        );
    }

    let title = format!(" SESSION INSPECTOR ({} entries) ", session.entries.len());
    let list = List::new(items).block(pane_block(title, false));
    frame.render_widget(list, area);
}

fn draw_footer(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    if area.height == 0 {
        return;
    }

    if area.height == 1 {
        let bar = Paragraph::new(Line::from(Span::styled(HOTKEY_FOOTER, STYLE_INVERTED)))
            .style(STYLE_INVERTED);
        frame.render_widget(bar, area);
        return;
    }

    let status_h = area.height.saturating_sub(1);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(status_h), Constraint::Length(1)])
        .split(area);

    let status_line = Line::from(vec![
        Span::styled("> ", STYLE_BRIGHT),
        Span::styled(app.status_message.as_str(), STYLE_TEXT),
    ]);

    let status_widget = if status_h >= 2 {
        Paragraph::new(status_line).block(
            Block::default()
                .borders(Borders::TOP)
                .border_style(STYLE_BORDER)
                .style(STYLE_CANVAS),
        )
    } else {
        Paragraph::new(status_line).style(STYLE_CANVAS)
    };
    frame.render_widget(status_widget, rows[0]);

    let hotkey_bar = Paragraph::new(Line::from(Span::styled(HOTKEY_FOOTER, STYLE_INVERTED)))
        .style(STYLE_INVERTED);
    frame.render_widget(hotkey_bar, rows[1]);
}
