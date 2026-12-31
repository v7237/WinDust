use std::fs;
use std::path::Path;
use std::sync::Arc;

use egui::{
    Align, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame,
    InnerResponse, Layout, Margin, Pos2, Rect, Response, RichText, Sense, Shape, Stroke,
    StrokeKind, Style, TextEdit, TextStyle, Ui, UiBuilder, Vec2, Visuals,
};
use windust_winops::OptimizationCategory;

// ============================================================================
// Pure Monochrome Console / ACiD NFO / ARPANET 1977 Palette
// ============================================================================
// Strict visual contract:
// - Zero chromatic hues across all UI surfaces, borders, text, icons, and diagrams.
// - The ONLY chromatic pixel in the application is `LOGO_ACCENT_LIME` (#C6F456)
//   inside the geometric WinDust `WD` logo painted by `draw_windust_logo`.

pub const BG_BASE: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
pub const BG_SURFACE: Color32 = Color32::from_rgb(0x08, 0x08, 0x08);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(0x0E, 0x0E, 0x0E);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
pub const BORDER_HAIRLINE: Color32 = Color32::from_rgb(0x16, 0x16, 0x16);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x2A);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x66, 0x66, 0x66);
pub const BORDER_HIGH: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);

pub const TEXT_BRIGHT: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xEA, 0xEA, 0xEA);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0x9A, 0x9A, 0x9A);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x66, 0x66, 0x66);

pub const INVERT_BG: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const INVERT_FG: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
pub const TEXT_INVERT_DISABLED: Color32 = Color32::from_rgb(0x55, 0x55, 0x55);

// Strictly monochrome semantic aliases kept for clean view imports.
#[allow(dead_code)]
pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
#[allow(dead_code)]
pub const GOLD: Color32 = Color32::from_rgb(0xCC, 0xCC, 0xCC);
pub const STATUS_OK_BORDER: Color32 = Color32::from_rgb(0x88, 0x88, 0x88);
pub const STATUS_WARN_BORDER: Color32 = Color32::from_rgb(0xC8, 0xC8, 0xC8);
pub const STATUS_ERR: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);

/// The ONLY permitted chromatic constant in `windust-gui`: strictly isolated to the
/// `#C6F456` square inside the geometric `WD` logo painted by [`draw_windust_logo`].
pub const LOGO_ACCENT_LIME: Color32 = Color32::from_rgb(0xC6, 0xF4, 0x56);
pub const LOGO_BG_OBSIDIAN: Color32 = Color32::from_rgb(0x0A, 0x0C, 0x10);
pub const LOGO_FG_WHITE: Color32 = Color32::from_rgb(0xF3, 0xF5, 0xF9);

// Console layout geometry constants (tight rectilinear terminal proportions).
pub const MASTHEAD_ROW1_HEIGHT: f32 = 26.0;
pub const MASTHEAD_ROW2_HEIGHT: f32 = 24.0;
pub const CONSOLE_ROW_HEIGHT: f32 = 22.0;
pub const CONSOLE_LOG_COMPACT_HEIGHT: f32 = 66.0;
pub const CONSOLE_LOG_EXPANDED_HEIGHT: f32 = 148.0;
pub const HOTKEY_BAR_HEIGHT: f32 = 22.0;

#[allow(dead_code)]
pub const RAIL_WIDTH: f32 = 228.0;
#[allow(dead_code)]
pub const HEADER_HEIGHT: f32 = 64.0;
#[allow(dead_code)]
pub const STATUS_STRIP_HEIGHT: f32 = 28.0;

