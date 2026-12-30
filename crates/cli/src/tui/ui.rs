use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, List, ListItem, ListState, Paragraph, Tabs, Wrap};
use windust_core::{CheckSeverity, SessionKind, SessionStatus};
use windust_winops::{InstallProbe, OptimizationSafety, OptimizationTier};

use crate::commands::{
    describe_drift_item, describe_plan_step, format_probe, format_session_kind,
    format_session_status,
};
use crate::tui::app::{CatalogRow, Tab, TuiApp};

/// Renders the full 4-tab WinDust TUI frame.
pub fn draw(frame: &mut Frame<'_>, app: &TuiApp<'_>) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(3),
        ])
        .split(frame.area());

    draw_tabs(frame, app, chunks[0]);

    match app.active_tab {
        Tab::Catalog => draw_catalog_tab(frame, app, chunks[1]),
        Tab::PlanApply => draw_plan_apply_tab(frame, app, chunks[1]),
        Tab::Doctor => draw_doctor_tab(frame, app, chunks[1]),
        Tab::Rollback => draw_rollback_tab(frame, app, chunks[1]),
    }

    draw_footer(frame, app, chunks[2]);
}

fn draw_tabs(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let titles: Vec<Line<'_>> = Tab::ALL
        .iter()
        .map(|tab| Line::from(Span::raw(tab.title())))
        .collect();

    let tabs = Tabs::new(titles)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" WinDust v{} ", env!("CARGO_PKG_VERSION"))),
        )
        .select(app.active_tab as usize)
        .style(Style::default().fg(Color::Gray))
        .highlight_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );

    frame.render_widget(tabs, area);
}

fn draw_catalog_tab(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(6),
            Constraint::Length(3),
        ])
        .split(area);

    let profile_spans: Vec<Span<'_>> = app
        .profile_ids
        .iter()
        .enumerate()
        .flat_map(|(idx, id)| {
            let selected = idx == app.selected_profile_idx;
            let style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };
            vec![Span::styled(format!(" {id} "), style), Span::raw("  ")]
        })
        .collect();

    let profile_bar = Paragraph::new(Line::from(profile_spans)).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Profile Preset (Left/Right or 'p' to switch | 'e' to export profile.toml) "),
    );
    frame.render_widget(profile_bar, chunks[0]);

    let items: Vec<ListItem<'_>> = app
        .catalog_rows
        .iter()
        .enumerate()
        .map(|(idx, row)| {
            let is_cursor = idx == app.catalog_cursor;
            let prefix = if is_cursor { "> " } else { "  " };
            let line = match row {
                CatalogRow::Optimization {
                    id,
                    category_title,
                    title,
                    safety,
                    tier,
                    requires_admin,
                    ..
                } => {
                    let checked = if app.selected_optimizations.contains(*id) {
                        "[x]"
                    } else {
                        "[ ]"
                    };
                    let (safety_badge, safety_color) = match safety {
                        OptimizationSafety::Safe => ("[SAFE]  ", Color::Green),
                        OptimizationSafety::OptIn => ("[OPT-IN]", Color::Yellow),
                    };
                    let tier_span = if *tier == OptimizationTier::Tier1 {
                        Span::styled(
                            " [TIER 1]",
                            Style::default()
                                .fg(Color::Magenta)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        Span::raw("")
                    };
                    let admin_tag = if *requires_admin { " [ADMIN]" } else { "" };
                    Line::from(vec![
                        Span::raw(prefix),
                        Span::styled(checked, Style::default().fg(Color::Cyan)),
                        Span::raw(" "),
                        Span::styled(safety_badge, Style::default().fg(safety_color)),
                        tier_span,
                        Span::raw(" "),
                        Span::styled(
                            format!("[{category_title}] "),
                            Style::default().fg(Color::Blue),
                        ),
                        Span::raw(format!("{title} ({id})")),
                        Span::styled(admin_tag, Style::default().fg(Color::Yellow)),
                    ])
                }
                CatalogRow::App {
                    id,
                    name,
                    category_title,
                    tier_badge,
                    probe,
                    ..
                } => {
                    let checked = if app.selected_apps.contains(id) {
                        "[x]"
                    } else {
                        "[ ]"
                    };
                    let badge_color = if *tier_badge == "[STABLE]" {
                        Color::Green
                    } else {
                        Color::Yellow
                    };
                    let probe_color = match probe {
                        InstallProbe::Preexisting { .. } => Color::Magenta,
                        InstallProbe::ManagedByWinDust { .. } => Color::Green,
                        InstallProbe::NotInstalled => Color::DarkGray,
                    };
                    Line::from(vec![
                        Span::raw(prefix),
                        Span::styled(checked, Style::default().fg(Color::Cyan)),
                        Span::raw(" "),
                        Span::styled(*tier_badge, Style::default().fg(badge_color)),
                        Span::raw(" "),
                        Span::styled(
                            format!("[{category_title}] "),
                            Style::default().fg(Color::Cyan),
                        ),
                        Span::raw(format!("{name} ({id}) — ")),
                        Span::styled(
                            format!("[{}]", format_probe(probe)),
                            Style::default().fg(probe_color),
                        ),
                    ])
                }
            };
            let style = if is_cursor {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            ListItem::new(line).style(style)
        })
        .collect();

    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(
        " Optimizations & Applications (Up/Down to move, Space/Enter to toggle, r to re-probe) ",
    ));
    let mut list_state = ListState::default();
    if !app.catalog_rows.is_empty() {
        list_state.select(Some(app.catalog_cursor));
    }
    frame.render_stateful_widget(list, chunks[1], &mut list_state);

    let detail_text = match app.catalog_rows.get(app.catalog_cursor) {
        Some(CatalogRow::App {
            name,
            category_title,
            description,
            ..
        }) => format!("[{category_title}] {name}: {description}"),
        Some(CatalogRow::Optimization {
            category_title,
            title,
            description,
            ..
        }) => format!("[{category_title}] {title}: {description}"),
        None => "No item selected.".to_owned(),
    };
    let detail = Paragraph::new(detail_text)
        .wrap(Wrap { trim: true })
        .block(Block::default().borders(Borders::ALL).title(" Details "));
    frame.render_widget(detail, chunks[2]);
}

