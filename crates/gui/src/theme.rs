use std::fs;
use std::path::Path;
use std::sync::Arc;

use egui::{
    Align, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame,
    Layout, Margin, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Style,
    TextStyle, Ui, Vec2, Visuals,
};
use windust_winops::OptimizationCategory;

// Deep layered Zed / Linear / Raycast dark palette.
pub const BG_BASE: Color32 = Color32::from_rgb(0x0B, 0x0D, 0x12);
pub const BG_SURFACE: Color32 = Color32::from_rgb(0x11, 0x14, 0x1B);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(0x16, 0x1A, 0x23);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x1D, 0x22, 0x2E);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x25, 0x2C, 0x3B);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x36, 0x40, 0x56);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xEA, 0xED, 0xF5);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0x93, 0x9C, 0xAE);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x61, 0x6A, 0x7B);

pub const ACCENT: Color32 = Color32::from_rgb(0x5E, 0x81, 0xF4);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x74, 0x94, 0xFA);
pub const ACCENT_FILL: Color32 = Color32::from_rgba_premultiplied(14, 19, 35, 255);
// Premultiplied equivalent of rgba(94, 129, 244, 0.14) for active pills/selections.
pub const ACCENT_TINT: Color32 = Color32::from_rgba_premultiplied(13, 18, 34, 36);
pub const ACCENT_BORDER: Color32 = Color32::from_rgb(0x3B, 0x53, 0x9C);

pub const GOLD: Color32 = Color32::from_rgb(0xE6, 0xB4, 0x4C);

pub const STATUS_OK: Color32 = Color32::from_rgb(0x3F, 0xB9, 0x7A);
pub const STATUS_OK_BG: Color32 = Color32::from_rgb(0x11, 0x26, 0x1D);
pub const STATUS_OK_BORDER: Color32 = Color32::from_rgb(0x21, 0x54, 0x3A);

pub const STATUS_WARN: Color32 = Color32::from_rgb(0xDF, 0xA0, 0x3A);
pub const STATUS_WARN_BG: Color32 = Color32::from_rgb(0x29, 0x20, 0x12);
pub const STATUS_WARN_BORDER: Color32 = Color32::from_rgb(0x61, 0x46, 0x1C);

pub const STATUS_ERR: Color32 = Color32::from_rgb(0xE5, 0x60, 0x60);
pub const STATUS_ERR_BG: Color32 = Color32::from_rgb(0x2C, 0x15, 0x18);
pub const STATUS_ERR_BORDER: Color32 = Color32::from_rgb(0x69, 0x29, 0x2E);

pub const RAIL_WIDTH: f32 = 224.0;
pub const HEADER_HEIGHT: f32 = 64.0;
pub const STATUS_STRIP_HEIGHT: f32 = 30.0;

/// Semantic tone for badges, dots, metric tiles, and alert banners.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Ok,
    Warn,
    Error,
}

impl Tone {
    #[must_use]
    pub const fn fg(self) -> Color32 {
        match self {
            Self::Neutral => TEXT_SECONDARY,
            Self::Accent => ACCENT,
            Self::Ok => STATUS_OK,
            Self::Warn => STATUS_WARN,
            Self::Error => STATUS_ERR,
        }
    }

    #[must_use]
    pub const fn bg(self) -> Color32 {
        match self {
            Self::Neutral => BG_ELEVATED,
            Self::Accent => ACCENT_TINT,
            Self::Ok => STATUS_OK_BG,
            Self::Warn => STATUS_WARN_BG,
            Self::Error => STATUS_ERR_BG,
        }
    }

    #[must_use]
    pub const fn border(self) -> Color32 {
        match self {
            Self::Neutral => BORDER_SUBTLE,
            Self::Accent => ACCENT_BORDER,
            Self::Ok => STATUS_OK_BORDER,
            Self::Warn => STATUS_WARN_BORDER,
            Self::Error => STATUS_ERR_BORDER,
        }
    }
}

/// Monochrome geometric sidebar icons painted directly via `egui::Painter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavIcon {
    Optimizations,
    AppReplacements,
    PlanApply,
    Doctor,
    Rollback,
    Maintenance,
    UnattendBuilder,
}