/// All non-logo UI palette colors exported for mechanical monochrome invariance tests.
#[cfg(test)]
pub const ALL_UI_PALETTE_COLORS: &[Color32] = &[
    BG_BASE,
    BG_SURFACE,
    BG_ELEVATED,
    BG_HOVER,
    BORDER_HAIRLINE,
    BORDER_SUBTLE,
    BORDER_STRONG,
    BORDER_HIGH,
    TEXT_BRIGHT,
    TEXT_PRIMARY,
    TEXT_SECONDARY,
    TEXT_MUTED,
    INVERT_BG,
    INVERT_FG,
    TEXT_INVERT_DISABLED,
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
            Self::Error => TEXT_BRIGHT,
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

/// Monochrome geometric navigation icons (retained for compatibility).
#[allow(dead_code)]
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
/// for BOTH `FontFamily::Monospace` and `FontFamily::Proportional` (100% monospace terminal grid,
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

/// Applies the 100% monochrome Console / ACiD NFO / ARPANET 1977 theme once during startup.
pub fn apply_dark_theme(ctx: &egui::Context) {
    configure_fonts(ctx);

    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_BASE;
    visuals.window_fill = BG_BASE;
    visuals.extreme_bg_color = BG_BASE;
    visuals.faint_bg_color = BG_SURFACE;
    visuals.code_bg_color = BG_BASE;
    visuals.hyperlink_color = TEXT_BRIGHT;
    visuals.warn_fg_color = TEXT_BRIGHT;
    visuals.error_fg_color = TEXT_BRIGHT;

    visuals.window_corner_radius = CornerRadius::ZERO;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_HIGH);
    visuals.window_shadow = egui::epaint::Shadow::NONE;
    visuals.popup_shadow = egui::epaint::Shadow::NONE;

    visuals.selection.bg_fill = INVERT_BG;
    visuals.selection.stroke = Stroke::new(1.0_f32, INVERT_FG);

    visuals.widgets.noninteractive.bg_fill = BG_BASE;
    visuals.widgets.noninteractive.weak_bg_fill = BG_BASE;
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
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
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
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    visuals.widgets.open.corner_radius = CornerRadius::ZERO;

    let mut style = Style {
        visuals,
        ..Style::default()
    };

    style.spacing.item_spacing = Vec2::new(6.0, 3.0);
    style.spacing.button_padding = Vec2::new(6.0, 2.0);
    style.spacing.interact_size.y = 20.0;
    style.spacing.indent = 12.0;
    style.spacing.scroll.bar_width = 6.0;

    style
        .text_styles
        .insert(TextStyle::Heading, FontId::new(13.0, FontFamily::Monospace));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(11.5, FontFamily::Monospace));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::new(11.0, FontFamily::Monospace));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::new(10.0, FontFamily::Monospace));
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(11.0, FontFamily::Monospace),
    );

    ctx.set_style(style);
}

// ============================================================================
// Official WinDust Geometric Logo (ONLY chromatic pixel: #C6F456)
// ============================================================================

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

// ============================================================================
// Core Console / Terminal / ACiD NFO Building Blocks
// ============================================================================

/// Shared-border `1px` rectilinear console pane with crisp `[ TITLE ]` header bar
/// and tight `8x6` inner body padding.
pub fn console_pane<R>(
    ui: &mut Ui,
    title: &str,
    right_tag: Option<&str>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    console_pane_alert(ui, title, right_tag, Tone::Neutral, add_contents)
}

