use egui::{
    Align, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    TextEdit, Ui, Vec2,
};
use windust_core::i18n;

use crate::present::tr;
use crate::state::{GuiState, UnattendWindustMode};
use crate::theme::{
    self, BG_BASE, BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;

/// Main body for `[F7] UNATTEND`: Split-Pane NFO Form (aligned monospace fields) + live
/// line-numbered `autounattend.xml` console preview (`001 | <?xml ...`).
/// Strict 0% idle CPU invariant: XML preview regenerates ONLY on form edit.
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let lang = state.lang;
    let s = i18n::strings(lang);
    let busy = state.is_busy();
    let can_save = !busy && state.save_autounattend_cmd().is_some();
    let can_copy = !state.unattend.cached_xml_preview.is_empty();
    let is_valid = state.unattend.validation_error.is_none();

    // 1. Top Compact Command Bar
    Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);

                if theme::console_button(ui, tr(lang, "SAVE XML", "GUARDAR XML"), true, can_save)
                    .clicked()
                    && let Some(cmd) = state.save_autounattend_cmd()
                {
                    queue.push(QueuedCmd::new(
                        tr(
                            lang,
                            "Writing autounattend.xml...",
                            "Escribiendo autounattend.xml...",
                        ),
                        cmd,
                    ));
                }

                if theme::console_button(ui, tr(lang, "COPY XML", "COPIAR XML"), false, can_copy)
                    .clicked()
                {
                    ui.ctx()
                        .copy_text(state.unattend.cached_xml_preview.clone());
                }

                theme::console_tag(ui, "STANDALONE XML", Tone::Neutral, false);

                ui.label(
                    RichText::new("Never mutates ISO/WIM")
                        .font(FontId::new(10.0, FontFamily::Monospace))
                        .color(TEXT_MUTED),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if is_valid {
                        theme::console_tag(ui, "XML VALID", Tone::Ok, false);
                    } else {
                        theme::console_tag(ui, "INVALID", Tone::Error, false);
                    }
                });
            });
        });

    if let Some(save_notice) = &state.unattend.last_save_notice {
        ui.add_space(4.0);
        theme::console_banner(ui, save_notice.tone, "SAVE", &save_notice.message);
    }

    ui.add_space(6.0);

    // 2. Split-Pane Layout: Left = Aligned NFO Config Form, Right = Line-Numbered XML Preview
    let avail = ui.available_size();
    let gap = 6.0_f32;
    let pane_h = avail.y.max(170.0);
    let left_w = ((avail.x - gap) * 0.46).clamp(300.0, 440.0);
    let right_w = (avail.x - gap - left_w).max(260.0);

    let mut form_changed = false;

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;

        // LEFT PANE: Aligned Monospace NFO Form
        ui.allocate_ui_with_layout(
            Vec2::new(left_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                theme::console_pane(ui, s.header_unattend, Some("NFO FORM"), |ui| {
                    let scroll_h = (ui.available_height() - 2.0).max(110.0);
                    ScrollArea::vertical()
                        .id_salt("unattend_form_scroll")
                        .auto_shrink([false, false])
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            draw_nfo_config_form(ui, state, queue, &mut form_changed);
                        });
                });
            },
        );

        // RIGHT PANE: Live Line-Numbered `autounattend.xml` Console Preview
        ui.allocate_ui_with_layout(
            Vec2::new(right_w, pane_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                let line_count = state.unattend.cached_xml_preview.lines().count();
                let meta = format!("{line_count} LINES");
                let pane_tone = if state.unattend.validation_error.is_some() {
                    Tone::Error
                } else {
                    Tone::Neutral
                };
                theme::console_pane_alert(ui, "AUTOUNATTEND.XML", Some(&meta), pane_tone, |ui| {
                    draw_numbered_xml_preview(ui, state);
                });
            },
        );
    });

    // Strict 0% idle CPU invariant: regenerate XML ONLY when a form input changed.
    if form_changed {
        state.rebuild_unattend_preview();
    }
}

