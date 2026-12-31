use egui::{
    Align, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    Ui, Vec2,
};
use windust_core::{
    JournalEntry, JournalSession, JournalStore, RollbackTarget, SessionStatus, i18n,
};

use crate::present::{
    format_hive, format_reg_value, format_service_start, format_session_kind,
    format_session_status, tr,
};
use crate::state::{GuiState, PendingConfirm};
use crate::theme::{
    self, BG_SURFACE, BORDER_SUBTLE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;
use crate::worker::WorkerCmd;

/// Cached read-only journal session loaded on selection change (zero per-frame disk I/O).
#[derive(Clone)]
struct CachedJournalInspect {
    session_id: String,
    entry_count: usize,
    entries: Vec<(String, String)>,
    warnings: Vec<String>,
}

/// Concise `(tag, detail)` presentation of a single WAL `JournalEntry` for the inspector.
fn describe_journal_entry(entry: &JournalEntry) -> (&'static str, String) {
    match entry {
        JournalEntry::RegistryChange {
            key,
            prior,
            applied,
            ..
        } => (
            "REG",
            format!(
                "{}\\{}\\{}: {} -> {}",
                format_hive(key.hive),
                key.path,
                key.name,
                format_reg_value(prior.as_ref()),
                format_reg_value(applied.as_ref())
            ),
        ),
        JournalEntry::ServiceChange {
            service,
            prior_start_type,
            applied_start_type,
            ..
        } => (
            "SVC",
            format!(
                "{service}: {} -> {}",
                format_service_start(*prior_start_type),
                format_service_start(*applied_start_type)
            ),
        ),
        JournalEntry::IfeoChange {
            target_exe,
            applied_debugger,
            ..
        } => ("IFEO", format!("{target_exe} -> {applied_debugger}")),
        JournalEntry::PackageInstall {
            app_id,
            provider,
            preexisting,
            ..
        } => (
            "APP",
            format!(
                "{app_id} ({provider}{})",
                if *preexisting {
                    ", preexisting protected"
                } else {
                    ""
                }
            ),
        ),
        JournalEntry::AutostartChange { name, .. } => ("RUN", format!("HKCU Run '{name}'")),
        JournalEntry::RestorePoint {
            description,
            created,
            ..
        } => (
            "RESTORE",
            format!(
                "{description} ({})",
                if *created { "created" } else { "skipped" }
            ),
        ),
        JournalEntry::ScheduledTaskChange {
            task_path,
            prior_enabled,
            applied_enabled,
            ..
        } => (
            "TASK",
            format!(
                "{task_path}: {} -> {}",
                if *prior_enabled { "on" } else { "off" },
                if *applied_enabled { "on" } else { "off" }
            ),
        ),
        JournalEntry::AppxRemoval {
            package_name,
            store_id,
            ..
        } => (
            "APPX",
            format!("{package_name} (StoreId={store_id}, online restore)"),
        ),
        JournalEntry::OptionalFeatureChange {
            feature_name,
            prior_enabled,
            applied_enabled,
            ..
        } => (
            "FEAT",
            format!(
                "{feature_name}: {} -> {}",
                if *prior_enabled { "on" } else { "off" },
                if *applied_enabled { "on" } else { "off" }
            ),
        ),
        JournalEntry::PowerSchemeChange {
            prior_guid,
            applied_guid,
            ..
        } => ("PWR", format!("{prior_guid} -> {applied_guid}")),
        JournalEntry::DnsChange {
            prior,
            applied_preset,
            ..
        } => (
            "DNS",
            format!("{} -> {}", prior.interface_name, applied_preset.title()),
        ),
        JournalEntry::AppPresetChange {
            app_id,
            config_path,
            backup_path,
            ..
        } => (
            "PRESET",
            format!(
                "{app_id}: {}{}",
                config_path.display(),
                if backup_path.is_some() {
                    " (backup saved)"
                } else {
                    ""
                }
            ),
        ),
    }
}

fn load_cached_session_entries(
    ui: &Ui,
    state: &GuiState,
    session_id: &str,
    entry_count: usize,
) -> Option<CachedJournalInspect> {
    let cache_id = egui::Id::new("wal_session_inspect_cache");
    if let Some(cached) = ui.data(|d| d.get_temp::<CachedJournalInspect>(cache_id))
        && cached.session_id == session_id
        && cached.entry_count == entry_count
    {
        return Some(cached);
    }

    let store = JournalStore::new(state.paths.journal.clone());
    let loaded: JournalSession = store.load_session(session_id).ok()?;
    let entries = loaded
        .entries
        .iter()
        .map(|e| {
            let (tag, detail) = describe_journal_entry(e);
            (tag.to_owned(), detail)
        })
        .collect();
    let inspect = CachedJournalInspect {
        session_id: session_id.to_owned(),
        entry_count,
        entries,
        warnings: loaded.warnings,
    };
    ui.data_mut(|d| d.insert_temp(cache_id, inspect.clone()));
    Some(inspect)
}

/// Main body for `[F5] ROLLBACK`: compact command bar + Split-Pane WAL Ledger
/// (Left: sessions table `TIME | KIND | PROFILE | STATUS | OPS`, Right: selected session inspector).
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let busy = state.is_busy();
    let lang = state.lang;
    let s = i18n::strings(lang);
    let active_count = state.active_session_count();
    let has_active = active_count > 0;
    let protected_count = state.preexisting_protected_count();

    let sessions: Vec<_> = state.sessions_newest_first().into_iter().cloned().collect();

    let selected_active = state.selected_session_id.as_ref().and_then(|id| {
        sessions
            .iter()
            .find(|sess| &sess.id == id && sess.status != SessionStatus::RolledBack)
            .map(|sess| sess.id.clone())
    });

    // 1. Compact Command Bar + Summary Stats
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
                        tr(
                            lang,
                            "Refreshing journal history...",
                            "Actualizando historial del diario...",
                        ),
                        WorkerCmd::RefreshStatus,
                    ));
                }
                if theme::console_button(ui, s.action_dry_run, false, !busy && has_active).clicked()
                {
                    let target = selected_active
                        .clone()
                        .map(RollbackTarget::Session)
                        .unwrap_or(RollbackTarget::Last);
                    queue.push(QueuedCmd::new(
                        tr(
                            lang,
                            "Running rollback dry-run...",
                            "Ejecutando simulacion de rollback...",
                        ),
                        WorkerCmd::Rollback {
                            target,
                            dry_run: true,
                        },
                    ));
                }
                if theme::console_button(
                    ui,
                    tr(lang, "ROLLBACK LAST", "REVERTIR ULTIMA"),
                    true,
                    !busy && has_active,
                )
                .clicked()
                {
                    state.pending_confirm = Some(PendingConfirm::Rollback {
                        target: RollbackTarget::Last,
                        description: "Revert the latest active Apply session and any dependent Repair sessions, restoring the original pre-Apply state. Preexisting apps are preserved.".to_owned(),
                    });
                }
                if theme::console_button(
                    ui,
                    tr(lang, "ROLLBACK SELECTED", "REVERTIR SEL"),
                    false,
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
                if theme::console_danger_button(
                    ui,
                    tr(lang, "ROLLBACK ALL", "REVERTIR TODO"),
                    !busy && has_active,
                )
                .clicked()
                {
                    state.pending_confirm = Some(PendingConfirm::Rollback {
                        target: RollbackTarget::All,
                        description: format!(
                            "Revert all {active_count} active session(s) in strict LIFO order. Preexisting apps are never uninstalled."
                        ),
                    });
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let stats = format!(
                        "ACTIVE:{active_count} | HIST:{} | PROT:{protected_count}",
                        sessions.len()
                    );
                    ui.label(
                        RichText::new(stats)
                            .font(FontId::new(10.0, FontFamily::Monospace))
                            .color(TEXT_BRIGHT)
                            .strong(),
                    );
                });
            });
        });

    ui.add_space(6.0);

    // Optional error / latest rollback report banner
    if let Some(err) = &state.status_error {
        theme::console_banner(ui, Tone::Error, "WAL ERROR", err);
        ui.add_space(4.0);
    }
    if let Some(report) = &state.last_rollback {
        let tone = if report.warnings.is_empty() {
            Tone::Ok
        } else {
            Tone::Warn
        };
        let tag = if report.dry_run {
            "DRY-RUN ROLLBACK"
        } else {
            "ROLLBACK DONE"
        };
        let mut summary = format!(
            "{} session(s), {} action(s)",
            report.reverted_sessions.len(),
            report.actions.len()
        );
        if !report.skipped_preexisting.is_empty() {
            summary.push_str(&format!(
                " | preserved preexisting: {}",
                report.skipped_preexisting.join(", ")
            ));
        }
        theme::console_banner(ui, tone, tag, &summary);
        ui.add_space(4.0);
    }

    // 2. Split-Pane WAL Ledger: Left = Sessions Table, Right = Journal Entries Inspector
    let avail = ui.available_size();
    let gap = 6.0_f32;
    let pane_h = avail.y.max(160.0);
    let left_w = ((avail.x - gap) * 0.56).clamp(320.0, (avail.x - gap - 230.0).max(320.0));
    let right_w = (avail.x - gap - left_w).max(220.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;

        // LEFT PANE: WAL Sessions Table
        ui.allocate_ui_with_layout(
            Vec2::new(left_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let tag = format!("{} RECORDED", sessions.len());
                theme::console_pane(ui, "WAL LEDGER SESSIONS", Some(&tag), |ui| {
                    let time_w = if left_w >= 460.0 { 118.0 } else { 96.0 };
                    let kind_w = 56.0_f32;
                    let status_w = 78.0_f32;
                    let ops_w = 34.0_f32;

                    theme::console_table_header(
                        ui,
                        &[
                            ("TIME", time_w),
                            ("KIND", kind_w),
                            ("PROFILE", 0.0),
                            ("STATUS", status_w),
                            ("OPS", ops_w),
                        ],
                    );

                    let scroll_h = (ui.available_height() - 2.0).max(100.0);
                    ScrollArea::vertical()
                        .id_salt("rollback_sessions_scroll")
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            if sessions.is_empty() {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("No WAL journal sessions recorded yet.")
                                        .font(FontId::new(10.5, FontFamily::Monospace))
                                        .color(TEXT_MUTED),
                                );
                                return;
                            }

                            for session in &sessions {
                                let focused = state.selected_session_id.as_deref()
                                    == Some(session.id.as_str());
                                let (kind_lbl, kind_tone) =
                                    format_session_kind(session.session_kind);
                                let (status_lbl, status_tone) =
                                    format_session_status(session.status);
                                let time_str = session
                                    .created_at
                                    .format("%y-%m-%d %H:%M:%S")
                                    .to_string();

                                let row_resp = theme::console_row_frame(
                                    ui,
                                    focused,
                                    false,
                                    |ui, primary_fg, dim_fg| {
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(time_w, 18.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_min_width(time_w);
                                                ui.set_max_width(time_w);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&time_str)
                                                            .font(FontId::new(
                                                                9.8,
                                                                FontFamily::Monospace,
                                                            ))
                                                            .color(dim_fg),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        );
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(kind_w, 18.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_min_width(kind_w);
                                                ui.set_max_width(kind_w);
                                                theme::console_tag(
                                                    ui, kind_lbl, kind_tone, focused,
                                                );
                                            },
                                        );
                                        let prof_w = (ui.available_width()
                                            - status_w
                                            - ops_w
                                            - 12.0)
                                            .max(50.0);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(prof_w, 18.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_min_width(prof_w);
                                                ui.set_max_width(prof_w);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&session.profile_name)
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
                                            Vec2::new(status_w, 18.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_min_width(status_w);
                                                ui.set_max_width(status_w);
                                                theme::console_tag(
                                                    ui,
                                                    status_lbl,
                                                    status_tone,
                                                    focused,
                                                );
                                            },
                                        );
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(ops_w, 18.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_min_width(ops_w);
                                                ui.set_max_width(ops_w);
                                                ui.label(
                                                    RichText::new(session.entry_count.to_string())
                                                        .font(FontId::new(
                                                            10.0,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(primary_fg),
                                                );
                                            },
                                        );
                                    },
                                );

                                if row_resp.clicked() {
                                    state.selected_session_id = Some(session.id.clone());
                                }
                            }
                        });
                });
            },
        );

        // RIGHT PANE: Selected Session Journal Entries Inspector
        ui.allocate_ui_with_layout(
            Vec2::new(right_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let selected_session = state
                    .selected_session_id
                    .as_deref()
                    .and_then(|id| sessions.iter().find(|s| s.id == id))
                    .or_else(|| sessions.first());

                let tag = selected_session.map(|s| format!("{} OPS", s.entry_count));
                theme::console_pane(ui, "SESSION INSPECTOR", tag.as_deref(), |ui| {
                    let scroll_h = (ui.available_height() - 2.0).max(100.0);
                    ScrollArea::vertical()
                        .id_salt("rollback_inspector_scroll")
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            let Some(sess) = selected_session else {
                                ui.label(
                                    RichText::new(
                                        "Apply a plan to record an atomic WAL session. Preexisting apps are never uninstalled during rollback.",
                                    )
                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                    .color(TEXT_MUTED),
                                );
                                return;
                            };

                            let (kind_lbl, _) = format_session_kind(sess.session_kind);
                            let (status_lbl, _) = format_session_status(sess.status);

                            theme::nfo_kv_line(ui, "SESSION ID", &sess.id, 12, true);
                            theme::nfo_kv_line(ui, "PROFILE", &sess.profile_name, 12, false);
                            theme::nfo_kv_line(ui, "KIND", kind_lbl, 12, false);
                            theme::nfo_kv_line(
                                ui,
                                "STATUS",
                                status_lbl,
                                12,
                                sess.status != SessionStatus::RolledBack,
                            );
                            theme::nfo_kv_line(
                                ui,
                                "CREATED",
                                &sess.created_at.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
                                12,
                                false,
                            );
                            theme::nfo_kv_line(
                                ui,
                                "ENTRIES",
                                &sess.entry_count.to_string(),
                                12,
                                false,
                            );
                            if sess.warning_count > 0 {
                                theme::nfo_kv_line(
                                    ui,
                                    "WARNINGS",
                                    &sess.warning_count.to_string(),
                                    12,
                                    true,
                                );
                            }
                            if let Some(parent) = &sess.parent_apply_session_id {
                                theme::nfo_kv_line(ui, "PARENT", parent, 12, false);
                            }

                            ui.add_space(5.0);
                            theme::console_section_rule(ui, "JOURNAL ENTRIES", None);
                            ui.add_space(3.0);

                            if let Some(cached) = load_cached_session_entries(
                                ui,
                                state,
                                &sess.id,
                                sess.entry_count,
                            ) {
                                if cached.entries.is_empty() {
                                    ui.label(
                                        RichText::new("No individual mutation entries recorded.")
                                            .font(FontId::new(10.0, FontFamily::Monospace))
                                            .color(TEXT_MUTED),
                                    );
                                } else {
                                    for (idx, (tag, detail)) in cached.entries.iter().enumerate() {
                                        ui.horizontal_top(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            ui.label(
                                                RichText::new(format!("{:02}", idx + 1))
                                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                                    .color(TEXT_MUTED),
                                            );
                                            theme::console_tag(ui, tag, Tone::Neutral, false);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(detail)
                                                        .font(FontId::new(
                                                            9.8,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(TEXT_PRIMARY),
                                                )
                                                .wrap(),
                                            );
                                        });
                                    }
                                }

                                for w in &cached.warnings {
                                    ui.add_space(2.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("WARN: {w}"))
                                                .font(FontId::new(9.8, FontFamily::Monospace))
                                                .color(Tone::Warn.fg()),
                                        )
                                        .wrap(),
                                    );
                                }
                            } else {
                                ui.label(
                                    RichText::new(
                                        "Journal file details unavailable in current workspace.",
                                    )
                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                    .color(TEXT_MUTED),
                                );
                            }

                            ui.add_space(6.0);
                            theme::console_separator(ui);
                            ui.add_space(3.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(
                                        "LIFO Contract: Rollback Last reverts the newest active Apply session plus dependent Repair sessions. Preexisting apps are never uninstalled.",
                                    )
                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                    .color(TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                        });
                });
            },
        );
    });
}
