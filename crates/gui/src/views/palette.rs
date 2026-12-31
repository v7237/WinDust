use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, FontFamily, FontId, Frame, Id, Key,
    Layout, Margin, Order, RichText, ScrollArea, Sense, Stroke, TextEdit, Vec2, Window,
};

use crate::present::format_live_state;
use crate::state::{GuiState, PaletteTarget};
use crate::theme::{
    self, BG_BASE, BG_SURFACE, BORDER_HIGH, TEXT_BRIGHT, TEXT_MUTED, TEXT_SECONDARY, Tone,
};

/// Draws the terminal-style `Ctrl+K` / `/` quick-search command palette overlay.
///
/// Strict 0% idle CPU invariant: zero `request_repaint` or animated spinners.
pub fn draw(ctx: &Context, state: &mut GuiState) {
    if !state.palette.open {
        return;
    }

    let results = state.quick_search_results();
    let result_count = results.len();
    if result_count == 0 {
        state.palette.selected_index = 0;
    } else if state.palette.selected_index >= result_count {
        state.palette.selected_index = result_count - 1;
    }

    // Handle keyboard navigation before rendering rows so cursor movement is instant.
    let (pressed_esc, pressed_up, pressed_down, pressed_enter) = ctx.input(|i| {
        (
            i.key_pressed(Key::Escape),
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::Enter),
        )
    });

    if pressed_esc {
        state.close_palette();
        return;
    }
    if pressed_down {
        state.palette_move_selection(1, result_count);
    }
    if pressed_up {
        state.palette_move_selection(-1, result_count);
    }
    if pressed_enter && let Some(selected) = results.get(state.palette.selected_index) {
        let target = selected.target.clone();
        state.jump_to_palette_target(&target);
        return;
    }

    // Monochrome backdrop scrim; clicking outside closes the palette.
    let screen_rect = ctx.screen_rect();
    Area::new(Id::new("windust_palette_scrim"))
        .order(Order::Middle)
        .fixed_pos(screen_rect.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen_rect.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(165));
            if resp.clicked() {
                state.close_palette();
            }
        });

    if !state.palette.open {
        return;
    }

    let palette_width = (screen_rect.width() - 48.0).clamp(440.0, 660.0);
    let mut jumped_target: Option<PaletteTarget> = None;

    Window::new("Command Palette")
        .id(Id::new("windust_quick_search_palette"))
        .order(Order::Foreground)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 56.0))
        .default_width(palette_width)
        .min_width(palette_width)
        .max_width(palette_width)
        .frame(
            Frame::new()
                .fill(BG_BASE)
                .stroke(Stroke::new(1.5_f32, BORDER_HIGH))
                .corner_radius(CornerRadius::ZERO)
                .inner_margin(Margin::same(0)),
        )
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;

            // Terminal prompt input header (`> / search...`)
            Frame::new()
                .fill(BG_SURFACE)
                .corner_radius(CornerRadius::ZERO)
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add(
                            egui::Label::new(
                                RichText::new("> /")
                                    .font(FontId::new(12.0, FontFamily::Monospace))
                                    .color(TEXT_BRIGHT)
                                    .strong(),
                            )
                            .extend(),
                        );

                        let input_id = Id::new("windust_palette_query_input");
                        let edit = ui.add(
                            TextEdit::singleline(&mut state.palette.query)
                                .id(input_id)
                                .frame(false)
                                .font(FontId::new(12.0, FontFamily::Monospace))
                                .desired_width((ui.available_width() - 48.0).max(100.0))
                                .hint_text(
                                    "search optimization, tier 1, app, or maintenance task...",
                                ),
                        );
                        if state.palette.needs_focus {
                            edit.request_focus();
                            state.palette.needs_focus = false;
                        }
                        if edit.changed() {
                            state.palette.selected_index = 0;
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            theme::console_tag(ui, "ESC", Tone::Neutral, false);
                        });
                    });
                });

            theme::console_separator(ui);

            // Dense 1-line terminal results table
            Frame::new()
                .fill(BG_BASE)
                .inner_margin(Margin::symmetric(4, 4))
                .show(ui, |ui| {
                    if results.is_empty() {
                        ui.add_space(12.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("-- NO MATCHING OPTIMIZATIONS, APPS, OR TASKS --")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(TEXT_MUTED),
                            );
                        });
                        ui.add_space(12.0);
                    } else {
                        ScrollArea::vertical()
                            .id_salt("windust_palette_results_scroll")
                            .max_height(330.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                for (idx, item) in results.iter().enumerate() {
                                    let is_selected = idx == state.palette.selected_index;
                                    let resp = theme::console_row_frame(
                                        ui,
                                        is_selected,
                                        false,
                                        |ui, fg, dim_fg| {
                                            let cursor = if is_selected { ">" } else { " " };
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(cursor)
                                                        .font(FontId::new(
                                                            10.5,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(fg)
                                                        .strong(),
                                                )
                                                .extend(),
                                            );

                                            let kind_tone = match item.target {
                                                PaletteTarget::Optimization { .. } => {
                                                    if item.badge == "TIER 1" {
                                                        Tone::Warn
                                                    } else {
                                                        Tone::Ok
                                                    }
                                                }
                                                PaletteTarget::App { .. } => Tone::Neutral,
                                                PaletteTarget::Maintenance { .. } => Tone::Ok,
                                            };
                                            theme::console_tag(
                                                ui,
                                                &item.badge,
                                                kind_tone,
                                                is_selected,
                                            );

                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&item.title)
                                                        .font(FontId::new(
                                                            11.0,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(fg)
                                                        .strong(),
                                                )
                                                .truncate(),
                                            );

                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!("| {}", item.id))
                                                        .font(FontId::new(
                                                            10.0,
                                                            FontFamily::Monospace,
                                                        ))
                                                        .color(dim_fg),
                                                )
                                                .truncate(),
                                            );

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| match &item.target {
                                                    PaletteTarget::Optimization { id, .. } => {
                                                        if let Some(live) =
                                                            state.live_optimization_state(id)
                                                        {
                                                            let (lbl, tone) =
                                                                format_live_state(live);
                                                            theme::console_tag(
                                                                ui,
                                                                lbl,
                                                                tone,
                                                                is_selected,
                                                            );
                                                        }
                                                        if state.is_optimization_selected(id) {
                                                            theme::console_tag(
                                                                ui,
                                                                "ON",
                                                                Tone::Accent,
                                                                is_selected,
                                                            );
                                                        }
                                                    }
                                                    PaletteTarget::App { id, .. } => {
                                                        if state.is_app_selected(id) {
                                                            theme::console_tag(
                                                                ui,
                                                                "SEL",
                                                                Tone::Accent,
                                                                is_selected,
                                                            );
                                                        }
                                                    }
                                                    PaletteTarget::Maintenance { task } => {
                                                        if state.maintenance_running == Some(*task)
                                                        {
                                                            theme::console_tag(
                                                                ui,
                                                                "RUN",
                                                                Tone::Accent,
                                                                is_selected,
                                                            );
                                                        }
                                                        if task.requires_admin() {
                                                            theme::console_tag(
                                                                ui,
                                                                "ADMIN",
                                                                Tone::Warn,
                                                                is_selected,
                                                            );
                                                        }
                                                    }
                                                },
                                            );
                                        },
                                    );

                                    if is_selected && (pressed_up || pressed_down) {
                                        resp.scroll_to_me(Some(Align::Center));
                                    }
                                    if resp.clicked() {
                                        jumped_target = Some(item.target.clone());
                                    }
                                }
                            });
                    }
                });

            theme::console_separator(ui);

            // Terminal footer legend
            Frame::new()
                .fill(BG_SURFACE)
                .corner_radius(CornerRadius::ZERO)
                .inner_margin(Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("[UP/DN] NAVIGATE   [ENTER] JUMP   [ESC] CLOSE")
                                .font(FontId::new(9.5, FontFamily::Monospace))
                                .color(TEXT_SECONDARY),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("[{result_count} MATCH(ES)]"))
                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                });
        });

    if let Some(target) = jumped_target {
        state.jump_to_palette_target(&target);
    }
}