/// Shared-border `1px` console pane with optional high-contrast double border when
/// `tone` is `Tone::Warn` or `Tone::Error`.
pub fn console_pane_alert<R>(
    ui: &mut Ui,
    title: &str,
    right_tag: Option<&str>,
    tone: Tone,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    let border_color = match tone {
        Tone::Error | Tone::Accent => BORDER_HIGH,
        Tone::Warn => STATUS_WARN_BORDER,
        Tone::Ok | Tone::Neutral => BORDER_STRONG,
    };
    let header_bg = if matches!(tone, Tone::Error) {
        BG_ELEVATED
    } else {
        BG_SURFACE
    };

    let resp = Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, border_color))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;

            // 1-line terminal pane header bar (`[ TITLE ] ........ right_tag`)
            Frame::new()
                .fill(header_bg)
                .corner_radius(CornerRadius::ZERO)
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("[ {} ]", title.to_ascii_uppercase()))
                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                    .color(TEXT_BRIGHT)
                                    .strong(),
                            )
                            .extend(),
                        );
                        if let Some(tag) = right_tag {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(tag)
                                            .font(FontId::new(10.0, FontFamily::Monospace))
                                            .color(TEXT_SECONDARY),
                                    )
                                    .truncate(),
                                );
                            });
                        }
                    });
                });

            console_separator(ui);

            // Inner pane body with tight console padding
            Frame::new()
                .fill(BG_BASE)
                .corner_radius(CornerRadius::ZERO)
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 3.0);
                    add_contents(ui)
                })
                .inner
        });

    paint_double_border_if_alert(ui, resp.response.rect, tone);
    resp
}

/// Dense 1-line `-- TITLE -------- [right_tag]` terminal group rule.
pub fn console_section_rule(ui: &mut Ui, title: &str, right_tag: Option<&str>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(
            egui::Label::new(
                RichText::new(format!("-- {} --", title.to_ascii_uppercase()))
                    .font(FontId::new(10.5, FontFamily::Monospace))
                    .color(TEXT_BRIGHT)
                    .strong(),
            )
            .extend(),
        );

        let right_reserve = right_tag.map_or(0.0, |t| (t.len() as f32) * 6.8 + 14.0);
        let rule_w = (ui.available_width() - right_reserve).max(0.0);
        if rule_w > 8.0 {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(rule_w, 12.0), Sense::hover());
            let y = rect.center().y;
            ui.painter().line_segment(
                [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                Stroke::new(1.0_f32, BORDER_SUBTLE),
            );
        }

        if let Some(tag) = right_tag {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(tag)
                            .font(FontId::new(10.0, FontFamily::Monospace))
                            .color(TEXT_MUTED),
                    )
                    .truncate(),
                );
            });
        }
    });
}

/// Crisp 1-line uppercase table column header bar (`BG_ELEVATED` + bottom `1px` `BORDER_STRONG`).
/// Each entry is `(label, width)`: pass `width > 0.0` for fixed columns and `<= 0.0` for flex columns.
pub fn console_table_header(ui: &mut Ui, columns: &[(&str, f32)]) {
    let total_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total_w, 20.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::ZERO, BG_ELEVATED);
        p.line_segment(
            [
                Pos2::new(rect.left(), rect.bottom() - 0.5),
                Pos2::new(rect.right(), rect.bottom() - 0.5),
            ],
            Stroke::new(1.0_f32, BORDER_STRONG),
        );
    }

    if !ui.is_rect_visible(rect) {
        return;
    }

    let inner = rect.shrink2(Vec2::new(6.0, 2.0));
    let fixed_total: f32 = columns
        .iter()
        .filter(|(_, w)| *w > 0.0)
        .map(|(_, w)| *w)
        .sum();
    let flex_count = columns.iter().filter(|(_, w)| *w <= 0.0).count().max(1);
    let spacing = 6.0_f32;
    let total_spacing = spacing * (columns.len().saturating_sub(1) as f32);
    let flex_w = ((inner.width() - fixed_total - total_spacing) / (flex_count as f32)).max(40.0);

    let font = FontId::new(9.5, FontFamily::Monospace);
    let mut x = inner.left();
    for &(label, width) in columns {
        let col_w = if width > 0.0 { width } else { flex_w };
        let col_rect =
            Rect::from_min_size(Pos2::new(x, inner.top()), Vec2::new(col_w, inner.height()));
        let clipped = ui
            .painter()
            .with_clip_rect(col_rect.intersect(ui.clip_rect()));
        clipped.text(
            Pos2::new(x, inner.center().y),
            egui::Align2::LEFT_CENTER,
            label.to_ascii_uppercase(),
            font.clone(),
            TEXT_SECONDARY,
        );
        x += col_w + spacing;
    }
}

