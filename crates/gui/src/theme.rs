use std::fs;
use std::path::Path;
use std::sync::Arc;

use egui::{
    Align, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame,
    Layout, Margin, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Style,
    TextStyle, Ui, Vec2, Visuals,
};
use windust_winops::OptimizationCategory;

// ============================================================================
// Pure Monochrome ACiD NFO / ARPANET 1977 Palette
// ============================================================================
// Strict visual contract:
// - Zero chromatic hues across all UI surfaces, borders, text, icons, and diagrams.
// - The ONLY chromatic pixel in the application is `LOGO_ACCENT_LIME` (#C6F456)
//   inside the geometric WinDust `WD` logo painted by `draw_windust_logo`.

pub const BG_BASE: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
pub const BG_SURFACE: Color32 = Color32::from_rgb(0x09, 0x09, 0x09);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(0x10, 0x10, 0x10);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1C);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x30, 0x30, 0x30);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x74, 0x74, 0x74);
pub const BORDER_HIGH: Color32 = Color32::from_rgb(0xF3, 0xF3, 0xF3);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF3, 0xF3, 0xF3);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xA4, 0xA4, 0xA4);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x68, 0x68, 0x68);

pub const INVERT_BG: Color32 = Color32::from_rgb(0xF3, 0xF3, 0xF3);
pub const INVERT_FG: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);

// Strictly monochrome semantic aliases kept for clean view imports.
pub const ACCENT: Color32 = Color32::from_rgb(0xF3, 0xF3, 0xF3);
pub const GOLD: Color32 = Color32::from_rgb(0xD4, 0xD4, 0xD4);
pub const STATUS_OK_BORDER: Color32 = Color32::from_rgb(0x88, 0x88, 0x88);
pub const STATUS_WARN_BORDER: Color32 = Color32::from_rgb(0xC8, 0xC8, 0xC8);
pub const STATUS_ERR: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);

/// The ONLY permitted chromatic constant in `windust-gui`: strictly isolated to the
/// `#C6F456` square inside the geometric `WD` logo painted by [`draw_windust_logo`].
pub const LOGO_ACCENT_LIME: Color32 = Color32::from_rgb(0xC6, 0xF4, 0x56);
pub const LOGO_BG_OBSIDIAN: Color32 = Color32::from_rgb(0x0A, 0x0C, 0x10);
pub const LOGO_FG_WHITE: Color32 = Color32::from_rgb(0xF3, 0xF5, 0xF9);

pub const RAIL_WIDTH: f32 = 228.0;
pub const HEADER_HEIGHT: f32 = 64.0;
pub const STATUS_STRIP_HEIGHT: f32 = 28.0;

/// All non-logo UI palette colors exported for mechanical monochrome invariance tests.
#[cfg(test)]
pub const ALL_UI_PALETTE_COLORS: &[Color32] = &[
    BG_BASE,
    BG_SURFACE,
    BG_ELEVATED,
    BG_HOVER,
    BORDER_SUBTLE,
    BORDER_STRONG,
    BORDER_HIGH,
    TEXT_PRIMARY,
    TEXT_SECONDARY,
    TEXT_MUTED,
    INVERT_BG,
    INVERT_FG,
    ACCENT,
    GOLD,
    STATUS_OK_BORDER,
    STATUS_WARN_BORDER,
    STATUS_ERR,
];

/// Semantic contrast tone rendered via pure monochrome inversion, borders, and ASCII prefixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Ok,
    Warn,
    Error,
}

impl Tone {
    /// High-contrast monochrome foreground safe on dark backgrounds (`BG_BASE` / `BG_ELEVATED`).
    #[must_use]
    pub const fn fg(self) -> Color32 {
        match self {
            Self::Neutral => TEXT_SECONDARY,
            Self::Accent | Self::Ok | Self::Warn => TEXT_PRIMARY,
            Self::Error => Color32::WHITE,
        }
    }