fn draw_nfo_config_form(
    ui: &mut Ui,
    state: &mut GuiState,
    queue: &mut Vec<QueuedCmd>,
    form_changed: &mut bool,
) {
    let lang = state.lang;
    let s = i18n::strings(lang);
    let enabled = !state.is_busy();

    theme::console_section_rule(ui, "SYSTEM & ACCOUNT", None);
    ui.add_space(3.0);

    nfo_input_row(
        ui,
        "USERNAME",
        &mut state.unattend.config.username,
        "User",
        enabled,
        form_changed,
    );
    nfo_input_row(
        ui,
        "COMPUTER",
        &mut state.unattend.config.computer_name,
        "WINDUST-PC",
        enabled,
        form_changed,
    );
    nfo_input_row(
        ui,
        "UI LOCALE",
        &mut state.unattend.config.ui_language,
        "en-US",
        enabled,
        form_changed,
    );
    nfo_input_row(
        ui,
        "INPUT LOCALE",
        &mut state.unattend.config.input_locale,
        "en-US",
        enabled,
        form_changed,
    );
    nfo_input_row(
        ui,
        "TIME ZONE",
        &mut state.unattend.config.time_zone,
        "UTC",
        enabled,
        form_changed,
    );

    ui.add_space(4.0);
    // Hardware checks bypass checkbox row
    let mut bypass = state.unattend.config.bypass_hw_checks;
    let mut toggled = false;
    let hw_resp = theme::console_row_frame(ui, false, bypass, |ui, primary_fg, _dim_fg| {
        ui.allocate_ui_with_layout(
            Vec2::new(26.0, 18.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                if theme::console_checkbox(ui, &mut bypass, enabled, false).changed() {
                    toggled = true;
                }
            },
        );
        ui.add(
            egui::Label::new(
                RichText::new("BYPASS HW CHECKS (LabConfig TPM/SecureBoot/RAM)")
                    .font(FontId::new(10.0, FontFamily::Monospace))
                    .color(primary_fg),
            )
            .truncate(),
        );
    });
    if toggled || (enabled && hw_resp.clicked()) {
        state.unattend.config.bypass_hw_checks = if toggled { bypass } else { !bypass };
        *form_changed = true;
    }

    ui.add_space(6.0);
    theme::console_section_rule(ui, "FIRSTLOGON BOOTSTRAP", None);
    ui.add_space(3.0);

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (mode, label) in [
            (UnattendWindustMode::OfflineUsb, "OFFLINE USB"),
            (UnattendWindustMode::Sha256Url, "SHA-256 URL"),
            (UnattendWindustMode::None, "NONE"),
        ] {
            let active = state.unattend.windust_mode == mode;
            if ui
                .add_enabled(
                    enabled,
                    egui::Button::new(
                        RichText::new(format!("[{label}]"))
                            .font(FontId::new(9.8, FontFamily::Monospace))
                            .color(if active {
                                theme::INVERT_FG
                            } else {
                                TEXT_SECONDARY
                            })
                            .strong(),
                    )
                    .fill(if active { theme::INVERT_BG } else { BG_BASE })
                    .stroke(Stroke::new(
                        1.0_f32,
                        if active {
                            theme::BORDER_HIGH
                        } else {
                            BORDER_SUBTLE
                        },
                    ))
                    .corner_radius(CornerRadius::ZERO)
                    .min_size(Vec2::new(0.0, 19.0)),
                )
                .clicked()
                && !active
            {
                state.unattend.windust_mode = mode;
                *form_changed = true;
            }
        }
    });

    ui.add_space(4.0);
    match state.unattend.windust_mode {
        UnattendWindustMode::OfflineUsb => {
            nfo_input_row(
                ui,
                "PROFILE",
                &mut state.unattend.embedded_profile_id,
                "safe-debloat",
                enabled,
                form_changed,
            );
            ui.add(
                egui::Label::new(
                    RichText::new(tr(
                        lang,
                        "Runs windust.exe from USB installation media on first logon (100% offline).",
                        "Ejecuta windust.exe desde el USB de instalacion al primer inicio (100% offline).",
                    ))
                    .font(FontId::new(9.5, FontFamily::Monospace))
                    .color(TEXT_MUTED),
                )
                .wrap(),
            );
        }
        UnattendWindustMode::Sha256Url => {
            nfo_input_row(
                ui,
                "HTTPS URL",
                &mut state.unattend.url_input,
                "https://github.com/...",
                enabled,
                form_changed,
            );
            nfo_input_row(
                ui,
                "SHA-256",
                &mut state.unattend.sha256_input,
                "64-char hex digest",
                enabled,
                form_changed,
            );
            nfo_input_row(
                ui,
                "PROFILE",
                &mut state.unattend.url_profile_id,
                "safe-debloat",
                enabled,
                form_changed,
            );
        }
        UnattendWindustMode::None => {
            ui.label(
                RichText::new("No FirstLogon WinDust bootstrap command scheduled.")
                    .font(FontId::new(9.8, FontFamily::Monospace))
                    .color(TEXT_MUTED),
            );
        }
    }

    ui.add_space(6.0);
    theme::console_section_rule(ui, "OUTPUT PATH", None);
    ui.add_space(3.0);

    ui.add_enabled(
        enabled,
        TextEdit::singleline(&mut state.unattend.output_path)
            .desired_width(f32::INFINITY)
            .font(FontId::new(10.5, FontFamily::Monospace)),
    );
    ui.add_space(5.0);

    let can_save = enabled && state.save_autounattend_cmd().is_some();
    if theme::console_button(ui, s.action_save_autounattend, true, can_save).clicked()
        && let Some(cmd) = state.save_autounattend_cmd()
    {
        queue.push(QueuedCmd::new(
            tr(
                lang,
                "Writing autounattend.xml...",
                "Escribiendo autounattend.xml...",
            ),
            cmd,
        ));
    }
}