/// Loads native Windows Segoe UI and Consolas fonts when present, falling back to egui defaults.
pub fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut changed = false;

    let segoe_path = Path::new(r"C:\Windows\Fonts\segoeui.ttf");
    if let Ok(bytes) = fs::read(segoe_path) {
        fonts
            .font_data
            .insert("segoe_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.insert(0, "segoe_ui".to_owned());
        }
        changed = true;
    }

    let consola_path = Path::new(r"C:\Windows\Fonts\consola.ttf");
    if let Ok(bytes) = fs::read(consola_path) {
        fonts
            .font_data
            .insert("consolas".to_owned(), Arc::new(FontData::from_owned(bytes)));
        if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
            family.insert(0, "consolas".to_owned());
        }
        changed = true;
    }

    if changed {
        ctx.set_fonts(fonts);
    }
}

/// Applies the native fonts and layered Zed/Linear dark visual theme once during startup.
pub fn apply_dark_theme(ctx: &egui::Context) {
    configure_fonts(ctx);

    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_BASE;
    visuals.window_fill = BG_ELEVATED;
    visuals.extreme_bg_color = BG_BASE;
    visuals.faint_bg_color = BG_SURFACE;
    visuals.code_bg_color = BG_SURFACE;
    visuals.hyperlink_color = ACCENT;
    visuals.warn_fg_color = STATUS_WARN;
    visuals.error_fg_color = STATUS_ERR;

    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(140),
    };

    visuals.selection.bg_fill = ACCENT_TINT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);

    visuals.widgets.noninteractive.bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.weak_bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.weak_bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = ACCENT_FILL;
    visuals.widgets.active.weak_bg_fill = ACCENT_FILL;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = BG_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);

    let mut style = Style {
        visuals,
        ..Style::default()
    };

    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.indent = 16.0;
    style.spacing.scroll.bar_width = 6.0;

    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(16.0, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(13.0, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(12.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(11.5, FontFamily::Monospace),
    );

    ctx.set_style(style);
}

/// Elevated dark card container with crisp `1px` border.
pub fn card_frame() -> Frame {
    Frame::new()
        .fill(BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(14, 11))
}

/// Selectable card frame with subtle accent highlight when active or palette-targeted.
pub fn selectable_card_frame(selected: bool) -> Frame {
    highlighted_selectable_card_frame(selected, false)
}

/// Selectable card frame with a crisp accent border when targeted by `Ctrl+K` quick search.
pub fn highlighted_selectable_card_frame(selected: bool, highlighted: bool) -> Frame {
    let fill = if highlighted || selected {
        BG_HOVER
    } else {
        BG_ELEVATED
    };
    let stroke = if highlighted {
        Stroke::new(1.5_f32, ACCENT)
    } else if selected {
        Stroke::new(1.0_f32, ACCENT_BORDER)
    } else {
        Stroke::new(1.0_f32, BORDER_SUBTLE)
    };
    Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(12, 10))
}

/// Compact row container inside cards and accordions.
pub fn row_frame(selected: bool) -> Frame {
    highlighted_row_frame(selected, false)
}

/// Compact row container with a crisp accent border when targeted by `Ctrl+K` quick search.
pub fn highlighted_row_frame(selected: bool, highlighted: bool) -> Frame {
    let fill = if highlighted || selected {
        BG_HOVER
    } else {
        BG_SURFACE
    };
    let stroke = if highlighted {
        Stroke::new(1.5_f32, ACCENT)
    } else if selected {
        Stroke::new(1.0_f32, ACCENT_BORDER)
    } else {
        Stroke::new(1.0_f32, BORDER_SUBTLE)
    };
    Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(11, 8))
}

/// Alert / summary banner tinted by semantic tone.
pub fn banner_frame(tone: Tone) -> Frame {
    Frame::new()
        .fill(tone.bg())
        .stroke(Stroke::new(1.0_f32, tone.border()))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(14, 10))
}

/// Clean monospace pill badge (zero emojis, always single-line).
pub fn pill_badge(ui: &mut Ui, label: &str, tone: Tone) {
    Frame::new()
        .fill(tone.bg())
        .stroke(Stroke::new(1.0_f32, tone.border()))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(label)
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(tone.fg()),
                )
                .extend(),
            );
        });
}

/// Compact metric tile used in top summary strips and preflight dashboards.
pub fn metric_tile(ui: &mut Ui, label: &str, value: &str, tone: Tone) {
    Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(label)
                        .font(FontId::new(10.0, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                );
                ui.label(
                    RichText::new(value)
                        .font(FontId::new(13.5, FontFamily::Proportional))
                        .color(if tone == Tone::Neutral {
                            TEXT_PRIMARY
                        } else {
                            tone.fg()
                        })
                        .strong(),
                );
            });
        });
}