    /// ASCII bracket prefix conveying semantic state cleanly without color.
    #[must_use]
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Neutral => "[--]",
            Self::Accent => "[>>]",
            Self::Ok => "[OK]",
            Self::Warn => "[WARN]",
            Self::Error => "[ERR]",
        }
    }

    /// Returns `true` when banners of this tone should render an NFO double-line border.
    #[must_use]
    pub const fn uses_double_border(self) -> bool {
        matches!(self, Self::Warn | Self::Error)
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

/// Loads native Windows monospace fonts (`CascadiaMono.ttf` preferred, `consola.ttf` fallback)
/// for BOTH `FontFamily::Monospace` and `FontFamily::Proportional` (100% monospace NFO grid,
/// zero extra binary weight).
pub fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        ("cascadia_mono", r"C:\Windows\Fonts\CascadiaMono.ttf"),
        ("consolas", r"C:\Windows\Fonts\consola.ttf"),
        ("lucida_console", r"C:\Windows\Fonts\lucon.ttf"),
    ];

    let mut loaded_name: Option<String> = None;
    for (name, path) in candidates {
        if let Ok(bytes) = fs::read(Path::new(path)) {
            fonts
                .font_data
                .insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
            loaded_name = Some(name.to_owned());
            break;
        }
    }

    if let Some(name) = loaded_name {
        if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
            mono.insert(0, name.clone());
        }
        if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
            prop.insert(0, name);
        }
        ctx.set_fonts(fonts);
    }
}

/// Applies the 100% monochrome ACiD NFO / ARPANET 1977 theme once during startup.
pub fn apply_dark_theme(ctx: &egui::Context) {
    configure_fonts(ctx);

    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_BASE;
    visuals.window_fill = BG_SURFACE;
    visuals.extreme_bg_color = BG_BASE;
    visuals.faint_bg_color = BG_SURFACE;
    visuals.code_bg_color = BG_BASE;
    visuals.hyperlink_color = TEXT_PRIMARY;
    visuals.warn_fg_color = TEXT_PRIMARY;
    visuals.error_fg_color = Color32::WHITE;

    visuals.window_corner_radius = CornerRadius::ZERO;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_HIGH);
    visuals.window_shadow = egui::epaint::Shadow::NONE;
    visuals.popup_shadow = egui::epaint::Shadow::NONE;

    visuals.selection.bg_fill = INVERT_BG;
    visuals.selection.stroke = Stroke::new(1.0_f32, INVERT_FG);

    visuals.widgets.noninteractive.bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.weak_bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::ZERO;

    visuals.widgets.inactive.bg_fill = BG_SURFACE;
    visuals.widgets.inactive.weak_bg_fill = BG_SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::ZERO;

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_HIGH);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::ZERO;
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = INVERT_BG;
    visuals.widgets.active.weak_bg_fill = INVERT_BG;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, BORDER_HIGH);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, INVERT_FG);
    visuals.widgets.active.corner_radius = CornerRadius::ZERO;
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = BG_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER_HIGH);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = CornerRadius::ZERO;

    let mut style = Style {
        visuals,
        ..Style::default()
    };

    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(8.0, 4.0);
    style.spacing.interact_size.y = 24.0;
    style.spacing.indent = 16.0;
    style.spacing.scroll.bar_width = 6.0;

    style
        .text_styles
        .insert(TextStyle::Heading, FontId::new(14.5, FontFamily::Monospace));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(12.0, FontFamily::Monospace));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::new(11.5, FontFamily::Monospace));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::new(10.5, FontFamily::Monospace));
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(11.0, FontFamily::Monospace),
    );

    ctx.set_style(style);
}

