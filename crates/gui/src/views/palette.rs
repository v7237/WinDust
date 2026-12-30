use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, Frame, Id, Key, Layout, Margin, Order,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Vec2, Window,
};

use crate::present::format_live_state;
use crate::state::{GuiState, PaletteTarget};
use crate::theme::{
    self, ACCENT, ACCENT_BORDER, ACCENT_TINT, BG_ELEVATED, BG_HOVER, BG_SURFACE, BORDER_STRONG,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};

/// Draws the Linear/Zed-style `Ctrl+K` quick-search command palette overlay.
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

    // Handle keyboard navigation before rendering rows so selection feels instant.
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

    // Semi-transparent backdrop scrim; clicking outside closes the palette.
    let screen_rect = ctx.screen_rect();
    Area::new(Id::new("windust_palette_scrim"))
        .order(Order::Middle)
        .fixed_pos(screen_rect.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen_rect.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(140));
            if resp.clicked() {
                state.close_palette();
            }
        });

    if !state.palette.open {
        return;
    }

    let palette_width = (screen_rect.width() - 48.0).clamp(420.0, 620.0);
    let mut jumped_target: Option<PaletteTarget> = None;

    Window::new("Quick Search")
        .id(Id::new("windust_quick_search_palette"))
        .order(Order::Foreground)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 72.0))
        .default_width(palette_width)
        .min_width(palette_width)
        .max_width(palette_width)
        .frame(
            Frame::new()
                .fill(BG_ELEVATED)
                .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(0)),
        )
        .show(ctx, |ui| {
            // Search input header
            Frame::new()
                .fill(BG_SURFACE)
                .corner_radius(CornerRadius {
                    nw: 10,
                    ne: 10,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        theme::draw_search_icon(ui, ACCENT);
                        ui.add_space(4.0);

                        let input_id = Id::new("windust_palette_query_input");
                        let edit = ui.add(
                            TextEdit::singleline(&mut state.palette.query)
                                .id(input_id)
                                .frame(false)
                                .desired_width(ui.available_width() - 46.0)
                                .hint_text(
                                    "Jump to optimization, Tier 1 item, app, or maintenance task...",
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
                            theme::pill_badge(ui, "ESC", Tone::Neutral);
                        });
                    });
                });

            theme::hairline_divider(ui);

            // Results list
            Frame::new()
                .inner_margin(Margin::symmetric(8, 8))
                .show(ui, |ui| {
                    if results.is_empty() {
                        ui.add_space(16.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("No matching optimizations or applications.")
                                    .size(12.5)
                                    .color(TEXT_MUTED),
                            );
                        });
                        ui.add_space(16.0);
                    } else {
                        ScrollArea::vertical()
                            .id_salt("windust_palette_results_scroll")
                            .max_height(340.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (idx, item) in results.iter().enumerate() {
                                    let is_selected = idx == state.palette.selected_index;
                                    let fill = if is_selected { ACCENT_TINT } else { BG_ELEVATED };
                                    let border = if is_selected {
                                        Stroke::new(1.0_f32, ACCENT_BORDER)
                                    } else {
                                        Stroke::NONE
                                    };

                                    let resp = Frame::new()
                                        .fill(fill)
                                        .stroke(border)
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                let kind_tone = match item.target {
                                                    PaletteTarget::Optimization { .. } => {
                                                        if item.badge == "TIER 1" {
                                                            Tone::Warn
                                                        } else {
                                                            Tone::Accent
                                                        }
                                                    }
                                                    PaletteTarget::App { .. } => Tone::Neutral,
                                                    PaletteTarget::Maintenance { .. } => Tone::Ok,
                                                };
                                                theme::pill_badge(ui, &item.badge, kind_tone);

                                                ui.vertical(|ui| {
                                                    ui.label(
                                                        RichText::new(&item.title)
                                                            .size(12.8)
                                                            .color(TEXT_PRIMARY)
                                                            .strong(),
                                                    );
                                                    ui.label(
                                                        RichText::new(&item.subtitle)
                                                            .size(11.0)
                                                            .color(TEXT_SECONDARY),
                                                    );
                                                });

                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| match &item.target {
                                                        PaletteTarget::Optimization {
                                                            id, ..
                                                        } => {
                                                            if let Some(live) =
                                                                state.live_optimization_state(id)
                                                            {
                                                                let (lbl, tone) =
                                                                    format_live_state(live);
                                                                theme::pill_badge(ui, lbl, tone);
                                                            }
                                                            if state.is_optimization_selected(id) {
                                                                theme::pill_badge(
                                                                    ui,
                                                                    "ON",
                                                                    Tone::Accent,
                                                                );
                                                            }
                                                        }
                                                        PaletteTarget::App { id, .. } => {
                                                            if state.is_app_selected(id) {
                                                                theme::pill_badge(
                                                                    ui,
                                                                    "SELECTED",
                                                                    Tone::Accent,
                                                                );
                                                            }
                                                        }
                                                        PaletteTarget::Maintenance { task } => {
                                                            if state.maintenance_running
                                                                == Some(*task)
                                                            {
                                                                theme::pill_badge(
                                                                    ui,
                                                                    "RUNNING",
                                                                    Tone::Accent,
                                                                );
                                                            }
                                                            if task.requires_admin() {
                                                                theme::pill_badge(
                                                                    ui,
                                                                    "ADMIN",
                                                                    Tone::Warn,
                                                                );
                                                            }
                                                        }
                                                    },
                                                );
                                            });
                                        })
                                        .response
                                        .interact(Sense::click());

                                    if resp.hovered() && !is_selected {
                                        ui.painter().rect_stroke(
                                            resp.rect,
                                            CornerRadius::same(6),
                                            Stroke::new(1.0_f32, BG_HOVER),
                                            StrokeKind::Inside,
                                        );
                                    }

                                    if is_selected && (pressed_up || pressed_down) {
                                        resp.scroll_to_me(Some(Align::Center));
                                    }

                                    if resp.clicked() {
                                        jumped_target = Some(item.target.clone());
                                    }
                                    ui.add_space(2.0);
                                }
                            });
                    }
                });

            theme::hairline_divider(ui);

            // Footer legend
            Frame::new()
                .fill(BG_SURFACE)
                .corner_radius(CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 10,
                    se: 10,
                })
                .inner_margin(Margin::symmetric(14, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Up/Down Navigate   |   Enter Jump   |   Esc Close")
                                .monospace()
                                .size(10.5)
                                .color(TEXT_MUTED),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{result_count} match(es)"))
                                    .monospace()
                                    .size(10.5)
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
