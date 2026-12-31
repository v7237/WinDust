use std::path::PathBuf;
use std::sync::Arc;

use egui::{
    Align, CentralPanel, Context, CornerRadius, Frame, Key, Layout, Margin, RichText, Sense,
    SidePanel, Stroke, StrokeKind, TextEdit, TopBottomPanel, Ui, Vec2, Window,
};
use windust_catalog::{Catalog, CatalogTrustState};
use windust_core::{Lang, WinDustPaths, i18n};
use windust_winops::SystemBackend;

use crate::present::{format_catalog_trust, tr};
use crate::state::{GuiState, NavTab, PendingConfirm, ProfileIoMode};
use crate::theme::{
    self, BG_BASE, BG_HOVER, BG_SURFACE, BORDER_SUBTLE, HEADER_HEIGHT, RAIL_WIDTH,
    STATUS_STRIP_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::{self, QueuedCmd};
use crate::worker::{RepaintNotifier, WorkerCmd, WorkerHandle};

/// Native `eframe::App` shell wrapping `GuiState` and the dedicated background `WorkerHandle`.
///
/// Strict 0% idle CPU invariant:
/// - `update()` NEVER calls `ctx.request_repaint()` or `ctx.request_repaint_after(...)`.
/// - No `egui::Spinner` or polling timer is used anywhere.
/// - The background worker wakes the event loop ONCE per emitted `WorkerEvent`.
pub struct WinDustGuiApp {
    state: GuiState,
    worker: WorkerHandle,
}

impl WinDustGuiApp {
    #[must_use]
    pub fn new(
        backend: Arc<dyn SystemBackend>,
        catalog: Arc<Catalog>,
        catalog_trust: CatalogTrustState,
        paths: WinDustPaths,
        renderer_label: &'static str,
        notifier: RepaintNotifier,
    ) -> Self {
        let mut state = GuiState::new(
            Arc::clone(&catalog),
            catalog_trust.clone(),
            paths.clone(),
            renderer_label,
        );
        let worker = WorkerHandle::spawn(backend, catalog, catalog_trust, paths, notifier);

        // Kick off one initial offline background snapshot on startup (ZERO network traffic).
        state.set_busy("Loading system state...");
        let _ = worker.send(state.refresh_all_cmd());

        Self { state, worker }
    }

    fn drain_worker_events(&mut self) {
        while let Some(event) = self.worker.try_recv() {
            if let Some(follow_up) = self.state.apply_event(event) {
                let _ = self.worker.send(follow_up);
            }
        }
    }

    fn dispatch_queued(&mut self, queue: Vec<QueuedCmd>) {
        for item in queue {
            self.state.set_busy(item.busy_label);
            if !self.worker.send(item.cmd) {
                self.state.busy_label = None;
                self.state.notice = crate::state::StatusNotice {
                    tone: Tone::Error,
                    message: "Background worker channel is closed.".to_owned(),
                };
                break;
            }
        }
    }

    fn draw_left_rail(&mut self, ctx: &Context, queue: &mut Vec<QueuedCmd>) {
        SidePanel::left("windust_nav_rail")
            .exact_width(RAIL_WIDTH)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(Margin::symmetric(12, 14)),
            )
            .show(ctx, |ui| {
                // Wordmark with official WD vector logo (#C6F456 accent) + [EN][ES] switcher
                let lang = self.state.lang;
                let s = i18n::strings(lang);
                ui.horizontal(|ui| {
                    theme::draw_windust_logo(ui, 26.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("WINDUST")
                                    .size(14.5)
                                    .color(TEXT_PRIMARY)
                                    .strong(),
                            );
                            theme::pill_badge(
                                ui,
                                concat!("v", env!("CARGO_PKG_VERSION")),
                                Tone::Neutral,
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr(lang, "WIN11 // WAL", "WIN11 // WAL"))
                                    .size(9.5)
                                    .color(TEXT_MUTED),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(pick_es) =
                                    theme::segmented_lang_selector(ui, lang == Lang::Es)
                                {
                                    self.state
                                        .set_lang(if pick_es { Lang::Es } else { Lang::En });
                                }
                            });
                        });
                    });
                });

                ui.add_space(10.0);
                theme::hairline_divider(ui);
                ui.add_space(10.0);

                // 7 Dedicated Navigation Sections with 14px geometric icons + counters.
                let opt_count = self.state.selected_optimizations.len();
                let app_count = self.state.selected_apps.len();
                let step_count = self.state.planned_step_count();
                let drift_count = self.state.drift_count();
                let active_sessions = self.state.active_session_count();
                let maint_running = self.state.maintenance_running.is_some();
                let unattend_invalid = self.state.unattend.validation_error.is_some();

                self.nav_item(
                    ui,
                    NavTab::Optimizations,
                    (opt_count > 0).then_some((opt_count.to_string(), Tone::Neutral)),
                );
                self.nav_item(
                    ui,
                    NavTab::AppReplacements,
                    (app_count > 0).then_some((app_count.to_string(), Tone::Neutral)),
                );
                self.nav_item(
                    ui,
                    NavTab::PlanApply,
                    (step_count > 0).then_some((step_count.to_string(), Tone::Accent)),
                );
                self.nav_item(
                    ui,
                    NavTab::Doctor,
                    (drift_count > 0).then_some((drift_count.to_string(), Tone::Error)),
                );
                self.nav_item(
                    ui,
                    NavTab::Rollback,
                    (active_sessions > 0).then_some((active_sessions.to_string(), Tone::Accent)),
                );
                self.nav_item(
                    ui,
                    NavTab::Maintenance,
                    maint_running.then_some(("RUN".to_owned(), Tone::Warn)),
                );
                self.nav_item(
                    ui,
                    NavTab::UnattendBuilder,
                    unattend_invalid.then_some(("ERR".to_owned(), Tone::Error)),
                );

                // Bottom static NFO system information block (0px wireframe)
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    Frame::new()
                        .fill(BG_BASE)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(CornerRadius::ZERO)
                        .inner_margin(Margin::symmetric(9, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 4.0;

                            if theme::micro_button(
                                ui,
                                s.action_sync_catalog,
                                false,
                                !self.state.is_busy(),
                            )
                            .clicked()
                            {
                                queue.push(QueuedCmd::new(
                                    tr(
                                        lang,
                                        "Syncing signed catalog...",
                                        "Sincronizando catalogo firmado...",
                                    ),
                                    WorkerCmd::SyncCatalog,
                                ));
                            }

                            let (trust_label, _) = format_catalog_trust(&self.state.catalog_trust);
                            let trust_short = trust_label
                                .strip_prefix("Catalog: ")
                                .unwrap_or(&trust_label);
                            theme::nfo_kv_row(ui, "CAT", trust_short, false);

                            theme::hairline_divider(ui);

                            let winget_val = if self.state.system.winget_available {
                                "OK"
                            } else {
                                "OFF"
                            };
                            theme::nfo_kv_row(ui, "WINGET", winget_val, false);

                            let priv_val = match self.state.system.elevated {
                                Some(true) => "ADMIN",
                                Some(false) => "USER",
                                None => "--",
                            };
                            theme::nfo_kv_row(
                                ui,
                                "PRIV",
                                priv_val,
                                self.state.system.elevated == Some(true),
                            );

                            let build_val = match (
                                self.state.system.windows_display_version.as_deref(),
                                self.state.system.windows_build,
                            ) {
                                (Some(ver), Some(b)) if !ver.is_empty() => format!("{ver}.{b}"),
                                (_, Some(b)) => b.to_string(),
                                _ => "--".to_owned(),
                            };
                            theme::nfo_kv_row(ui, "BUILD", &build_val, false);

                            let edition_short = self
                                .state
                                .system
                                .windows_edition
                                .as_ref()
                                .map(|e| e.display_label().replace("Windows 11 ", "W11 "))
                                .unwrap_or_else(|| "W11".to_owned());
                            theme::nfo_kv_row(ui, "OS", &edition_short, false);

                            ui.label(
                                RichText::new("-- SYSTEM INFO --")
                                    .size(9.5)
                                    .color(TEXT_MUTED)
                                    .strong(),
                            );
                        });
                });
            });
    }

    fn nav_item(&mut self, ui: &mut Ui, tab: NavTab, badge: Option<(String, Tone)>) {
        let active = self.state.active_tab == tab;
        let fill = if active { BG_HOVER } else { BG_SURFACE };
        let stroke = if active {
            Stroke::new(1.0_f32, theme::BORDER_HIGH)
        } else {
            Stroke::new(1.0_f32, BORDER_SUBTLE)
        };
        let text_color = if active { TEXT_PRIMARY } else { TEXT_SECONDARY };
        let icon_color = if active { TEXT_PRIMARY } else { TEXT_MUTED };

        let response = Frame::new()
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (bar_rect, _) =
                        ui.allocate_exact_size(Vec2::new(3.0, 14.0), Sense::hover());
                    if active {
                        ui.painter()
                            .rect_filled(bar_rect, CornerRadius::ZERO, theme::INVERT_BG);
                    }
                    theme::draw_nav_icon(ui, tab.icon(), icon_color);
                    ui.label(
                        RichText::new(tab.title_for(self.state.lang))
                            .size(11.8)
                            .color(text_color)
                            .strong(),
                    );
                    if let Some((count, tone)) = badge {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            theme::pill_badge(ui, &count, tone);
                        });
                    }
                });
            })
            .response
            .interact(Sense::click());

        if response.hovered() && !active {
            ui.painter().rect_stroke(
                response.rect,
                CornerRadius::ZERO,
                Stroke::new(1.0_f32, theme::BORDER_STRONG),
                StrokeKind::Inside,
            );
        }

        if response.clicked() {
            self.state.active_tab = tab;
        }
        ui.add_space(3.0);
    }

    fn draw_top_header(&mut self, ctx: &Context, queue: &mut Vec<QueuedCmd>) {
        TopBottomPanel::top("windust_top_header")
            .exact_height(HEADER_HEIGHT)
            .frame(
                Frame::new()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(Margin::symmetric(18, 8)),
            )
            .show(ctx, |ui| {
                let lang = self.state.lang;
                let s = i18n::strings(lang);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "// {}",
                                self.state.active_tab.title_for(lang).to_ascii_uppercase()
                            ))
                            .size(14.0)
                            .color(TEXT_PRIMARY)
                            .strong(),
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::search_pill_button(ui, s.action_quick_search).clicked() {
                                self.state.open_palette();
                            }
                            ui.add_space(4.0);

                            match self.state.active_tab {
                                NavTab::Optimizations => {
                                    views::optimizations::draw_header_actions(
                                        ui,
                                        &mut self.state,
                                        queue,
                                    );
                                }
                                NavTab::AppReplacements => {
                                    views::apps::draw_header_actions(ui, &mut self.state, queue);
                                }
                                NavTab::PlanApply => {
                                    views::plan_apply::draw_header_actions(
                                        ui,
                                        &mut self.state,
                                        queue,
                                    );
                                }
                                NavTab::Doctor => {
                                    views::doctor::draw_header_actions(ui, &mut self.state, queue);
                                }
                                NavTab::Rollback => {
                                    views::rollback::draw_header_actions(
                                        ui,
                                        &mut self.state,
                                        queue,
                                    );
                                }
                                NavTab::Maintenance => {
                                    views::maintenance::draw_header_actions(
                                        ui,
                                        &mut self.state,
                                        queue,
                                    );
                                }
                                NavTab::UnattendBuilder => {
                                    views::unattend::draw_header_actions(
                                        ui,
                                        &mut self.state,
                                        queue,
                                    );
                                }
                            }
                        });
                    });

                    ui.add(
                        egui::Label::new(
                            RichText::new(self.state.active_tab.subtitle_for(lang))
                                .size(11.0)
                                .color(TEXT_MUTED),
                        )
                        .truncate(),
                    );
                });
            });
    }

    fn draw_status_strip(&self, ctx: &Context) {
        TopBottomPanel::bottom("windust_status_strip")
            .exact_height(STATUS_STRIP_HEIGHT)
            .frame(
                Frame::new()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(Margin::symmetric(16, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    theme::status_dot(ui, self.state.notice.tone.fg());
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            self.state.notice.tone.prefix(),
                            self.state.notice.message
                        ))
                        .size(11.0)
                        .color(TEXT_SECONDARY),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        theme::pill_badge(ui, self.state.renderer_label, Tone::Neutral);
                        ui.add_space(6.0);
                        if let Some(busy) = &self.state.busy_label {
                            theme::pill_badge(ui, &format!("Working: {busy}"), Tone::Accent);
                        } else {
                            theme::pill_badge(ui, "Idle", Tone::Neutral);
                        }
                    });
                });
            });
    }

    fn draw_confirm_modal(&mut self, ctx: &Context, queue: &mut Vec<QueuedCmd>) {
        let Some(confirm) = self.state.pending_confirm.clone() else {
            return;
        };

        let mut close_modal = false;

        Window::new("Confirm Operation")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(430.0)
            .max_width(430.0)
            .show(ctx, |ui| {
                match &confirm {
                    PendingConfirm::ApplyPlan {
                        profile_name,
                        step_count,
                        requires_admin,
                        custom_overrides,
                        has_tier1_steps,
                        tier1_warnings,
                    } => {
                        ui.label(
                            RichText::new(format!(
                                "Apply profile '{profile_name}' ({step_count} step(s)) to this Windows installation?"
                            ))
                            .size(13.0)
                            .color(TEXT_PRIMARY)
                            .strong(),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "All portable GitHub assets are prefetched and SHA-256 verified before the first OS mutation. Every step is recorded atomically for LIFO rollback.",
                            )
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                        );
                        if *has_tier1_steps {
                            ui.add_space(8.0);
                            let t1_resp = theme::banner_frame(Tone::Warn).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    theme::pill_badge(ui, "TIER 1 OPT-IN", Tone::Warn);
                                    ui.label(
                                        RichText::new("Reinforced Tier 1 confirmation required")
                                            .size(11.8)
                                            .color(Tone::Warn.fg())
                                            .strong(),
                                    );
                                });
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "This plan includes opt-in Tier 1 changes outside offline-only Tier 0 presets. Review these caveats before continuing:",
                                    )
                                    .size(11.2)
                                    .color(TEXT_SECONDARY),
                                );
                                ui.add_space(3.0);
                                for warning in tier1_warnings {
                                    ui.label(
                                        RichText::new(format!("  - {warning}"))
                                            .size(11.0)
                                            .color(TEXT_PRIMARY),
                                    );
                                }
                            });
                            theme::paint_double_border_if_alert(
                                ui,
                                t1_resp.response.rect,
                                Tone::Warn,
                            );
                        }
                        if !custom_overrides.is_empty() {
                            ui.add_space(8.0);
                            theme::banner_frame(Tone::Warn).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    theme::pill_badge(ui, "CUSTOM OVERRIDE", Tone::Warn);
                                    ui.label(
                                        RichText::new(format!(
                                            "{} user-customized setting(s)",
                                            custom_overrides.len()
                                        ))
                                        .size(11.8)
                                        .color(Tone::Warn.fg())
                                        .strong(),
                                    );
                                });
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "The following planned optimization(s) already have a custom value outside WinDust and will be overridden. Exact prior values are saved to the WAL journal so Rollback remains 100% reversible:",
                                    )
                                    .size(11.2)
                                    .color(TEXT_SECONDARY),
                                );
                                ui.add_space(3.0);
                                for id in custom_overrides.iter().take(5) {
                                    ui.label(
                                        RichText::new(format!("  - {id}"))
                                            .monospace()
                                            .size(10.5)
                                            .color(TEXT_PRIMARY),
                                    );
                                }
                                if custom_overrides.len() > 5 {
                                    ui.label(
                                        RichText::new(format!(
                                            "  + {} more",
                                            custom_overrides.len() - 5
                                        ))
                                        .monospace()
                                        .size(10.5)
                                        .color(TEXT_MUTED),
                                    );
                                }
                            });
                        }
                        if *requires_admin {
                            ui.add_space(6.0);
                            theme::pill_badge(ui, "REQUIRES ADMINISTRATOR", Tone::Warn);
                        }
                    }
                    PendingConfirm::RepairDrift {
                        drift_count,
                        requires_admin,
                    } => {
                        ui.label(
                            RichText::new(format!(
                                "Repair {drift_count} detected drift item(s)?"
                            ))
                            .size(13.0)
                            .color(TEXT_PRIMARY)
                            .strong(),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Creates a linked Repair journal session under the latest active Apply session.",
                            )
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                        );
                        if *requires_admin {
                            ui.add_space(6.0);
                            theme::pill_badge(ui, "REQUIRES ADMINISTRATOR", Tone::Warn);
                        }
                    }
                    PendingConfirm::Rollback { description, .. } => {
                        ui.label(
                            RichText::new("Execute transactional rollback?")
                                .size(13.0)
                                .color(TEXT_PRIMARY)
                                .strong(),
                        );
                        ui.add_space(6.0);
                        ui.label(RichText::new(description).size(12.0).color(TEXT_SECONDARY));
                    }
                }

                ui.add_space(12.0);
                theme::hairline_divider(ui);
                ui.add_space(8.0);

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let confirm_clicked = match &confirm {
                        PendingConfirm::Rollback { .. } => {
                            theme::danger_button(ui, "Confirm Rollback", !self.state.is_busy())
                                .clicked()
                        }
                        PendingConfirm::ApplyPlan {
                            has_tier1_steps, ..
                        } => {
                            let label = if *has_tier1_steps {
                                "Confirm Tier 1 Apply"
                            } else {
                                "Confirm Apply"
                            };
                            theme::primary_button(ui, label, !self.state.is_busy()).clicked()
                        }
                        PendingConfirm::RepairDrift { .. } => {
                            theme::primary_button(ui, "Confirm Repair", !self.state.is_busy())
                                .clicked()
                        }
                    };

                    if confirm_clicked {
                        match &confirm {
                            PendingConfirm::ApplyPlan { .. } => {
                                if let Some(plan) = self.state.current_plan.clone() {
                                    let opts = self.state.apply_options(false);
                                    queue.push(QueuedCmd::new(
                                        "Applying plan...",
                                        WorkerCmd::Apply { plan, opts },
                                    ));
                                }
                            }
                            PendingConfirm::RepairDrift { .. } => {
                                queue.push(QueuedCmd::new(
                                    "Repairing drift...",
                                    WorkerCmd::DoctorFix { dry_run: false },
                                ));
                            }
                            PendingConfirm::Rollback { target, .. } => {
                                queue.push(QueuedCmd::new(
                                    "Rolling back session(s)...",
                                    WorkerCmd::Rollback {
                                        target: target.clone(),
                                        dry_run: false,
                                    },
                                ));
                            }
                        }
                        close_modal = true;
                    }

                    if theme::secondary_button(ui, i18n::strings(self.state.lang).action_cancel, true).clicked() {
                        close_modal = true;
                    }
                });
            });

        if close_modal {
            self.state.pending_confirm = None;
        }
    }

    fn draw_profile_modal(&mut self, ctx: &Context, queue: &mut Vec<QueuedCmd>) {
        let Some(mut modal) = self.state.profile_modal.clone() else {
            return;
        };

        let title = match modal.mode {
            ProfileIoMode::Import => "Import profile.toml",
            ProfileIoMode::Export => "Export profile.toml",
            ProfileIoMode::ExportPs1 => "Export Auditable PowerShell (.ps1)",
        };
        let mut close_modal = false;

        Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(440.0)
            .max_width(440.0)
            .show(ctx, |ui| {
                let prompt = match modal.mode {
                    ProfileIoMode::Import => {
                        "Enter the path to a validated WinDust profile.toml file to load:"
                    }
                    ProfileIoMode::Export => {
                        "Enter the destination path to export your current selection as profile.toml:"
                    }
                    ProfileIoMode::ExportPs1 => {
                        "Enter the destination path to write a plain, auditable PowerShell (.ps1) script for the current plan:"
                    }
                };
                ui.label(RichText::new(prompt).size(12.0).color(TEXT_SECONDARY));
                ui.add_space(6.0);

                ui.add(
                    TextEdit::singleline(&mut modal.path_input)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );

                ui.add_space(10.0);
                theme::hairline_divider(ui);
                ui.add_space(8.0);

                let trimmed = modal.path_input.trim();
                let valid_path = !trimmed.is_empty()
                    && !self.state.is_busy()
                    && (modal.mode != ProfileIoMode::ExportPs1
                        || self.state.current_plan.is_some());

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let action_label = match modal.mode {
                        ProfileIoMode::Import => "Import",
                        ProfileIoMode::Export => "Export",
                        ProfileIoMode::ExportPs1 => "Export .ps1",
                    };
                    if theme::primary_button(ui, action_label, valid_path).clicked() {
                        let path = PathBuf::from(trimmed);
                        match modal.mode {
                            ProfileIoMode::Import => {
                                queue.push(QueuedCmd::new(
                                    "Importing profile...",
                                    WorkerCmd::ImportProfile { path },
                                ));
                            }
                            ProfileIoMode::Export => {
                                let profile = self.state.build_user_profile_file();
                                queue.push(QueuedCmd::new(
                                    "Exporting profile...",
                                    WorkerCmd::ExportProfile { path, profile },
                                ));
                            }
                            ProfileIoMode::ExportPs1 => {
                                if let Some(plan) = self.state.current_plan.clone() {
                                    queue.push(QueuedCmd::new(
                                        "Exporting PowerShell script...",
                                        WorkerCmd::ExportPlanPs1 { path, plan },
                                    ));
                                }
                            }
                        }
                    }

                    if theme::secondary_button(ui, i18n::strings(self.state.lang).action_cancel, true).clicked() {
                        close_modal = true;
                    }
                });
            });

        if close_modal {
            self.state.profile_modal = None;
        } else {
            self.state.profile_modal = Some(modal);
        }
    }
}

