use std::path::PathBuf;
use std::sync::Arc;

use egui::{
    Align, CentralPanel, Context, CornerRadius, FontFamily, FontId, Frame, Key, Layout, Margin,
    Pos2, Rect, RichText, ScrollArea, Sense, Stroke, TextEdit, TopBottomPanel, UiBuilder, Vec2,
    Window,
};
use windust_catalog::{Catalog, CatalogTrustState};
use windust_core::{Lang, WinDustPaths, i18n};
use windust_winops::SystemBackend;

use crate::present::{format_system_telemetry_bar, tr};
use crate::state::{GuiState, NavTab, OptSubMode, PendingConfirm, ProfileIoMode};
use crate::theme::{
    self, BG_BASE, BG_HOVER, BG_SURFACE, BORDER_HIGH, BORDER_STRONG, BORDER_SUBTLE,
    CONSOLE_LOG_COMPACT_HEIGHT, CONSOLE_LOG_EXPANDED_HEIGHT, HOTKEY_BAR_HEIGHT, INVERT_BG,
    INVERT_FG, MASTHEAD_ROW1_HEIGHT, MASTHEAD_ROW2_HEIGHT, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, Tone,
};
use crate::views::{self, QueuedCmd};
use crate::worker::{RepaintNotifier, WorkerCmd, WorkerHandle};