/// Paints the official geometric WinDust `WD` logo (chamfered `#0A0C10` octagon, `0.22` white
/// inner stroke, `#F3F5F9` `WD` monogram, and the single `#C6F456` square accent) via `egui::Painter`.
pub fn draw_windust_logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }

    let p = ui.painter();
    let s = size / 512.0;
    let pt = |x: f32, y: f32| Pos2::new(rect.left() + x * s, rect.top() + y * s);
    let gpt = |x: f32, y: f32| pt(61.4 + x * 0.76, 61.4 + y * 0.76);

    // 1. Chamfered octagon base (#0A0C10)
    let outer = vec![
        pt(88.0, 24.0),
        pt(488.0, 24.0),
        pt(488.0, 424.0),
        pt(424.0, 488.0),
        pt(24.0, 488.0),
        pt(24.0, 88.0),
    ];
    p.add(Shape::convex_polygon(outer, LOGO_BG_OBSIDIAN, Stroke::NONE));

    // 2. Inner hairline stroke (#FFFFFF @ 0.22 opacity)
    let border_pts = [
        pt(89.0, 26.0),
        pt(486.0, 26.0),
        pt(486.0, 423.0),
        pt(423.0, 486.0),
        pt(26.0, 486.0),
        pt(26.0, 89.0),
        pt(89.0, 26.0),
    ];
    let border_stroke = Stroke::new(
        (4.0 * s).max(1.0),
        Color32::from_rgba_unmultiplied(255, 255, 255, 56),
    );
    for seg in border_pts.windows(2) {
        p.line_segment([seg[0], seg[1]], border_stroke);
    }

    // 3. Geometric `WD` monogram decomposed into exact convex quads (#F3F5F9)
    let wd_quads: [&[(f32, f32)]; 9] = [
        // W left vertical bar
        &[(56.0, 136.0), (100.0, 136.0), (100.0, 376.0), (56.0, 376.0)],
        // W bottom bar
        &[
            (100.0, 332.0),
            (212.0, 332.0),
            (212.0, 376.0),
            (100.0, 376.0),
        ],
        // W middle stem
        &[
            (134.0, 208.0),
            (178.0, 208.0),
            (178.0, 332.0),
            (134.0, 332.0),
        ],
        // Shared W/D spine
        &[
            (212.0, 136.0),
            (256.0, 136.0),
            (256.0, 376.0),
            (212.0, 376.0),
        ],
        // D top horizontal bar
        &[
            (256.0, 136.0),
            (388.0, 136.0),
            (370.0, 180.0),
            (256.0, 180.0),
        ],
        // D top-right diagonal
        &[
            (388.0, 136.0),
            (456.0, 204.0),
            (412.0, 222.0),
            (370.0, 180.0),
        ],
        // D right vertical
        &[
            (412.0, 222.0),
            (456.0, 204.0),
            (456.0, 308.0),
            (412.0, 290.0),
        ],
        // D bottom-right diagonal
        &[
            (412.0, 290.0),
            (456.0, 308.0),
            (388.0, 376.0),
            (370.0, 332.0),
        ],
        // D bottom horizontal bar
        &[
            (292.0, 332.0),
            (370.0, 332.0),
            (388.0, 376.0),
            (292.0, 376.0),
        ],
    ];
    for quad in wd_quads {
        let pts = quad.iter().map(|&(x, y)| gpt(x, y)).collect();
        p.add(Shape::convex_polygon(pts, LOGO_FG_WHITE, Stroke::NONE));
    }

    // 4. Single signature `#C6F456` square inside D
    let lime_rect = Rect::from_min_max(gpt(308.0, 232.0), gpt(356.0, 280.0));
    p.rect_filled(lime_rect, CornerRadius::ZERO, LOGO_ACCENT_LIME);
}

/// Sharp `0px` monochrome NFO wireframe card container.
pub fn card_frame() -> Frame {
    Frame::new()
        .fill(BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(12, 10))
}

/// Selectable `0px` wireframe card frame with crisp white border when active or palette-targeted.
pub fn selectable_card_frame(selected: bool) -> Frame {
    highlighted_selectable_card_frame(selected, false)
}