/// Modern pill toggle switch (static instant transition — zero idle animation or repaint).
pub fn toggle_switch(ui: &mut Ui, on: &mut bool, enabled: bool) -> Response {
    let desired_size = Vec2::new(34.0, 18.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut response) = ui.allocate_exact_size(desired_size, sense);

    if enabled && response.clicked() {
        *on = !*on;
        response.mark_changed();
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let radius = rect.height() * 0.5;
        let corner = CornerRadius::same(radius.round() as u8);

        let track_fill = if !enabled {
            BG_SURFACE
        } else if *on {
            if response.hovered() {
                ACCENT_HOVER
            } else {
                ACCENT
            }
        } else if response.hovered() {
            BG_HOVER
        } else {
            BG_SURFACE
        };

        let track_border = if !enabled {
            BORDER_SUBTLE
        } else if *on {
            ACCENT_HOVER
        } else if response.hovered() {
            BORDER_STRONG
        } else {
            BORDER_SUBTLE
        };

        painter.rect_filled(rect, corner, track_fill);
        painter.rect_stroke(
            rect,
            corner,
            Stroke::new(1.0_f32, track_border),
            StrokeKind::Inside,
        );

        let thumb_radius = (rect.height() * 0.5) - 3.0;
        let thumb_x = if *on {
            rect.right() - radius
        } else {
            rect.left() + radius
        };
        let thumb_center = Pos2::new(thumb_x, rect.center().y);
        let thumb_color = if !enabled {
            TEXT_MUTED
        } else if *on {
            Color32::WHITE
        } else {
            TEXT_SECONDARY
        };
        painter.circle_filled(thumb_center, thumb_radius, thumb_color);
    }

    response
}

/// Crisp vector status dot.
pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

/// Crisp vector disclosure chevron (`>` collapsed, `v` expanded).
pub fn draw_chevron(ui: &mut Ui, expanded: bool, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    let c = rect.center();
    let stroke = Stroke::new(1.5_f32, color);
    let painter = ui.painter();

    if expanded {
        let left = Pos2::new(c.x - 3.5, c.y - 1.5);
        let mid = Pos2::new(c.x, c.y + 2.5);
        let right = Pos2::new(c.x + 3.5, c.y - 1.5);
        painter.line_segment([left, mid], stroke);
        painter.line_segment([mid, right], stroke);
    } else {
        let top = Pos2::new(c.x - 1.5, c.y - 3.5);
        let mid = Pos2::new(c.x + 2.5, c.y);
        let bot = Pos2::new(c.x - 1.5, c.y + 3.5);
        painter.line_segment([top, mid], stroke);
        painter.line_segment([mid, bot], stroke);
    }
}

/// Crisp 5-point vector star rendered next to GitHub star counts.
pub fn draw_star_icon(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    let c = rect.center();
    let r_outer = 5.2_f32;
    let r_inner = 2.2_f32;
    let mut points = Vec::with_capacity(10);

    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * (std::f32::consts::PI / 5.0);
        let r = if i % 2 == 0 { r_outer } else { r_inner };
        points.push(Pos2::new(c.x + r * angle.cos(), c.y + r * angle.sin()));
    }

    // Draw 5 crisp triangles from center so convex polygon tessellation stays exact.
    let painter = ui.painter();
    for i in 0..5 {
        let outer = points[i * 2];
        let inner_prev = points[(i * 2 + 9) % 10];
        let inner_next = points[(i * 2 + 1) % 10];
        painter.add(Shape::convex_polygon(
            vec![c, inner_prev, outer, inner_next],
            color,
            Stroke::NONE,
        ));
    }
}