fn draw_plan_apply_tab(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(8),
            Constraint::Min(6),
            Constraint::Length(3),
        ])
        .split(area);

    // Pre-flight checks
    let preflight_items: Vec<ListItem<'_>> = app
        .current_preflight
        .checks
        .iter()
        .map(|c| {
            let (badge, color) = match c.severity {
                CheckSeverity::Ok => ("[OK]   ", Color::Green),
                CheckSeverity::Warn => ("[WARN] ", Color::Yellow),
                CheckSeverity::Blocking => ("[BLOCK]", Color::Red),
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    badge,
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!(" {}: {}", c.title, c.message)),
            ]))
        })
        .collect();

    let preflight_list = List::new(preflight_items).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Pre-Flight Checks "),
    );
    frame.render_widget(preflight_list, chunks[0]);

    // Planned steps / dry-run diff preview
    let plan_widget = if let Some(err) = &app.plan_error {
        List::new(vec![ListItem::new(Line::from(Span::styled(
            format!("Plan validation error: {err}"),
            Style::default().fg(Color::Red),
        )))])
    } else if let Some(plan) = &app.current_plan {
        let items: Vec<ListItem<'_>> = if plan.steps.is_empty() {
            vec![ListItem::new(
                "No steps selected. Toggle tweaks or apps in Tab 1.",
            )]
        } else {
            plan.steps
                .iter()
                .enumerate()
                .map(|(i, step)| {
                    let tier1_span = if step.is_tier1() {
                        Span::styled(
                            " [TIER 1]",
                            Style::default()
                                .fg(Color::Magenta)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        Span::raw("")
                    };
                    let admin_span = if step.requires_admin() {
                        Span::styled(" [ADMIN]", Style::default().fg(Color::Yellow))
                    } else {
                        Span::raw("")
                    };
                    ListItem::new(Line::from(vec![
                        Span::raw(format!("{}. {}", i + 1, describe_plan_step(step))),
                        tier1_span,
                        admin_span,
                    ]))
                })
                .collect()
        };
        List::new(items)
    } else {
        List::new(vec![ListItem::new("No execution plan built.")])
    };

    let plan_title = format!(
        " Plan Preview (skip-restore-point={} | tier1={} | d=dry-run | a=apply | s=restore-pt | t=tier1 | r=refresh) ",
        if app.skip_restore_point { "ON" } else { "OFF" },
        if app.allow_tier1 { "ON" } else { "OFF" }
    );
    frame.render_widget(
        plan_widget.block(Block::default().borders(Borders::ALL).title(plan_title)),
        chunks[1],
    );

    // Progress gauge
    let gauge_label = if app.pending_default_apps_offer {
        "Apply complete — press 'o' to open ms-settings:defaultapps".to_owned()
    } else {
        format!("Apply Progress: {}%", app.last_apply_progress_pct)
    };
    let gauge = Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(" Execution "))
        .gauge_style(Style::default().fg(Color::Cyan))
        .percent(app.last_apply_progress_pct)
        .label(gauge_label);
    frame.render_widget(gauge, chunks[2]);
}