/// Selectable card frame with high-contrast white border when selected or targeted by `Ctrl+K`.
pub fn highlighted_selectable_card_frame(selected: bool, highlighted: bool) -> Frame {
    let fill = if highlighted || selected {
        BG_HOVER
    } else {
        BG_ELEVATED
    };
    let stroke = if highlighted {
        Stroke::new(1.5_f32, BORDER_HIGH)
    } else if selected {
        Stroke::new(1.0_f32, BORDER_HIGH)
    } else {
        Stroke::new(1.0_f32, BORDER_SUBTLE)
    };
    Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(11, 9))
}

/// Compact `0px` row container inside cards and accordions.
pub fn row_frame(selected: bool) -> Frame {
    highlighted_row_frame(selected, false)
}

/// Compact `0px` row container with crisp high-contrast border when selected or palette-targeted.
pub fn highlighted_row_frame(selected: bool, highlighted: bool) -> Frame {
    let fill = if highlighted || selected {
        BG_HOVER
    } else {
        BG_SURFACE
    };
    let stroke = if highlighted {
        Stroke::new(1.5_f32, BORDER_HIGH)
    } else if selected {
        Stroke::new(1.0_f32, BORDER_STRONG)
    } else {
        Stroke::new(1.0_f32, BORDER_SUBTLE)
    };
    Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(10, 7))
}

/// Monochrome NFO banner frame (`0px` radius). For high-severity banners (`Warn`/`Error`),
/// renders a heavier high-contrast border; use [`double_banner`] when a double-line NFO frame
/// with painted inner rule is desired.
pub fn banner_frame(tone: Tone) -> Frame {
    let (fill, width, border) = match tone {
        Tone::Error => (BG_ELEVATED, 1.5_f32, BORDER_HIGH),
        Tone::Warn => (BG_ELEVATED, 1.5_f32, STATUS_WARN_BORDER),
        Tone::Accent => (BG_SURFACE, 1.0_f32, BORDER_HIGH),
        Tone::Ok => (BG_SURFACE, 1.0_f32, STATUS_OK_BORDER),
        Tone::Neutral => (BG_SURFACE, 1.0_f32, BORDER_SUBTLE),
    };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(width, border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(12, 9))
}

/// Paints an authentic ACiD NFO double-line border (`1px` outer + `2px` gap + `1px` inner)
/// around `rect` when `tone.uses_double_border()` is true.
pub fn paint_double_border_if_alert(ui: &Ui, rect: Rect, tone: Tone) {
    if !tone.uses_double_border() {
        return;
    }
    let inner = rect.shrink(3.0);
    if inner.width() > 8.0 && inner.height() > 8.0 {
        ui.painter().rect_stroke(
            inner,
            CornerRadius::ZERO,
            Stroke::new(1.0_f32, BORDER_STRONG),
            StrokeKind::Inside,
        );
    }
}

/// Renders a sharp `0px` monochrome bracket tag `[LABEL]` (always single-line).
/// `Tone::Accent` and `Tone::Error` use classic white-background / black-text terminal inversion.
pub fn pill_badge(ui: &mut Ui, label: &str, tone: Tone) {
    let (fill, border, fg) = match tone {
        Tone::Accent | Tone::Error => (INVERT_BG, BORDER_HIGH, INVERT_FG),
        Tone::Warn => (BG_ELEVATED, BORDER_HIGH, TEXT_PRIMARY),
        Tone::Ok => (BG_SURFACE, STATUS_OK_BORDER, TEXT_PRIMARY),
        Tone::Neutral => (BG_SURFACE, BORDER_SUBTLE, TEXT_SECONDARY),
    };
    let text = match tone {
        Tone::Error => format!("[! {label}]"),
        Tone::Warn => format!("[{label}]"),
        _ => format!("[{label}]"),
    };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(5, 2))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .font(FontId::new(10.0, FontFamily::Monospace))
                        .color(fg)
                        .strong(),
                )
                .extend(),
            );
        });
}