/// Dense 1-line (`22px`) interactive terminal table row.
/// - `focused == true`: solid inverted `#FFFFFF` fill + `#000000` ink (`primary_fg`, `dim_fg`).
/// - `highlighted == true`: `#141414` fill + crisp `1px` `#FFFFFF` border (e.g. `Ctrl+K` jump).
/// - hovered: subtle `#141414` fill.
///
/// Allocates the row click target BEFORE child widgets so inner checkboxes/buttons receive clicks
/// cleanly without row-click stealing.
pub fn console_row_frame(
    ui: &mut Ui,
    focused: bool,
    highlighted: bool,
    add_contents: impl FnOnce(&mut Ui, Color32, Color32),
) -> Response {
    let width = ui.available_width().max(1.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, CONSOLE_ROW_HEIGHT), Sense::click());

    let hovered = response.hovered() || ui.rect_contains_pointer(rect);

    let (fill, primary_fg, dim_fg) = if focused {
        (INVERT_BG, INVERT_FG, INVERT_FG)
    } else if highlighted || hovered {
        (BG_HOVER, TEXT_BRIGHT, TEXT_SECONDARY)
    } else {
        (BG_BASE, TEXT_PRIMARY, TEXT_SECONDARY)
    };

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::ZERO, fill);
        if highlighted && !focused {
            p.rect_stroke(
                rect,
                CornerRadius::ZERO,
                Stroke::new(1.0_f32, BORDER_HIGH),
                StrokeKind::Inside,
            );
        } else if !focused {
            // Subtle bottom hairline rule separating terminal rows
            p.line_segment(
                [
                    Pos2::new(rect.left(), rect.bottom() - 0.5),
                    Pos2::new(rect.right(), rect.bottom() - 0.5),
                ],
                Stroke::new(1.0_f32, BORDER_HAIRLINE),
            );
        }
    }

    let inner = rect.shrink2(Vec2::new(6.0, 1.0));
    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            add_contents(ui, primary_fg, dim_fg);
        },
    );

    response
}

/// Authentic monospace console checkbox (`[X]` / `[ ]`).
/// Pass `inverted = true` when rendering inside a focused inverted (`#FFFFFF`) row.
pub fn console_checkbox(
    ui: &mut Ui,
    checked: &mut bool,
    enabled: bool,
    inverted: bool,
) -> Response {
    let glyph = if *checked { "[X]" } else { "[ ]" };
    let fg = if !enabled {
        if inverted {
            TEXT_INVERT_DISABLED
        } else {
            TEXT_MUTED
        }
    } else if inverted {
        INVERT_FG
    } else if *checked {
        TEXT_BRIGHT
    } else {
        TEXT_MUTED
    };

    let fill = if inverted {
        INVERT_BG
    } else {
        Color32::TRANSPARENT
    };
    let mut response = ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(glyph)
                .font(FontId::new(11.0, FontFamily::Monospace))
                .color(fg)
                .strong(),
        )
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::ZERO)
        .frame(false)
        .min_size(Vec2::new(24.0, 18.0)),
    );

    if enabled && response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    response
}