/// Draws a crisp 14px monochrome geometric icon for each of the 6 sidebar tabs.
pub fn draw_nav_icon(ui: &mut Ui, icon: NavIcon, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    let p = ui.painter();
    let s = Stroke::new(1.3_f32, color);

    match icon {
        NavIcon::Optimizations => {
            // Three horizontal slider rails with offset circular thumbs.
            let ys = [rect.top() + 3.0, rect.center().y, rect.bottom() - 3.0];
            let xs = [rect.left() + 4.5, rect.right() - 4.5, rect.left() + 6.5];
            for (y, kx) in ys.into_iter().zip(xs) {
                p.line_segment(
                    [
                        Pos2::new(rect.left() + 1.0, y),
                        Pos2::new(rect.right() - 1.0, y),
                    ],
                    s,
                );
                p.circle_filled(Pos2::new(kx, y), 1.8, color);
            }
        }
        NavIcon::AppReplacements => {
            // 2x2 rounded grid.
            let gap = 2.0;
            let cell = 4.5;
            let x0 = rect.left() + 1.5;
            let y0 = rect.top() + 1.5;
            for row in 0..2 {
                for col in 0..2 {
                    let r = Rect::from_min_size(
                        Pos2::new(
                            x0 + (col as f32) * (cell + gap),
                            y0 + (row as f32) * (cell + gap),
                        ),
                        Vec2::splat(cell),
                    );
                    p.rect_stroke(r, CornerRadius::same(1), s, StrokeKind::Inside);
                }
            }
        }
        NavIcon::PlanApply => {
            // Play arrow + two step lines.
            let tri = vec![
                Pos2::new(rect.left() + 1.5, rect.top() + 2.5),
                Pos2::new(rect.left() + 1.5, rect.bottom() - 2.5),
                Pos2::new(rect.left() + 6.5, rect.center().y),
            ];
            p.add(Shape::convex_polygon(tri, color, Stroke::NONE));
            p.line_segment(
                [
                    Pos2::new(rect.left() + 8.5, rect.top() + 4.0),
                    Pos2::new(rect.right() - 1.0, rect.top() + 4.0),
                ],
                s,
            );
            p.line_segment(
                [
                    Pos2::new(rect.left() + 8.5, rect.bottom() - 4.0),
                    Pos2::new(rect.right() - 1.0, rect.bottom() - 4.0),
                ],
                s,
            );
        }
        NavIcon::Doctor => {
            // Crisp diagnostic pulse waveform.
            let mid = rect.center().y;
            let pts = [
                Pos2::new(rect.left() + 1.0, mid),
                Pos2::new(rect.left() + 4.0, mid),
                Pos2::new(rect.left() + 6.0, rect.top() + 2.5),
                Pos2::new(rect.left() + 8.5, rect.bottom() - 2.5),
                Pos2::new(rect.left() + 10.5, mid),
                Pos2::new(rect.right() - 1.0, mid),
            ];
            for seg in pts.windows(2) {
                p.line_segment([seg[0], seg[1]], s);
            }
        }
        NavIcon::Rollback => {
            // Rewind arrow + history rail.
            let c = rect.center();
            p.line_segment(
                [
                    Pos2::new(rect.left() + 2.5, c.y - 2.0),
                    Pos2::new(rect.right() - 2.0, c.y - 2.0),
                ],
                s,
            );
            p.line_segment(
                [
                    Pos2::new(rect.right() - 2.0, c.y - 2.0),
                    Pos2::new(rect.right() - 2.0, c.y + 3.5),
                ],
                s,
            );
            p.line_segment(
                [
                    Pos2::new(rect.left() + 4.5, c.y + 3.5),
                    Pos2::new(rect.right() - 2.0, c.y + 3.5),
                ],
                s,
            );
            // Arrowhead pointing left at top-left.
            p.line_segment(
                [
                    Pos2::new(rect.left() + 2.0, c.y - 2.0),
                    Pos2::new(rect.left() + 5.0, c.y - 4.8),
                ],
                s,
            );
            p.line_segment(
                [
                    Pos2::new(rect.left() + 2.0, c.y - 2.0),
                    Pos2::new(rect.left() + 5.0, c.y + 0.8),
                ],
                s,
            );
        }
        NavIcon::Maintenance => {
            // Crisp geometric console frame with `>_` prompt (live maintenance log).
            let box_r = rect.shrink(1.5);
            p.rect_stroke(box_r, CornerRadius::same(2), s, StrokeKind::Inside);
            let c = rect.center();
            p.line_segment(
                [
                    Pos2::new(box_r.left() + 2.5, c.y - 2.2),
                    Pos2::new(box_r.left() + 5.0, c.y),
                ],
                s,
            );
            p.line_segment(
                [
                    Pos2::new(box_r.left() + 5.0, c.y),
                    Pos2::new(box_r.left() + 2.5, c.y + 2.2),
                ],
                s,
            );
            p.line_segment(
                [
                    Pos2::new(box_r.left() + 6.5, c.y + 2.0),
                    Pos2::new(box_r.right() - 2.5, c.y + 2.0),
                ],
                s,
            );
        }
        NavIcon::UnattendBuilder => {
            // Crisp geometric XML document frame with angle brackets `< >`.
            let box_r = rect.shrink(1.5);
            p.rect_stroke(box_r, CornerRadius::same(2), s, StrokeKind::Inside);
            let c = rect.center();
            // Left bracket `<`
            p.line_segment(
                [Pos2::new(c.x - 1.2, c.y - 2.3), Pos2::new(c.x - 3.6, c.y)],
                s,
            );
            p.line_segment(
                [Pos2::new(c.x - 3.6, c.y), Pos2::new(c.x - 1.2, c.y + 2.3)],
                s,
            );
            // Right bracket `>`
            p.line_segment(
                [Pos2::new(c.x + 1.2, c.y - 2.3), Pos2::new(c.x + 3.6, c.y)],
                s,
            );
            p.line_segment(
                [Pos2::new(c.x + 3.6, c.y), Pos2::new(c.x + 1.2, c.y + 2.3)],
                s,
            );
        }
    }
}