fn nfo_input_row(
    ui: &mut Ui,
    key: &str,
    value: &mut String,
    hint: &str,
    enabled: bool,
    form_changed: &mut bool,
) {
    let label_w = 104.0_f32;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.allocate_ui_with_layout(
            Vec2::new(label_w, 20.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                let dots = ".".repeat(12_usize.saturating_sub(key.len()).max(1));
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{key}{dots}:"))
                            .font(FontId::new(10.0, FontFamily::Monospace))
                            .color(TEXT_SECONDARY),
                    )
                    .truncate(),
                );
            },
        );
        let resp = ui.add_enabled(
            enabled,
            TextEdit::singleline(value)
                .desired_width(f32::INFINITY)
                .hint_text(hint)
                .font(FontId::new(10.5, FontFamily::Monospace)),
        );
        if resp.changed() {
            *form_changed = true;
        }
    });
    ui.add_space(2.0);
}

fn draw_numbered_xml_preview(ui: &mut Ui, state: &GuiState) {
    let s = i18n::strings(state.lang);

    if let Some(err) = &state.unattend.validation_error {
        theme::console_banner(ui, Tone::Error, s.unattend_validation_error, err);
        ui.add_space(6.0);
    }

    let preview_h = (ui.available_height() - 2.0).max(120.0);
    Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(preview_h);
            ScrollArea::both()
                .id_salt("unattend_xml_preview_scroll")
                .auto_shrink([false, false])
                .max_height(preview_h)
                .show(ui, |ui| {
                    if state.unattend.cached_xml_preview.is_empty() {
                        ui.label(
                            RichText::new(tr(
                                state.lang,
                                "Fix validation errors on the left to preview autounattend.xml.",
                                "Corrige los errores de validacion a la izquierda para previsualizar autounattend.xml.",
                            ))
                            .font(FontId::new(10.5, FontFamily::Monospace))
                            .color(TEXT_MUTED),
                        );
                    } else {
                        for (idx, line) in state.unattend.cached_xml_preview.lines().enumerate() {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{:03} | ", idx + 1))
                                            .font(FontId::new(10.2, FontFamily::Monospace))
                                            .color(TEXT_MUTED),
                                    )
                                    .extend(),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(line)
                                            .font(FontId::new(10.2, FontFamily::Monospace))
                                            .color(TEXT_PRIMARY),
                                    )
                                    .extend(),
                                );
                            });
                        }
                    }
                });
        });
}