impl eframe::App for WinDustGuiApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        // Drain completed worker events. NEVER call request_repaint here.
        self.drain_worker_events();

        // Global Ctrl+K shortcut toggles the Quick Search palette.
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::K)) {
            self.state.toggle_palette();
        }

        let mut queue = Vec::new();

        self.draw_left_rail(ctx, &mut queue);
        self.draw_status_strip(ctx);
        self.draw_top_header(ctx, &mut queue);

        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(BG_BASE)
                    .inner_margin(Margin::symmetric(18, 14)),
            )
            .show(ctx, |ui| match self.state.active_tab {
                NavTab::Optimizations => {
                    views::optimizations::draw(ui, &mut self.state, &mut queue);
                }
                NavTab::AppReplacements => {
                    views::apps::draw(ui, &mut self.state, &mut queue);
                }
                NavTab::PlanApply => {
                    views::plan_apply::draw(ui, &mut self.state, &mut queue);
                }
                NavTab::Doctor => {
                    views::doctor::draw(ui, &mut self.state, &mut queue);
                }
                NavTab::Rollback => {
                    views::rollback::draw(ui, &mut self.state, &mut queue);
                }
                NavTab::Maintenance => {
                    views::maintenance::draw(ui, &mut self.state, &mut queue);
                }
                NavTab::UnattendBuilder => {
                    views::unattend::draw(ui, &mut self.state, &mut queue);
                }
            });

        self.draw_confirm_modal(ctx, &mut queue);
        self.draw_profile_modal(ctx, &mut queue);
        views::palette::draw(ctx, &mut self.state);

        self.dispatch_queued(queue);
    }
}

impl Drop for WinDustGuiApp {
    fn drop(&mut self) {
        self.worker.shutdown();
    }
}