/// Crisp 14px monochrome geometric icon for each optimization category accordion.
pub fn draw_category_icon(ui: &mut Ui, category: OptimizationCategory, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    let p = ui.painter();
    let s = Stroke::new(1.25_f32, color);
    let c = rect.center();

    match category {
        OptimizationCategory::PrivacyTelemetry => {
            // Geometric shield outline.
            let pts = [
                Pos2::new(c.x, rect.top() + 1.5),
                Pos2::new(rect.right() - 2.0, rect.top() + 4.0),
                Pos2::new(rect.right() - 2.5, rect.bottom() - 4.5),
                Pos2::new(c.x, rect.bottom() - 1.5),
                Pos2::new(rect.left() + 2.5, rect.bottom() - 4.5),
                Pos2::new(rect.left() + 2.0, rect.top() + 4.0),
                Pos2::new(c.x, rect.top() + 1.5),
            ];
            for seg in pts.windows(2) {
                p.line_segment([seg[0], seg[1]], s);
            }
        }
        OptimizationCategory::AiCopilot => {
            // 4-point diamond spark.
            let pts = [
                Pos2::new(c.x, rect.top() + 1.5),
                Pos2::new(c.x + 2.0, c.y - 2.0),
                Pos2::new(rect.right() - 1.5, c.y),
                Pos2::new(c.x + 2.0, c.y + 2.0),
                Pos2::new(c.x, rect.bottom() - 1.5),
                Pos2::new(c.x - 2.0, c.y + 2.0),
                Pos2::new(rect.left() + 1.5, c.y),
                Pos2::new(c.x - 2.0, c.y - 2.0),
                Pos2::new(c.x, rect.top() + 1.5),
            ];
            for seg in pts.windows(2) {
                p.line_segment([seg[0], seg[1]], s);
            }
        }
        OptimizationCategory::ShellExplorer => {
            // Window frame with title bar line.
            let box_r = rect.shrink(1.5);
            p.rect_stroke(box_r, CornerRadius::same(2), s, StrokeKind::Inside);
            p.line_segment(
                [
                    Pos2::new(box_r.left(), box_r.top() + 3.5),
                    Pos2::new(box_r.right(), box_r.top() + 3.5),
                ],
                s,
            );
        }
        OptimizationCategory::PerformanceGaming => {
            // Geometric speed gauge / bolt.
            let pts = [
                Pos2::new(c.x + 1.5, rect.top() + 1.5),
                Pos2::new(rect.left() + 3.0, c.y + 0.5),
                Pos2::new(c.x + 0.5, c.y + 0.5),
                Pos2::new(c.x - 1.5, rect.bottom() - 1.5),
                Pos2::new(rect.right() - 3.0, c.y - 0.5),
                Pos2::new(c.x - 0.5, c.y - 0.5),
                Pos2::new(c.x + 1.5, rect.top() + 1.5),
            ];
            for seg in pts.windows(2) {
                p.line_segment([seg[0], seg[1]], s);
            }
        }
        OptimizationCategory::Services => {
            // Stacked server layers.
            for dy in [-3.5_f32, 0.0, 3.5] {
                let r = Rect::from_center_size(Pos2::new(c.x, c.y + dy), Vec2::new(10.5, 2.6));
                p.rect_stroke(r, CornerRadius::same(1), s, StrokeKind::Inside);
            }
        }
        OptimizationCategory::BrowserHardening => {
            // Circle globe + equator line.
            p.circle_stroke(c, 5.2, s);
            p.line_segment([Pos2::new(c.x - 5.0, c.y), Pos2::new(c.x + 5.0, c.y)], s);
            p.line_segment([Pos2::new(c.x, c.y - 5.0), Pos2::new(c.x, c.y + 5.0)], s);
        }
        OptimizationCategory::Network => {
            // Three connected network nodes.
            let top = Pos2::new(c.x, rect.top() + 3.0);
            let bl = Pos2::new(rect.left() + 3.0, rect.bottom() - 3.0);
            let br = Pos2::new(rect.right() - 3.0, rect.bottom() - 3.0);
            p.line_segment([top, bl], s);
            p.line_segment([top, br], s);
            p.line_segment([bl, br], s);
            for pt in [top, bl, br] {
                p.circle_filled(pt, 1.8, color);
            }
        }
        OptimizationCategory::ScheduledTasks => {
            // Minimal geometric clock face with two hands.
            p.circle_stroke(c, 5.2, s);
            p.line_segment([c, Pos2::new(c.x, c.y - 3.2)], s);
            p.line_segment([c, Pos2::new(c.x + 2.8, c.y + 1.2)], s);
        }
        OptimizationCategory::WindowsUpdatePolicy => {
            // Geometric shield-frame with horizontal deferral bar.
            let box_r = rect.shrink(1.8);
            p.rect_stroke(box_r, CornerRadius::same(2), s, StrokeKind::Inside);
            p.line_segment(
                [
                    Pos2::new(c.x, box_r.top() + 2.0),
                    Pos2::new(c.x, box_r.bottom() - 2.0),
                ],
                s,
            );
            p.line_segment(
                [
                    Pos2::new(c.x - 2.5, box_r.top() + 4.3),
                    Pos2::new(c.x, box_r.top() + 2.0),
                ],
                s,
            );
            p.line_segment(
                [
                    Pos2::new(c.x + 2.5, box_r.top() + 4.3),
                    Pos2::new(c.x, box_r.top() + 2.0),
                ],
                s,
            );
        }
        OptimizationCategory::Tier1AppxDebloat => {
            // Geometric package outline with diagonal strike.
            let box_r = rect.shrink(2.0);
            p.rect_stroke(box_r, CornerRadius::same(2), s, StrokeKind::Inside);
            p.line_segment([box_r.left_top(), box_r.right_bottom()], s);
        }
        OptimizationCategory::Tier1OptionalFeatures => {
            // Geometric modular blocks with plus indicator.
            let top_left = Rect::from_min_size(
                Pos2::new(rect.left() + 1.5, rect.top() + 1.5),
                Vec2::splat(5.0),
            );
            let bot_right = Rect::from_min_size(
                Pos2::new(rect.right() - 6.5, rect.bottom() - 6.5),
                Vec2::splat(5.0),
            );
            p.rect_stroke(top_left, CornerRadius::same(1), s, StrokeKind::Inside);
            p.rect_stroke(bot_right, CornerRadius::same(1), s, StrokeKind::Inside);
            p.line_segment(
                [
                    Pos2::new(rect.right() - 4.0, rect.top() + 2.0),
                    Pos2::new(rect.right() - 4.0, rect.top() + 6.0),
                ],
                s,
            );
            p.line_segment(
                [
                    Pos2::new(rect.right() - 6.0, rect.top() + 4.0),
                    Pos2::new(rect.right() - 2.0, rect.top() + 4.0),
                ],
                s,
            );
        }
    }
}