/// Compact fixed-aesthetic monochrome bracket tag (`[WINDUST]`, `[CUSTOM!]`, `[DRIFT]`, `[ADMIN]`, `[T1]`).
/// Adapts automatically when rendered on a focused inverted row (`inverted_row = true`).
pub fn console_tag(ui: &mut Ui, label: &str, tone: Tone, inverted_row: bool) {
    let text = format!("[{label}]");
    if inverted_row {
        let stroke = if matches!(tone, Tone::Error | Tone::Warn | Tone::Accent) {
            Stroke::new(1.0_f32, INVERT_FG)
        } else {
            Stroke::NONE
        };
        Frame::new()
            .fill(INVERT_BG)
            .stroke(stroke)
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(Margin::symmetric(2, 0))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .font(FontId::new(9.5, FontFamily::Monospace))
                            .color(INVERT_FG)
                            .strong(),
                    )
                    .extend(),
                );
            });
        return;
    }

    let (fill, border, fg) = match tone {
        Tone::Error | Tone::Accent => (INVERT_BG, BORDER_HIGH, INVERT_FG),
        Tone::Warn => (BG_ELEVATED, BORDER_HIGH, TEXT_BRIGHT),
        Tone::Ok => (BG_BASE, BORDER_STRONG, TEXT_PRIMARY),
        Tone::Neutral => (BG_BASE, BORDER_SUBTLE, TEXT_MUTED),
    };

    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(3, 0))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .font(FontId::new(9.5, FontFamily::Monospace))
                        .color(fg)
                        .strong(),
                )
                .extend(),
            );
        });
}

/// Crisp `[ LABEL ]` console command button (`primary = true` -> solid inverted white/black,
/// `primary = false` -> monochrome wireframe).
pub fn console_button(ui: &mut Ui, label: &str, primary: bool, enabled: bool) -> Response {
    let (fill, border, fg) = if !enabled {
        (BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED)
    } else if primary {
        (INVERT_BG, BORDER_HIGH, INVERT_FG)
    } else {
        (BG_BASE, BORDER_STRONG, TEXT_PRIMARY)
    };

    ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(format!("[ {} ]", label.to_ascii_uppercase()))
                .font(FontId::new(10.5, FontFamily::Monospace))
                .color(fg)
                .strong(),
        )
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .min_size(Vec2::new(0.0, 20.0)),
    )
}

/// High-contrast console danger button (`[! LABEL ]` with `1.5px` white border).
pub fn console_danger_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let (fill, border, fg) = if enabled {
        (BG_ELEVATED, BORDER_HIGH, TEXT_BRIGHT)
    } else {
        (BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED)
    };

    ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(format!("[! {} ]", label.to_ascii_uppercase()))
                .font(FontId::new(10.5, FontFamily::Monospace))
                .color(fg)
                .strong(),
        )
        .fill(fill)
        .stroke(Stroke::new(1.5_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .min_size(Vec2::new(0.0, 20.0)),
    )
}

/// Compact `[LABEL]` filter toggle chip (solid inverted white/black when `active`).
pub fn console_chip(ui: &mut Ui, label: &str, active: bool) -> Response {
    let (fill, border, fg) = if active {
        (INVERT_BG, BORDER_HIGH, INVERT_FG)
    } else {
        (BG_BASE, BORDER_SUBTLE, TEXT_SECONDARY)
    };

    ui.add(
        Button::new(
            RichText::new(format!("[{}]", label.to_ascii_uppercase()))
                .font(FontId::new(10.0, FontFamily::Monospace))
                .color(fg)
                .strong(),
        )
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .min_size(Vec2::new(0.0, 19.0)),
    )
}

/// Authentic ACiD NFO dot-leader metadata line (`KEY........: VALUE`) for inspector panes.
pub fn nfo_kv_line(ui: &mut Ui, key: &str, value: &str, key_width_chars: usize, highlight: bool) {
    let key_upper = key.to_ascii_uppercase();
    let dots = ".".repeat(key_width_chars.saturating_sub(key_upper.len()).max(2));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add(
            egui::Label::new(
                RichText::new(format!("{key_upper}{dots}: "))
                    .font(FontId::new(10.5, FontFamily::Monospace))
                    .color(TEXT_MUTED),
            )
            .extend(),
        );
        ui.add(
            egui::Label::new(
                RichText::new(value)
                    .font(FontId::new(10.5, FontFamily::Monospace))
                    .color(if highlight { TEXT_BRIGHT } else { TEXT_PRIMARY })
                    .strong(),
            )
            .wrap(),
        );
    });
}