/// Compact NFO key-value cell (`//LABEL_` + `[ value ]`) with `0px` radius and `1px` border.
pub fn metric_tile(ui: &mut Ui, label: &str, value: &str, tone: Tone) {
    let border = match tone {
        Tone::Accent | Tone::Error | Tone::Warn => BORDER_STRONG,
        Tone::Ok | Tone::Neutral => BORDER_SUBTLE,
    };
    Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(9, 6))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("//{label}_"))
                            .font(FontId::new(9.5, FontFamily::Monospace))
                            .color(TEXT_MUTED),
                    )
                    .extend(),
                );
                let val_text = if matches!(tone, Tone::Warn | Tone::Error) {
                    format!("[! {value}]")
                } else {
                    format!("[ {value} ]")
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(val_text)
                            .font(FontId::new(12.0, FontFamily::Monospace))
                            .color(TEXT_PRIMARY)
                            .strong(),
                    )
                    .extend(),
                );
            });
        });
}

/// Tabular NFO key-value row (`KEY ...... [ VALUE ]`) for sidebar telemetry and summary blocks.
pub fn nfo_kv_row(ui: &mut Ui, key: &str, value: &str, inverted_value: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.add(
            egui::Label::new(
                RichText::new(key)
                    .font(FontId::new(10.0, FontFamily::Monospace))
                    .color(TEXT_MUTED),
            )
            .extend(),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if inverted_value {
                Frame::new()
                    .fill(INVERT_BG)
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(4, 1))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(value)
                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                    .color(INVERT_FG)
                                    .strong(),
                            )
                            .extend(),
                        );
                    });
            } else {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("[{value}]"))
                            .font(FontId::new(10.0, FontFamily::Monospace))
                            .color(TEXT_PRIMARY),
                    )
                    .extend(),
                );
            }
        });
    });
}

/// Classic ACiD NFO square bracket toggle `[■]` / `[ ]` painted crisply at `0px` radius
/// (static instant transition — zero idle animation or repaint).
pub fn toggle_switch(ui: &mut Ui, on: &mut bool, enabled: bool) -> Response {
    let desired_size = Vec2::new(28.0, 16.0);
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
        let p = ui.painter();
        let bracket_color = if !enabled {
            BORDER_SUBTLE
        } else if *on || response.hovered() {
            BORDER_HIGH
        } else {
            BORDER_STRONG
        };
        let s = Stroke::new(1.2_f32, bracket_color);

        // Background interior
        p.rect_filled(
            rect,
            CornerRadius::ZERO,
            if response.hovered() && enabled {
                BG_HOVER
            } else {
                BG_BASE
            },
        );

        // Left bracket `[`
        let l = rect.left() + 1.0;
        let t = rect.top() + 1.0;
        let b = rect.bottom() - 1.0;
        let r = rect.right() - 1.0;
        let arm = 4.0;
        p.line_segment([Pos2::new(l + arm, t), Pos2::new(l, t)], s);
        p.line_segment([Pos2::new(l, t), Pos2::new(l, b)], s);
        p.line_segment([Pos2::new(l, b), Pos2::new(l + arm, b)], s);

        // Right bracket `]`
        p.line_segment([Pos2::new(r - arm, t), Pos2::new(r, t)], s);
        p.line_segment([Pos2::new(r, t), Pos2::new(r, b)], s);
        p.line_segment([Pos2::new(r, b), Pos2::new(r - arm, b)], s);

        // Inner square block when checked (`[■]`)
        if *on {
            let block = Rect::from_center_size(rect.center(), Vec2::splat(8.0));
            let fill = if enabled { TEXT_PRIMARY } else { TEXT_MUTED };
            p.rect_filled(block, CornerRadius::ZERO, fill);
        }
    }

    response
}

/// Crisp monochrome square status marker (`0px` radius).
pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    let sq = Rect::from_center_size(rect.center(), Vec2::splat(6.0));
    ui.painter().rect_filled(sq, CornerRadius::ZERO, color);
}