/// Compact section header with optional right-aligned metadata text.
pub fn section_header(ui: &mut Ui, title: &str, meta: Option<&str>) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .font(FontId::new(11.0, FontFamily::Monospace))
                .color(TEXT_SECONDARY)
                .strong(),
        );
        if let Some(meta) = meta {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(meta).size(11.0).color(TEXT_MUTED));
            });
        }
    });
}

/// Primary accent button (`Apply Plan`, `Repair Drift`).
pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let fill = if enabled { ACCENT } else { BG_HOVER };
    let text = if enabled { Color32::WHITE } else { TEXT_MUTED };
    let stroke_color = if enabled { ACCENT_HOVER } else { BORDER_SUBTLE };
    ui.add_enabled(
        enabled,
        Button::new(RichText::new(label).size(12.5).color(text).strong())
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, stroke_color))
            .corner_radius(CornerRadius::same(6)),
    )
}

/// Secondary subtle button (`Dry Run`, `Scan Drift`, `Re-probe`).
pub fn secondary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let text = if enabled { TEXT_PRIMARY } else { TEXT_MUTED };
    ui.add_enabled(
        enabled,
        Button::new(RichText::new(label).size(12.5).color(text))
            .fill(BG_ELEVATED)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(6)),
    )
}

/// Compact micro button for accordion `All` / `None` / `Details` controls.
pub fn micro_button(ui: &mut Ui, label: &str, active: bool, enabled: bool) -> Response {
    let fill = if active { ACCENT_TINT } else { BG_SURFACE };
    let border = if active { ACCENT_BORDER } else { BORDER_SUBTLE };
    let text = if !enabled {
        TEXT_MUTED
    } else if active {
        ACCENT
    } else {
        TEXT_SECONDARY
    };
    ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(label)
                .font(FontId::new(10.5, FontFamily::Monospace))
                .color(text),
        )
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(4))
        .min_size(Vec2::new(0.0, 20.0)),
    )
}