/// Native `eframe::App` shell wrapping `GuiState` and the dedicated background `WorkerHandle`.
///
/// Strict 0% idle CPU invariant:
/// - `update()` NEVER calls `ctx.request_repaint()` or `ctx.request_repaint_after(...)`.
/// - No animated spinner or polling timer is used anywhere.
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
        let init_cmd = state.refresh_all_cmd();
        state.log_worker_cmd(&init_cmd);
        state.set_busy("refresh --offline");
        let _ = worker.send(init_cmd);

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
            self.state.log_worker_cmd(&item.cmd);
            self.state.set_busy(item.busy_label);
            if !self.worker.send(item.cmd) {
                self.state.busy_label = None;
                self.state.notice = crate::state::StatusNotice {
                    tone: Tone::Error,
                    message: "Background worker channel is closed.".to_owned(),
                };
                self.state
                    .push_console_log(Tone::Error, "[ERR] Background worker channel is closed.");
                break;
            }
        }
    }

    fn handle_keyboard_shortcuts(&mut self, ctx: &Context, queue: &mut Vec<QueuedCmd>) {
        let modal_open = self.state.pending_confirm.is_some() || self.state.profile_modal.is_some();

        // Global Ctrl+K always toggles Quick Search palette (closing any active modal first).
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::K)) {
            if modal_open {
                self.state.pending_confirm = None;
                self.state.profile_modal = None;
            }
            self.state.toggle_palette();
            return;
        }

        // Escape closes active modal when palette is not open (palette handles its own Esc).
        if !self.state.palette.open && modal_open && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.state.pending_confirm = None;
            self.state.profile_modal = None;
            return;
        }

        if self.state.palette.open || modal_open {
            return;
        }

        // F1..F7 immediately switch top-level console views regardless of text focus.
        let fkey_pressed = ctx.input(|i| {
            let keys = [
                Key::F1,
                Key::F2,
                Key::F3,
                Key::F4,
                Key::F5,
                Key::F6,
                Key::F7,
            ];
            keys.iter().position(|k| i.key_pressed(*k))
        });
        if let Some(idx) = fkey_pressed
            && let Some(tab) = NavTab::from_fkey_index(idx)
        {
            self.state.switch_tab(tab);
            return;
        }

        // Remaining single-key console bindings only fire when no text field has keyboard focus.
        if ctx.wants_keyboard_input() {
            return;
        }

        let (pressed_slash, pressed_r, pressed_up, pressed_down, pressed_space) = ctx.input(|i| {
            let no_mods = !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.alt;
            (
                no_mods && i.key_pressed(Key::Slash),
                no_mods && !i.modifiers.shift && i.key_pressed(Key::R),
                no_mods && i.key_pressed(Key::ArrowUp),
                no_mods && i.key_pressed(Key::ArrowDown),
                no_mods && i.key_pressed(Key::Space),
            )
        });

        if pressed_slash {
            self.state.open_palette();
            return;
        }

        if pressed_r && !self.state.is_busy() {
            self.queue_refresh_for_active_tab(queue);
            return;
        }

        match self.state.active_tab {
            NavTab::Optimizations if self.state.opt_sub_mode == OptSubMode::Tweaks => {
                if pressed_up {
                    self.state.move_opt_focus(-1);
                } else if pressed_down {
                    self.state.move_opt_focus(1);
                } else if pressed_space && self.state.toggle_focused_optimization() {
                    queue.push(QueuedCmd::new(
                        "plan --refresh",
                        self.state.refresh_plan_cmd(),
                    ));
                }
            }
            NavTab::AppReplacements => {
                if pressed_up {
                    self.state.move_app_focus(-1);
                } else if pressed_down {
                    self.state.move_app_focus(1);
                } else if pressed_space && self.state.toggle_focused_app() {
                    queue.push(QueuedCmd::new(
                        "plan --refresh",
                        self.state.refresh_plan_cmd(),
                    ));
                }
            }
            _ => {}
        }
    }

    fn queue_refresh_for_active_tab(&self, queue: &mut Vec<QueuedCmd>) {
        let lang = self.state.lang;
        match self.state.active_tab {
            NavTab::Optimizations => queue.push(QueuedCmd::new(
                tr(lang, "Inspecting live state...", "Inspeccionando estado..."),
                WorkerCmd::RefreshLiveState,
            )),
            NavTab::AppReplacements => queue.push(QueuedCmd::new(
                tr(lang, "Probing apps...", "Analizando apps..."),
                WorkerCmd::ProbeAll,
            )),
            NavTab::PlanApply => queue.push(QueuedCmd::new(
                tr(lang, "Refreshing plan...", "Actualizando plan..."),
                self.state.refresh_plan_cmd(),
            )),
            NavTab::Doctor => queue.push(QueuedCmd::new(
                tr(lang, "Running doctor scan...", "Ejecutando doctor..."),
                WorkerCmd::RefreshDoctor,
            )),
            NavTab::Rollback => queue.push(QueuedCmd::new(
                tr(
                    lang,
                    "Refreshing WAL status...",
                    "Actualizando historial...",
                ),
                WorkerCmd::RefreshStatus,
            )),
            NavTab::Maintenance | NavTab::UnattendBuilder => queue.push(QueuedCmd::new(
                tr(lang, "Refreshing system...", "Actualizando sistema..."),
                self.state.refresh_all_cmd(),
            )),
        }
    }

    fn tab_bar_label(&self, tab: NavTab) -> String {
        let lang = self.state.lang;
        let fkey = tab.fkey_label();
        let name = tab.console_tab_label(lang);
        match tab {
            NavTab::Optimizations => {
                let n = self.state.selected_optimizations.len();
                format!("[{fkey}] {name}({n})")
            }
            NavTab::AppReplacements => {
                let n = self.state.selected_apps.len();
                format!("[{fkey}] {name}({n})")
            }
            NavTab::PlanApply => {
                let n = self.state.planned_step_count();
                format!("[{fkey}] {name}({n})")
            }
            NavTab::Doctor => {
                let drift = self.state.drift_count();
                if drift > 0 {
                    format!("[{fkey}] {name}({drift}!)")
                } else {
                    format!("[{fkey}] {name}")
                }
            }
            NavTab::Rollback => {
                let sessions = self.state.active_session_count();
                if sessions > 0 {
                    format!("[{fkey}] {name}({sessions})")
                } else {
                    format!("[{fkey}] {name}")
                }
            }
            NavTab::Maintenance => {
                if self.state.maintenance_running.is_some() {
                    format!("[{fkey}] {name}*")
                } else {
                    format!("[{fkey}] {name}")
                }
            }
            NavTab::UnattendBuilder => {
                if self.state.unattend.validation_error.is_some() {
                    format!("[{fkey}] {name}!")
                } else {
                    format!("[{fkey}] {name}")
                }
            }
        }
    }

    fn draw_console_masthead(&mut self, ctx: &Context, queue: &mut Vec<QueuedCmd>) {
        let total_height = MASTHEAD_ROW1_HEIGHT + MASTHEAD_ROW2_HEIGHT + 2.0;
        TopBottomPanel::top("windust_console_masthead")
            .exact_height(total_height)
            .frame(
                Frame::new()
                    .fill(BG_BASE)
                    .stroke(Stroke::NONE)
                    .inner_margin(Margin::same(0)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                // Row 1: Logo + Wordmark | Live System Telemetry | [EN|ES] [SYNC] [CTRL+K]
                let lang = self.state.lang;
                let telemetry =
                    format_system_telemetry_bar(&self.state.system, &self.state.catalog_trust);

                let (row1_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), MASTHEAD_ROW1_HEIGHT),
                    Sense::hover(),
                );
                if ui.is_rect_visible(row1_rect) {
                    let p = ui.painter();
                    p.rect_filled(row1_rect, CornerRadius::ZERO, BG_SURFACE);
                    p.line_segment(
                        [
                            Pos2::new(row1_rect.left(), row1_rect.bottom() - 0.5),
                            Pos2::new(row1_rect.right(), row1_rect.bottom() - 0.5),
                        ],
                        Stroke::new(1.0_f32, BORDER_SUBTLE),
                    );
                }

                let row1_inner = row1_rect.shrink2(Vec2::new(8.0, 2.0));
                ui.allocate_new_ui(
                    UiBuilder::new()
                        .max_rect(row1_inner)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        theme::draw_windust_logo(ui, 18.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(concat!("WINDUST // v", env!("CARGO_PKG_VERSION")))
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(TEXT_BRIGHT)
                                    .strong(),
                            )
                            .extend(),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new("|")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(BORDER_STRONG),
                            )
                            .extend(),
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if theme::console_button(ui, "CTRL+K", false, true).clicked() {
                                self.state.open_palette();
                            }
                            if theme::console_button(ui, "SYNC", false, !self.state.is_busy())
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
                            if let Some(pick_es) =
                                theme::segmented_lang_selector(ui, lang == Lang::Es)
                            {
                                self.state
                                    .set_lang(if pick_es { Lang::Es } else { Lang::En });
                            }

                            let avail = ui.available_width().max(16.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(avail, row1_inner.height()),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&telemetry)
                                                .font(FontId::new(10.0, FontFamily::Monospace))
                                                .color(TEXT_SECONDARY),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                        });
                    },
                );

                // Row 2: Full-width Horizontal Function-Key Tab Bar ([F1]..[F7])
                let (row2_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), MASTHEAD_ROW2_HEIGHT + 2.0),
                    Sense::hover(),
                );
                if ui.is_rect_visible(row2_rect) {
                    let p = ui.painter();
                    p.rect_filled(row2_rect, CornerRadius::ZERO, BG_BASE);
                    p.line_segment(
                        [
                            Pos2::new(row2_rect.left(), row2_rect.bottom() - 0.5),
                            Pos2::new(row2_rect.right(), row2_rect.bottom() - 0.5),
                        ],
                        Stroke::new(1.0_f32, BORDER_STRONG),
                    );
                }

                let tabs = NavTab::ALL;
                let labels: Vec<String> = tabs.iter().map(|&t| self.tab_bar_label(t)).collect();
                let total_weight: f32 = labels.iter().map(|l| (l.len() as f32) + 2.5).sum();
                let bar_w = row2_rect.width().max(1.0);
                let mut cursor_x = row2_rect.left();
                let tab_h = MASTHEAD_ROW2_HEIGHT + 1.0;

                for (idx, (&tab, label)) in tabs.iter().zip(labels.iter()).enumerate() {
                    let w = if idx + 1 == tabs.len() {
                        (row2_rect.right() - cursor_x).max(1.0)
                    } else {
                        bar_w * (((label.len() as f32) + 2.5) / total_weight)
                    };
                    let tab_rect = Rect::from_min_size(
                        Pos2::new(cursor_x, row2_rect.top()),
                        Vec2::new(w, tab_h),
                    );
                    cursor_x += w;

                    let id = ui.make_persistent_id(("console_tab", idx));
                    let resp = ui.interact(tab_rect, id, Sense::click());
                    let active = self.state.active_tab == tab;
                    let hovered = resp.hovered();

                    if ui.is_rect_visible(tab_rect) {
                        let p = ui.painter();
                        let (fill, fg) = if active {
                            (INVERT_BG, INVERT_FG)
                        } else if hovered {
                            (BG_HOVER, TEXT_BRIGHT)
                        } else {
                            (BG_BASE, TEXT_SECONDARY)
                        };
                        p.rect_filled(tab_rect, CornerRadius::ZERO, fill);
                        if idx > 0 {
                            p.line_segment(
                                [tab_rect.left_top(), tab_rect.left_bottom()],
                                Stroke::new(1.0_f32, BORDER_SUBTLE),
                            );
                        }
                        let font_size = if bar_w < 840.0 { 9.5 } else { 10.5 };
                        p.text(
                            tab_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            label,
                            FontId::new(font_size, FontFamily::Monospace),
                            fg,
                        );
                    }

                    if resp.clicked() {
                        self.state.switch_tab(tab);
                    }
                }
            });
    }

    fn draw_console_footer(&mut self, ctx: &Context) {
        let log_height = if self.state.console_log_expanded {
            CONSOLE_LOG_EXPANDED_HEIGHT
        } else {
            CONSOLE_LOG_COMPACT_HEIGHT
        };
        let total_height = log_height + HOTKEY_BAR_HEIGHT + 2.0;

        TopBottomPanel::bottom("windust_console_footer")
            .exact_height(total_height)
            .frame(
                Frame::new()
                    .fill(BG_BASE)
                    .stroke(Stroke::NONE)
                    .inner_margin(Margin::same(0)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                // Top 1px separator separating central view from console output pane
                let (top_rule, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                ui.painter().line_segment(
                    [
                        Pos2::new(top_rule.left(), top_rule.center().y),
                        Pos2::new(top_rule.right(), top_rule.center().y),
                    ],
                    Stroke::new(1.0_f32, BORDER_STRONG),
                );

                // Console output header strip (`-- CONSOLE OUTPUT --` + expand toggle)
                let (hdr_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
                if ui.is_rect_visible(hdr_rect) {
                    let p = ui.painter();
                    p.rect_filled(hdr_rect, CornerRadius::ZERO, BG_SURFACE);
                    p.line_segment(
                        [
                            Pos2::new(hdr_rect.left(), hdr_rect.bottom() - 0.5),
                            Pos2::new(hdr_rect.right(), hdr_rect.bottom() - 0.5),
                        ],
                        Stroke::new(1.0_f32, BORDER_SUBTLE),
                    );
                }

                let hdr_inner = hdr_rect.shrink2(Vec2::new(8.0, 1.0));
                ui.allocate_new_ui(
                    UiBuilder::new()
                        .max_rect(hdr_inner)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add(
                            egui::Label::new(
                                RichText::new("-- CONSOLE OUTPUT --")
                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                    .color(TEXT_SECONDARY)
                                    .strong(),
                            )
                            .extend(),
                        );
                        if let Some(busy) = &self.state.busy_label {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("[RUNNING: {busy}]"))
                                        .font(FontId::new(9.5, FontFamily::Monospace))
                                        .color(TEXT_BRIGHT)
                                        .strong(),
                                )
                                .truncate(),
                            );
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let toggle_lbl = if self.state.console_log_expanded {
                                "COMPACT"
                            } else {
                                "EXPAND"
                            };
                            if theme::micro_button(ui, toggle_lbl, false, true).clicked() {
                                self.state.toggle_console_log_expanded();
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "[{} LINES]",
                                        self.state.console_log.len()
                                    ))
                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                    .color(TEXT_MUTED),
                                )
                                .extend(),
                            );
                        });
                    },
                );

                // Scrollable stdout log viewport (3 lines compact, ~8 lines expanded)
                let scroll_h = (log_height - 18.0).max(36.0);
                Frame::new()
                    .fill(BG_BASE)
                    .inner_margin(Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ScrollArea::vertical()
                            .id_salt("windust_console_output_scroll")
                            .min_scrolled_height(scroll_h - 4.0)
                            .max_height(scroll_h - 4.0)
                            .auto_shrink([false, false])
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                for entry in &self.state.console_log {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!("> [{}]", entry.timestamp))
                                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                                    .color(TEXT_MUTED),
                                            )
                                            .extend(),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&entry.text)
                                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                                    .color(entry.tone.fg()),
                                            )
                                            .truncate(),
                                        );
                                    });
                                }
                            });
                    });

                // Classic 1-line DOS/TUI Hotkey Footer Bar
                let (hotkey_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), HOTKEY_BAR_HEIGHT + 1.0),
                    Sense::hover(),
                );
                if ui.is_rect_visible(hotkey_rect) {
                    let p = ui.painter();
                    p.rect_filled(hotkey_rect, CornerRadius::ZERO, BG_SURFACE);
                    p.line_segment(
                        [
                            Pos2::new(hotkey_rect.left(), hotkey_rect.top() + 0.5),
                            Pos2::new(hotkey_rect.right(), hotkey_rect.top() + 0.5),
                        ],
                        Stroke::new(1.0_f32, BORDER_STRONG),
                    );
                }

                let hotkey_inner = hotkey_rect.shrink2(Vec2::new(8.0, 2.0));
                ui.allocate_new_ui(
                    UiBuilder::new()
                        .max_rect(hotkey_inner)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let renderer_upper = self.state.renderer_label.to_ascii_uppercase();
                            theme::console_tag(ui, &renderer_upper, Tone::Neutral, false);
                            if self.state.is_busy() {
                                theme::console_tag(ui, "BUSY", Tone::Accent, false);
                            } else {
                                theme::console_tag(ui, "IDLE", Tone::Ok, false);
                            }

                            let avail = ui.available_width().max(24.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(avail, hotkey_inner.height()),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                "[F1-F7] VIEWS  [UP/DN] SELECT  [SPACE] TOGGLE  [CTRL+K] SEARCH  [R] REFRESH  [ESC] CLOSE",
                                            )
                                            .font(FontId::new(9.5, FontFamily::Monospace))
                                            .color(TEXT_SECONDARY),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                        });
                    },
                );
            });
    }

    fn draw_confirm_modal(&mut self, ctx: &Context, queue: &mut Vec<QueuedCmd>) {
        let Some(confirm) = self.state.pending_confirm.clone() else {
            return;
        };

        let mut close_modal = false;

        Window::new("[ CONFIRM OPERATION ]")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(450.0)
            .max_width(450.0)
            .frame(
                Frame::new()
                    .fill(BG_BASE)
                    .stroke(Stroke::new(1.5_f32, BORDER_HIGH))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(12, 10)),
            )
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
                                "Apply profile '{profile_name}' ({step_count} step(s)) to this Windows host?"
                            ))
                            .font(FontId::new(12.0, FontFamily::Monospace))
                            .color(TEXT_BRIGHT)
                            .strong(),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Portable GitHub assets are prefetched and SHA-256 verified before the first OS mutation. Every step is recorded atomically for LIFO rollback.",
                            )
                            .font(FontId::new(10.5, FontFamily::Monospace))
                            .color(TEXT_SECONDARY),
                        );
                        if *has_tier1_steps {
                            ui.add_space(6.0);
                            let t1_resp = theme::banner_frame(Tone::Warn).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    theme::console_tag(ui, "TIER 1 OPT-IN", Tone::Warn, false);
                                    ui.label(
                                        RichText::new("Reinforced Tier 1 confirmation required")
                                            .font(FontId::new(10.5, FontFamily::Monospace))
                                            .color(TEXT_BRIGHT)
                                            .strong(),
                                    );
                                });
                                ui.add_space(3.0);
                                for warning in tier1_warnings {
                                    ui.label(
                                        RichText::new(format!("  - {warning}"))
                                            .font(FontId::new(10.0, FontFamily::Monospace))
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
                            ui.add_space(6.0);
                            let ov_resp = theme::banner_frame(Tone::Warn).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    theme::console_tag(ui, "CUSTOM OVERRIDE", Tone::Warn, false);
                                    ui.label(
                                        RichText::new(format!(
                                            "{} user-customized setting(s) (saved in WAL)",
                                            custom_overrides.len()
                                        ))
                                        .font(FontId::new(10.5, FontFamily::Monospace))
                                        .color(TEXT_BRIGHT)
                                        .strong(),
                                    );
                                });
                                ui.add_space(3.0);
                                for id in custom_overrides.iter().take(5) {
                                    ui.label(
                                        RichText::new(format!("  - {id}"))
                                            .font(FontId::new(10.0, FontFamily::Monospace))
                                            .color(TEXT_PRIMARY),
                                    );
                                }
                                if custom_overrides.len() > 5 {
                                    ui.label(
                                        RichText::new(format!(
                                            "  + {} more",
                                            custom_overrides.len() - 5
                                        ))
                                        .font(FontId::new(10.0, FontFamily::Monospace))
                                        .color(TEXT_MUTED),
                                    );
                                }
                            });
                            theme::paint_double_border_if_alert(
                                ui,
                                ov_resp.response.rect,
                                Tone::Warn,
                            );
                        }
                        if *requires_admin {
                            ui.add_space(5.0);
                            theme::console_tag(ui, "REQUIRES ADMINISTRATOR", Tone::Warn, false);
                        }
                    }
                    PendingConfirm::RepairDrift {
                        drift_count,
                        requires_admin,
                    } => {
                        ui.label(
                            RichText::new(format!("Repair {drift_count} detected drift item(s)?"))
                                .font(FontId::new(12.0, FontFamily::Monospace))
                                .color(TEXT_BRIGHT)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Creates a linked Repair journal session under the latest active Apply session.",
                            )
                            .font(FontId::new(10.5, FontFamily::Monospace))
                            .color(TEXT_SECONDARY),
                        );
                        if *requires_admin {
                            ui.add_space(5.0);
                            theme::console_tag(ui, "REQUIRES ADMINISTRATOR", Tone::Warn, false);
                        }
                    }
                    PendingConfirm::Rollback { description, .. } => {
                        ui.label(
                            RichText::new("Execute transactional LIFO rollback?")
                                .font(FontId::new(12.0, FontFamily::Monospace))
                                .color(TEXT_BRIGHT)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(description)
                                .font(FontId::new(10.5, FontFamily::Monospace))
                                .color(TEXT_SECONDARY),
                        );
                    }
                }

                ui.add_space(8.0);
                theme::console_separator(ui);
                ui.add_space(6.0);

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let confirm_clicked = match &confirm {
                        PendingConfirm::Rollback { .. } => {
                            theme::console_danger_button(
                                ui,
                                "CONFIRM ROLLBACK",
                                !self.state.is_busy(),
                            )
                            .clicked()
                        }
                        PendingConfirm::ApplyPlan {
                            has_tier1_steps, ..
                        } => {
                            let label = if *has_tier1_steps {
                                "CONFIRM TIER 1 APPLY"
                            } else {
                                "CONFIRM APPLY"
                            };
                            theme::console_button(ui, label, true, !self.state.is_busy()).clicked()
                        }
                        PendingConfirm::RepairDrift { .. } => {
                            theme::console_button(ui, "CONFIRM REPAIR", true, !self.state.is_busy())
                                .clicked()
                        }
                    };

                    if confirm_clicked {
                        match &confirm {
                            PendingConfirm::ApplyPlan { .. } => {
                                if let Some(plan) = self.state.current_plan.clone() {
                                    let opts = self.state.apply_options(false);
                                    queue.push(QueuedCmd::new(
                                        "apply --commit",
                                        WorkerCmd::Apply { plan, opts },
                                    ));
                                }
                            }
                            PendingConfirm::RepairDrift { .. } => {
                                queue.push(QueuedCmd::new(
                                    "doctor --fix",
                                    WorkerCmd::DoctorFix { dry_run: false },
                                ));
                            }
                            PendingConfirm::Rollback { target, .. } => {
                                queue.push(QueuedCmd::new(
                                    "rollback --commit",
                                    WorkerCmd::Rollback {
                                        target: target.clone(),
                                        dry_run: false,
                                    },
                                ));
                            }
                        }
                        close_modal = true;
                    }

                    if theme::console_button(
                        ui,
                        i18n::strings(self.state.lang).action_cancel,
                        false,
                        true,
                    )
                    .clicked()
                    {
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
            ProfileIoMode::Import => "[ IMPORT PROFILE.TOML ]",
            ProfileIoMode::Export => "[ EXPORT PROFILE.TOML ]",
            ProfileIoMode::ExportPs1 => "[ EXPORT AUDITABLE POWERSHELL (.PS1) ]",
        };
        let mut close_modal = false;

        Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(460.0)
            .max_width(460.0)
            .frame(
                Frame::new()
                    .fill(BG_BASE)
                    .stroke(Stroke::new(1.5_f32, BORDER_HIGH))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(12, 10)),
            )
            .show(ctx, |ui| {
                let prompt = match modal.mode {
                    ProfileIoMode::Import => {
                        "Path to a validated WinDust profile.toml file to load:"
                    }
                    ProfileIoMode::Export => {
                        "Destination path to export your current selection as profile.toml:"
                    }
                    ProfileIoMode::ExportPs1 => {
                        "Destination path for plain, auditable PowerShell (.ps1) plan export:"
                    }
                };
                ui.label(
                    RichText::new(prompt)
                        .font(FontId::new(11.0, FontFamily::Monospace))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(6.0);

                ui.add(
                    TextEdit::singleline(&mut modal.path_input)
                        .desired_width(f32::INFINITY)
                        .font(FontId::new(11.0, FontFamily::Monospace)),
                );

                ui.add_space(8.0);
                theme::console_separator(ui);
                ui.add_space(6.0);

                let trimmed = modal.path_input.trim();
                let valid_path = !trimmed.is_empty()
                    && !self.state.is_busy()
                    && (modal.mode != ProfileIoMode::ExportPs1
                        || self.state.current_plan.is_some());

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let action_label = match modal.mode {
                        ProfileIoMode::Import => "IMPORT",
                        ProfileIoMode::Export => "EXPORT",
                        ProfileIoMode::ExportPs1 => "EXPORT .PS1",
                    };
                    if theme::console_button(ui, action_label, true, valid_path).clicked() {
                        let path = PathBuf::from(trimmed);
                        match modal.mode {
                            ProfileIoMode::Import => {
                                queue.push(QueuedCmd::new(
                                    "profile --import",
                                    WorkerCmd::ImportProfile { path },
                                ));
                            }
                            ProfileIoMode::Export => {
                                let profile = self.state.build_user_profile_file();
                                queue.push(QueuedCmd::new(
                                    "profile --export",
                                    WorkerCmd::ExportProfile { path, profile },
                                ));
                            }
                            ProfileIoMode::ExportPs1 => {
                                if let Some(plan) = self.state.current_plan.clone() {
                                    queue.push(QueuedCmd::new(
                                        "plan --export-ps1",
                                        WorkerCmd::ExportPlanPs1 { path, plan },
                                    ));
                                }
                            }
                        }
                    }

                    if theme::console_button(
                        ui,
                        i18n::strings(self.state.lang).action_cancel,
                        false,
                        true,
                    )
                    .clicked()
                    {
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

        let mut queue = Vec::new();
        self.handle_keyboard_shortcuts(ctx, &mut queue);

        self.draw_console_masthead(ctx, &mut queue);
        self.draw_console_footer(ctx);

        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(BG_BASE)
                    .stroke(Stroke::NONE)
                    .inner_margin(Margin::symmetric(8, 6)),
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