/// Monochrome NFO disclosure indicator (`[-]` expanded, `[+]` collapsed) painted cleanly.
pub fn draw_chevron(ui: &mut Ui, expanded: bool, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
    let p = ui.painter();
    let s = Stroke::new(1.1_f32, color);
    let box_r = rect.shrink(1.0);
    p.rect_stroke(box_r, CornerRadius::ZERO, s, StrokeKind::Inside);
    let c = box_r.center();
    p.line_segment([Pos2::new(c.x - 3.0, c.y), Pos2::new(c.x + 3.0, c.y)], s);
    if !expanded {
        p.line_segment([Pos2::new(c.x, c.y - 3.0), Pos2::new(c.x, c.y + 3.0)], s);
    }
}

/// Crisp monochrome 4-point asterisk/star icon for GitHub star counts.
pub fn draw_star_icon(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(11.0), Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    let s = Stroke::new(1.2_f32, color);
    let r = 4.2_f32;
    let d = 2.9_f32;
    p.line_segment([Pos2::new(c.x, c.y - r), Pos2::new(c.x, c.y + r)], s);
    p.line_segment([Pos2::new(c.x - r, c.y), Pos2::new(c.x + r, c.y)], s);
    p.line_segment(
        [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
        s,
    );
    p.line_segment(
        [Pos2::new(c.x - d, c.y + d), Pos2::new(c.x + d, c.y - d)],
        s,
    );
}

/// Draws a crisp 14px rectilinear monochrome geometric icon for each of the 7 sidebar tabs.
pub fn draw_nav_icon(ui: &mut Ui, icon: NavIcon, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    let p = ui.painter();
    let s = Stroke::new(1.25_f32, color);

    match icon {
        NavIcon::Optimizations => {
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
                let knob = Rect::from_center_size(Pos2::new(kx, y), Vec2::splat(3.4));
                p.rect_filled(knob, CornerRadius::ZERO, color);
            }
        }
        NavIcon::AppReplacements => {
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
                    p.rect_stroke(r, CornerRadius::ZERO, s, StrokeKind::Inside);
                }
            }
        }
        NavIcon::PlanApply => {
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
            let box_r = rect.shrink(1.5);
            p.rect_stroke(box_r, CornerRadius::ZERO, s, StrokeKind::Inside);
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
            let box_r = rect.shrink(1.5);
            p.rect_stroke(box_r, CornerRadius::ZERO, s, StrokeKind::Inside);
            let c = rect.center();
            p.line_segment(
                [Pos2::new(c.x - 1.2, c.y - 2.3), Pos2::new(c.x - 3.6, c.y)],
                s,
            );
            p.line_segment(
                [Pos2::new(c.x - 3.6, c.y), Pos2::new(c.x - 1.2, c.y + 2.3)],
                s,
            );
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

/// Crisp 14px rectilinear monochrome geometric icon for each optimization category accordion.
pub fn draw_category_icon(ui: &mut Ui, category: OptimizationCategory, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    let p = ui.painter();
    let s = Stroke::new(1.2_f32, color);
    let c = rect.center();

    match category {
        OptimizationCategory::PrivacyTelemetry => {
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
            let box_r = rect.shrink(1.5);
            p.rect_stroke(box_r, CornerRadius::ZERO, s, StrokeKind::Inside);
            p.line_segment(
                [
                    Pos2::new(box_r.left(), box_r.top() + 3.5),
                    Pos2::new(box_r.right(), box_r.top() + 3.5),
                ],
                s,
            );
        }
        OptimizationCategory::PerformanceGaming => {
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
            for dy in [-3.5_f32, 0.0, 3.5] {
                let r = Rect::from_center_size(Pos2::new(c.x, c.y + dy), Vec2::new(10.5, 2.6));
                p.rect_stroke(r, CornerRadius::ZERO, s, StrokeKind::Inside);
            }
        }
        OptimizationCategory::BrowserHardening => {
            p.circle_stroke(c, 5.2, s);
            p.line_segment([Pos2::new(c.x - 5.0, c.y), Pos2::new(c.x + 5.0, c.y)], s);
            p.line_segment([Pos2::new(c.x, c.y - 5.0), Pos2::new(c.x, c.y + 5.0)], s);
        }
        OptimizationCategory::Network => {
            let top = Pos2::new(c.x, rect.top() + 3.0);
            let bl = Pos2::new(rect.left() + 3.0, rect.bottom() - 3.0);
            let br = Pos2::new(rect.right() - 3.0, rect.bottom() - 3.0);
            p.line_segment([top, bl], s);
            p.line_segment([top, br], s);
            p.line_segment([bl, br], s);
            for pt in [top, bl, br] {
                p.rect_filled(
                    Rect::from_center_size(pt, Vec2::splat(3.4)),
                    CornerRadius::ZERO,
                    color,
                );
            }
        }
        OptimizationCategory::ScheduledTasks => {
            p.rect_stroke(rect.shrink(1.8), CornerRadius::ZERO, s, StrokeKind::Inside);
            p.line_segment([c, Pos2::new(c.x, c.y - 3.2)], s);
            p.line_segment([c, Pos2::new(c.x + 2.8, c.y + 1.2)], s);
        }
        OptimizationCategory::WindowsUpdatePolicy => {
            let box_r = rect.shrink(1.8);
            p.rect_stroke(box_r, CornerRadius::ZERO, s, StrokeKind::Inside);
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
            let box_r = rect.shrink(2.0);
            p.rect_stroke(box_r, CornerRadius::ZERO, s, StrokeKind::Inside);
            p.line_segment([box_r.left_top(), box_r.right_bottom()], s);
        }
        OptimizationCategory::Tier1OptionalFeatures => {
            let top_left = Rect::from_min_size(
                Pos2::new(rect.left() + 1.5, rect.top() + 1.5),
                Vec2::splat(5.0),
            );
            let bot_right = Rect::from_min_size(
                Pos2::new(rect.right() - 6.5, rect.bottom() - 6.5),
                Vec2::splat(5.0),
            );
            p.rect_stroke(top_left, CornerRadius::ZERO, s, StrokeKind::Inside);
            p.rect_stroke(bot_right, CornerRadius::ZERO, s, StrokeKind::Inside);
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

/// ACiD NFO horizontal ruled section header (`-- TITLE ------- [meta]`).
pub fn section_header(ui: &mut Ui, title: &str, meta: Option<&str>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(
            egui::Label::new(
                RichText::new(format!("-- {} --", title.to_ascii_uppercase()))
                    .font(FontId::new(10.5, FontFamily::Monospace))
                    .color(TEXT_PRIMARY)
                    .strong(),
            )
            .extend(),
        );
        if let Some(meta) = meta {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("[ {meta} ]"))
                            .font(FontId::new(10.0, FontFamily::Monospace))
                            .color(TEXT_MUTED),
                    )
                    .truncate(),
                );
            });
        } else {
            let avail = ui.available_width();
            if avail > 8.0 {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(avail, 10.0), Sense::hover());
                let y = rect.center().y;
                ui.painter().line_segment(
                    [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );
            }
        }
    });
}