/// Danger button for rollback actions.
pub fn danger_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let fill = if enabled { STATUS_ERR_BG } else { BG_HOVER };
    let text = if enabled { STATUS_ERR } else { TEXT_MUTED };
    let border = if enabled {
        STATUS_ERR_BORDER
    } else {
        BORDER_SUBTLE
    };
    ui.add_enabled(
        enabled,
        Button::new(RichText::new(label).size(12.5).color(text).strong())
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, border))
            .corner_radius(CornerRadius::same(6)),
    )
}

/// Subtle `Search (Ctrl+K)` pill trigger rendered in the top header.
pub fn search_pill_button(ui: &mut Ui, label: &str) -> Response {
    let resp = Frame::new()
        .fill(BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                draw_search_icon(ui, TEXT_MUTED);
                ui.label(RichText::new(label).size(11.8).color(TEXT_SECONDARY));
                ui.add_space(4.0);
                Frame::new()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(Margin::symmetric(4, 1))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Ctrl+K")
                                .font(FontId::new(10.0, FontFamily::Monospace))
                                .color(TEXT_MUTED),
                        );
                    });
            });
        })
        .response
        .interact(Sense::click());

    if resp.hovered() {
        ui.painter().rect_stroke(
            resp.rect,
            CornerRadius::same(6),
            Stroke::new(1.0_f32, BORDER_STRONG),
            StrokeKind::Inside,
        );
    }
    resp
}

/// Crisp 12px monochrome vector magnifying glass icon for search inputs.
pub fn draw_search_icon(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    let p = ui.painter();
    let s = Stroke::new(1.3_f32, color);
    let center = Pos2::new(rect.left() + 5.0, rect.top() + 5.0);
    p.circle_stroke(center, 3.6, s);
    p.line_segment(
        [
            Pos2::new(center.x + 2.6, center.y + 2.6),
            Pos2::new(rect.right() - 1.2, rect.bottom() - 1.2),
        ],
        s,
    );
}

/// Subtle `1px` horizontal hairline divider.
pub fn hairline_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        StrokeKind::Inside,
    );
}

/// Compact segmented `EN | ES` selector for the sidebar (instant switch, 0% idle CPU).
pub fn segmented_lang_selector(ui: &mut Ui, current_is_es: bool) -> Option<bool> {
    let mut picked: Option<bool> = None;
    Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (label, is_es) in [("EN", false), ("ES", true)] {
                    let active = current_is_es == is_es;
                    let fill = if active {
                        ACCENT_TINT
                    } else {
                        Color32::TRANSPARENT
                    };
                    let border = if active {
                        Stroke::new(1.0_f32, ACCENT_BORDER)
                    } else {
                        Stroke::NONE
                    };
                    let text_color = if active { ACCENT } else { TEXT_MUTED };
                    if ui
                        .add(
                            Button::new(
                                RichText::new(label)
                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                    .color(text_color)
                                    .strong(),
                            )
                            .fill(fill)
                            .stroke(border)
                            .corner_radius(CornerRadius::same(4))
                            .min_size(Vec2::new(28.0, 18.0)),
                        )
                        .clicked()
                        && !active
                    {
                        picked = Some(is_es);
                    }
                }
            });
        });
    picked
}