/// Crisp `1px` full-width horizontal console separator rule.
pub fn console_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.center().y),
            Pos2::new(rect.right(), rect.center().y),
        ],
        Stroke::new(1.0_f32, BORDER_SUBTLE),
    );
}

/// Compact terminal prompt filter input (`> hint...`).
pub fn console_search_input(ui: &mut Ui, query: &mut String, hint: &str, width: f32) -> Response {
    let mut text_resp: Option<Response> = None;
    Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(5, 2))
        .show(ui, |ui| {
            ui.set_width(width.max(80.0));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add(
                    egui::Label::new(
                        RichText::new(">")
                            .font(FontId::new(11.0, FontFamily::Monospace))
                            .color(TEXT_BRIGHT)
                            .strong(),
                    )
                    .extend(),
                );
                let r = ui.add(
                    TextEdit::singleline(query)
                        .frame(false)
                        .desired_width((width - 22.0).max(40.0))
                        .font(FontId::new(11.0, FontFamily::Monospace))
                        .hint_text(hint),
                );
                text_resp = Some(r);
            });
        });
    text_resp.expect("console_search_input always renders TextEdit")
}

/// Compact terminal alert/notice banner with NFO double-line border on `Warn` / `Error`.
pub fn console_banner(ui: &mut Ui, tone: Tone, tag: &str, message: &str) {
    let resp = banner_frame(tone).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            console_tag(ui, tag, tone, false);
            ui.add(
                egui::Label::new(
                    RichText::new(message)
                        .font(FontId::new(10.5, FontFamily::Monospace))
                        .color(tone.fg()),
                )
                .wrap(),
            );
        });
    });
    paint_double_border_if_alert(ui, resp.response.rect, tone);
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

/// Monochrome NFO banner frame (`0px` radius).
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
        .inner_margin(Margin::symmetric(8, 5))
}

/// Sharp `0px` segmented `[EN|ES]` switcher with white/black inversion on active language.
pub fn segmented_lang_selector(ui: &mut Ui, current_is_es: bool) -> Option<bool> {
    let mut picked: Option<bool> = None;
    Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(1))
        .show(ui, |ui| {
            ui.set_max_width(50.0);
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
                                    .font(FontId::new(9.5, FontFamily::Monospace))
                                    .color(text_color)
                                    .strong(),
                            )
                            .fill(fill)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::ZERO)
                            .min_size(Vec2::new(23.0, 16.0)),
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

// ============================================================================
// Legacy / Transitional Compatibility Helpers (delegating to console styling)
// ============================================================================

#[allow(dead_code)]
pub fn card_frame() -> Frame {
    Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(8, 6))
}

#[allow(dead_code)]
pub fn selectable_card_frame(selected: bool) -> Frame {
    highlighted_selectable_card_frame(selected, false)
}

#[allow(dead_code)]
pub fn highlighted_selectable_card_frame(selected: bool, highlighted: bool) -> Frame {
    let fill = if highlighted || selected {
        BG_HOVER
    } else {
        BG_BASE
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
        .inner_margin(Margin::symmetric(8, 5))
}

#[allow(dead_code)]
pub fn row_frame(selected: bool) -> Frame {
    highlighted_row_frame(selected, false)
}

#[allow(dead_code)]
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
        .inner_margin(Margin::symmetric(7, 4))
}

#[allow(dead_code)]
pub fn pill_badge(ui: &mut Ui, label: &str, tone: Tone) {
    console_tag(ui, label, tone, false);
}

#[allow(dead_code)]
pub fn metric_tile(ui: &mut Ui, label: &str, value: &str, tone: Tone) {
    let border = match tone {
        Tone::Accent | Tone::Error | Tone::Warn => BORDER_STRONG,
        Tone::Ok | Tone::Neutral => BORDER_SUBTLE,
    };
    Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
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
                            .font(FontId::new(11.5, FontFamily::Monospace))
                            .color(TEXT_BRIGHT)
                            .strong(),
                    )
                    .extend(),
                );
            });
        });
}