/// Inverted monochrome primary action button (`#F3F3F3` fill, `#000000` bold text, `0px` radius).
pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let fill = if enabled { INVERT_BG } else { BG_ELEVATED };
    let text = if enabled { INVERT_FG } else { TEXT_MUTED };
    let stroke_color = if enabled { BORDER_HIGH } else { BORDER_SUBTLE };
    ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(format!("[ {label} ]"))
                .font(FontId::new(11.5, FontFamily::Monospace))
                .color(text)
                .strong(),
        )
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke_color))
        .corner_radius(CornerRadius::ZERO),
    )
}

/// Wireframe monochrome secondary action button (`0px` radius, `1px` border).
pub fn secondary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let text = if enabled { TEXT_PRIMARY } else { TEXT_MUTED };
    let border = if enabled {
        BORDER_STRONG
    } else {
        BORDER_SUBTLE
    };
    ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(label)
                .font(FontId::new(11.5, FontFamily::Monospace))
                .color(text),
        )
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO),
    )
}

/// Compact `0px` micro button for accordion `All` / `None` / `Details` controls.
pub fn micro_button(ui: &mut Ui, label: &str, active: bool, enabled: bool) -> Response {
    let fill = if active { INVERT_BG } else { BG_SURFACE };
    let border = if active { BORDER_HIGH } else { BORDER_SUBTLE };
    let text = if !enabled {
        TEXT_MUTED
    } else if active {
        INVERT_FG
    } else {
        TEXT_SECONDARY
    };
    ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(label)
                .font(FontId::new(10.0, FontFamily::Monospace))
                .color(text)
                .strong(),
        )
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .min_size(Vec2::new(0.0, 19.0)),
    )
}