fn draw_doctor_tab(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let items: Vec<ListItem<'_>> = match &app.doctor_report {
        None => vec![ListItem::new("No doctor report available.")],
        Some(report) if report.is_clean() => vec![ListItem::new(Line::from(Span::styled(
            format!(
                "CLEAN — checked {} active session(s), 0 drift items detected.",
                report.checked_sessions
            ),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )))],
        Some(report) => report
            .items
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let prefix = if idx == app.doctor_cursor { "> " } else { "  " };
                let style = if idx == app.doctor_cursor {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default().fg(Color::Yellow)
                };
                ListItem::new(format!("{prefix}{}", describe_drift_item(item))).style(style)
            })
            .collect(),
    };

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Doctor — Drift vs Active Journal ('f' to fix drift | 'r' to re-scan) "),
    );
    frame.render_widget(list, area);
}

fn draw_rollback_tab(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let items: Vec<ListItem<'_>> = if app.history_rows.is_empty() {
        vec![ListItem::new(
            "No journal sessions recorded yet. Apply a profile in Tab 2 first.",
        )]
    } else {
        app.history_rows
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let is_cursor = idx == app.history_cursor;
                let prefix = if is_cursor { "> " } else { "  " };
                let kind_color = match s.session_kind {
                    SessionKind::Apply => Color::Cyan,
                    SessionKind::Repair => Color::Yellow,
                };
                let status_color = match s.status {
                    SessionStatus::Applied => Color::Green,
                    SessionStatus::RolledBack => Color::DarkGray,
                    SessionStatus::PartialFailed => Color::Red,
                    SessionStatus::InProgress => Color::Yellow,
                };
                let line = Line::from(vec![
                    Span::raw(prefix),
                    Span::styled(
                        format!("[{}] ", format_session_kind(s.session_kind)),
                        Style::default().fg(kind_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(format!(
                        "{} | {} | {} entries | ",
                        s.created_at.format("%Y-%m-%d %H:%M UTC"),
                        s.profile_name,
                        s.entry_count
                    )),
                    Span::styled(
                        format_session_status(s.status),
                        Style::default().fg(status_color),
                    ),
                    Span::raw(format!(" | {}", s.id)),
                ]);
                let style = if is_cursor {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                ListItem::new(line).style(style)
            })
            .collect()
    };

    let list = List::new(items).block(
        Block::default().borders(Borders::ALL).title(
            " Rollback & Journal History (Up/Down to select | 'r' revert selected | 'l' revert --last | 'R' refresh) ",
        ),
    );
    frame.render_widget(list, area);
}

fn draw_footer(frame: &mut Frame<'_>, app: &TuiApp<'_>, area: Rect) {
    let footer = Paragraph::new(app.status_message.as_str())
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Status (Tab / 1-4: switch tab | q / Esc: quit) "),
        );
    frame.render_widget(footer, area);
}