#[allow(dead_code)]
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

#[allow(dead_code)]
pub fn toggle_switch(ui: &mut Ui, on: &mut bool, enabled: bool) -> Response {
    console_checkbox(ui, on, enabled, false)
}

#[allow(dead_code)]
pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
    let sq = Rect::from_center_size(rect.center(), Vec2::splat(5.0));
    ui.painter().rect_filled(sq, CornerRadius::ZERO, color);
}

#[allow(dead_code)]
pub fn draw_chevron(ui: &mut Ui, expanded: bool, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    let p = ui.painter();
    let s = Stroke::new(1.1_f32, color);
    let box_r = rect.shrink(1.0);
    p.rect_stroke(box_r, CornerRadius::ZERO, s, StrokeKind::Inside);
    let c = box_r.center();
    p.line_segment([Pos2::new(c.x - 2.5, c.y), Pos2::new(c.x + 2.5, c.y)], s);
    if !expanded {
        p.line_segment([Pos2::new(c.x, c.y - 2.5), Pos2::new(c.x, c.y + 2.5)], s);
    }
}

#[allow(dead_code)]
pub fn draw_star_icon(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    let s = Stroke::new(1.1_f32, color);
    let r = 3.8_f32;
    let d = 2.6_f32;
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

#[allow(dead_code)]
pub fn draw_category_icon(ui: &mut Ui, category: OptimizationCategory, color: Color32) {
    let glyph = match category {
        OptimizationCategory::PrivacyTelemetry => "[P]",
        OptimizationCategory::AiCopilot => "[A]",
        OptimizationCategory::ShellExplorer => "[S]",
        OptimizationCategory::PerformanceGaming => "[G]",
        OptimizationCategory::Services => "[V]",
        OptimizationCategory::BrowserHardening => "[B]",
        OptimizationCategory::Network => "[N]",
        OptimizationCategory::ScheduledTasks => "[T]",
        OptimizationCategory::WindowsUpdatePolicy => "[U]",
        OptimizationCategory::Tier1AppxDebloat => "[1]",
        OptimizationCategory::Tier1OptionalFeatures => "[F]",
    };
    ui.add(
        egui::Label::new(
            RichText::new(glyph)
                .font(FontId::new(10.0, FontFamily::Monospace))
                .color(color)
                .strong(),
        )
        .extend(),
    );
}

#[allow(dead_code)]
pub fn section_header(ui: &mut Ui, title: &str, meta: Option<&str>) {
    console_section_rule(ui, title, meta);
}

#[allow(dead_code)]
pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    console_button(ui, label, true, enabled)
}

#[allow(dead_code)]
pub fn secondary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    console_button(ui, label, false, enabled)
}

#[allow(dead_code)]
pub fn micro_button(ui: &mut Ui, label: &str, active: bool, enabled: bool) -> Response {
    let (fill, border, text) = if !enabled {
        (BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED)
    } else if active {
        (INVERT_BG, BORDER_HIGH, INVERT_FG)
    } else {
        (BG_BASE, BORDER_SUBTLE, TEXT_SECONDARY)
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
        .min_size(Vec2::new(0.0, 18.0)),
    )
}

#[allow(dead_code)]
pub fn danger_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    console_danger_button(ui, label, enabled)
}

#[allow(dead_code)]
pub fn search_pill_button(ui: &mut Ui, label: &str) -> Response {
    console_button(ui, label, false, true)
}

#[allow(dead_code)]
pub fn draw_search_icon(ui: &mut Ui, color: Color32) {
    ui.add(
        egui::Label::new(
            RichText::new("> /")
                .font(FontId::new(11.0, FontFamily::Monospace))
                .color(color)
                .strong(),
        )
        .extend(),
    );
}

#[allow(dead_code)]
pub fn hairline_divider(ui: &mut Ui) {
    console_separator(ui);
}