/// High-contrast monochrome danger button (`[! LABEL ]` with `1.5px` white border, `0px` radius).
pub fn danger_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let fill = if enabled { BG_ELEVATED } else { BG_SURFACE };
    let text = if enabled { Color32::WHITE } else { TEXT_MUTED };
    let border = if enabled { BORDER_HIGH } else { BORDER_SUBTLE };
    ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(format!("[! {label}]"))
                .font(FontId::new(11.5, FontFamily::Monospace))
                .color(text)
                .strong(),
        )
        .fill(fill)
        .stroke(Stroke::new(1.5_f32, border))
        .corner_radius(CornerRadius::ZERO),
    )
}

/// Sharp `0px` wireframe `Ctrl+K` quick-search trigger in the top header.
pub fn search_pill_button(ui: &mut Ui, label: &str) -> Response {
    let resp = Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                draw_search_icon(ui, TEXT_SECONDARY);
                ui.add(
                    egui::Label::new(
                        RichText::new(label)
                            .font(FontId::new(11.0, FontFamily::Monospace))
                            .color(TEXT_SECONDARY),
                    )
                    .extend(),
                );
                ui.add_space(4.0);
                Frame::new()
                    .fill(BG_ELEVATED)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(4, 1))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new("CTRL+K")
                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                    .color(TEXT_PRIMARY),
                            )
                            .extend(),
                        );
                    });
            });
        })
        .response
        .interact(Sense::click());

    if resp.hovered() {
        ui.painter().rect_stroke(
            resp.rect,
            CornerRadius::ZERO,
            Stroke::new(1.0_f32, BORDER_HIGH),
            StrokeKind::Inside,
        );
    }
    resp
}

/// Crisp 12px monochrome vector magnifying glass icon for search inputs.
pub fn draw_search_icon(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    let p = ui.painter();
    let s = Stroke::new(1.25_f32, color);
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

/// Crisp `1px` horizontal monochrome hairline divider.
pub fn hairline_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        StrokeKind::Inside,
    );
}

/// Sharp `0px` segmented `[EN][ES]` switcher with white/black inversion on active language.
pub fn segmented_lang_selector(ui: &mut Ui, current_is_es: bool) -> Option<bool> {
    let mut picked: Option<bool> = None;
    Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(1))
        .show(ui, |ui| {
            ui.set_max_width(54.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                for (label, is_es) in [("EN", false), ("ES", true)] {
                    let active = current_is_es == is_es;
                    let fill = if active { INVERT_BG } else { BG_BASE };
                    let text_color = if active { INVERT_FG } else { TEXT_MUTED };
                    if ui
                        .add(
                            Button::new(
                                RichText::new(label)
                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                    .color(text_color)
                                    .strong(),
                            )
                            .fill(fill)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::ZERO)
                            .min_size(Vec2::new(26.0, 17.0)),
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
