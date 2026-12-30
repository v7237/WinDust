use egui::{
    Align, Button, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea,
    Stroke, TextEdit, Ui,
};
use windust_core::i18n;

use crate::present::tr;
use crate::state::{GuiState, UnattendWindustMode};
use crate::theme::{
    self, ACCENT, ACCENT_BORDER, ACCENT_TINT, BG_BASE, BG_SURFACE, BORDER_SUBTLE, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};
use crate::views::QueuedCmd;

/// Header actions for the `Unattend Builder` view (Save `autounattend.xml` + Copy XML).
pub fn draw_header_actions(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let s = i18n::strings(state.lang);
    let busy = state.is_busy();
    let can_save = !busy && state.save_autounattend_cmd().is_some();

    if theme::primary_button(ui, s.action_save_autounattend, can_save).clicked()
        && let Some(cmd) = state.save_autounattend_cmd()
    {
        queue.push(QueuedCmd::new(
            tr(
                state.lang,
                "Writing autounattend.xml...",
                "Escribiendo autounattend.xml...",
            ),
            cmd,
        ));
    }

    let can_copy = !state.unattend.cached_xml_preview.is_empty();
    if theme::secondary_button(ui, tr(state.lang, "Copy XML", "Copiar XML"), can_copy).clicked() {
        ui.ctx()
            .copy_text(state.unattend.cached_xml_preview.clone());
    }
}

/// Main body for the `Unattend Builder` view:
/// Left column: validated `UnattendConfig` form + Save controls.
/// Right column: deterministic live preview of `autounattend.xml` (regenerated ONLY on form edit).
pub fn draw(ui: &mut Ui, state: &mut GuiState, queue: &mut Vec<QueuedCmd>) {
    let s = i18n::strings(state.lang);
    let wide = ui.available_width() >= 760.0;

    // Top note banner (strictly standalone XML; never mutates ISO/WIM).
    theme::banner_frame(Tone::Accent).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            theme::pill_badge(ui, "STANDALONE XML", Tone::Accent);
            ui.label(
                RichText::new(s.unattend_subtitle_note)
                    .size(11.8)
                    .color(TEXT_PRIMARY),
            );
        });
    });

    if let Some(save_notice) = &state.unattend.last_save_notice {
        ui.add_space(8.0);
        theme::banner_frame(save_notice.tone).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(&save_notice.message)
                    .size(11.8)
                    .color(save_notice.tone.fg()),
            );
        });
    }

    ui.add_space(10.0);

    let mut form_changed = false;

    if wide {
        let left_width = 380.0_f32;
        let right_width = (ui.available_width() - left_width - 12.0).max(280.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::Vec2::new(left_width, ui.available_height()),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ScrollArea::vertical()
                        .id_salt("unattend_form_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            draw_config_form(ui, state, queue, &mut form_changed);
                        });
                },
            );

            ui.add_space(12.0);

            ui.allocate_ui_with_layout(
                egui::Vec2::new(right_width, ui.available_height()),
                Layout::top_down(Align::LEFT),
                |ui| {
                    draw_xml_preview(ui, state);
                },
            );
        });
    } else {
        ScrollArea::vertical()
            .id_salt("unattend_stacked_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                draw_config_form(ui, state, queue, &mut form_changed);
                ui.add_space(10.0);
                draw_xml_preview(ui, state);
            });
    }

    // Strict 0% idle CPU invariant: regenerate XML ONLY when a form input changed.
    if form_changed {
        state.rebuild_unattend_preview();
    }
}

fn draw_config_form(
    ui: &mut Ui,
    state: &mut GuiState,
    queue: &mut Vec<QueuedCmd>,
    form_changed: &mut bool,
) {
    let lang = state.lang;
    let s = i18n::strings(lang);
    let enabled = !state.is_busy();

    // 1. Account & System Locale fields.
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_header(ui, s.header_unattend, None);
        ui.add_space(8.0);

        form_text_row(
            ui,
            s.unattend_username,
            &mut state.unattend.config.username,
            "User",
            enabled,
            form_changed,
        );
        form_text_row(
            ui,
            s.unattend_computer_name,
            &mut state.unattend.config.computer_name,
            "WINDUST-PC",
            enabled,
            form_changed,
        );
        form_text_row(
            ui,
            s.unattend_ui_language,
            &mut state.unattend.config.ui_language,
            "en-US",
            enabled,
            form_changed,
        );
        form_text_row(
            ui,
            s.unattend_input_locale,
            &mut state.unattend.config.input_locale,
            "en-US",
            enabled,
            form_changed,
        );
        form_text_row(
            ui,
            s.unattend_time_zone,
            &mut state.unattend.config.time_zone,
            "UTC",
            enabled,
            form_changed,
        );

        ui.add_space(6.0);
        theme::hairline_divider(ui);
        ui.add_space(6.0);

        // Opt-in hardware check bypasses (LabConfig for VMs / legacy test hardware).
        theme::row_frame(state.unattend.config.bypass_hw_checks).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(s.unattend_bypass_hw)
                            .size(12.0)
                            .color(TEXT_PRIMARY)
                            .strong(),
                    );
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "Opt-in LabConfig registry flags (BypassTPMCheck / BypassSecureBootCheck / BypassRAMCheck) for VMs or legacy hardware testing.",
                            "Banderas opcionales LabConfig (BypassTPMCheck / BypassSecureBootCheck / BypassRAMCheck) para VMs o hardware antiguo.",
                        ))
                        .size(10.8)
                        .color(TEXT_MUTED),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::toggle_switch(
                        ui,
                        &mut state.unattend.config.bypass_hw_checks,
                        enabled,
                    )
                    .changed()
                    {
                        *form_changed = true;
                    }
                });
            });
        });
    });

    ui.add_space(10.0);

    // 2. WinDust FirstLogon bootstrap mode.
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_header(ui, s.unattend_source_label, None);
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [
                (UnattendWindustMode::OfflineUsb, s.unattend_source_usb),
                (UnattendWindustMode::Sha256Url, s.unattend_source_url),
                (UnattendWindustMode::None, s.unattend_source_none),
            ] {
                let active = state.unattend.windust_mode == mode;
                let fill = if active { ACCENT_TINT } else { BG_SURFACE };
                let border = if active { ACCENT_BORDER } else { BORDER_SUBTLE };
                let text = if active { ACCENT } else { TEXT_SECONDARY };
                if ui
                    .add_enabled(
                        enabled,
                        Button::new(RichText::new(label).size(11.3).color(text))
                            .fill(fill)
                            .stroke(Stroke::new(1.0_f32, border))
                            .corner_radius(CornerRadius::same(5)),
                    )
                    .clicked()
                    && !active
                {
                    state.unattend.windust_mode = mode;
                    *form_changed = true;
                }
            }
        });

        ui.add_space(8.0);

        match state.unattend.windust_mode {
            UnattendWindustMode::OfflineUsb => {
                form_text_row(
                    ui,
                    s.unattend_profile_label,
                    &mut state.unattend.embedded_profile_id,
                    "safe-debloat",
                    enabled,
                    form_changed,
                );
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Runs windust.exe directly from installation USB media with the selected profile on first logon (100% offline).",
                        "Ejecuta windust.exe directamente desde el USB de instalacion con el perfil seleccionado al primer inicio (100% sin conexion).",
                    ))
                    .size(10.8)
                    .color(TEXT_MUTED),
                );
            }
            UnattendWindustMode::Sha256Url => {
                form_text_row(
                    ui,
                    s.unattend_url_label,
                    &mut state.unattend.url_input,
                    "https://github.com/<owner>/<repo>/releases/download/...",
                    enabled,
                    form_changed,
                );
                form_text_row(
                    ui,
                    s.unattend_sha256_label,
                    &mut state.unattend.sha256_input,
                    "64-character SHA-256 hex digest",
                    enabled,
                    form_changed,
                );
                form_text_row(
                    ui,
                    s.unattend_profile_label,
                    &mut state.unattend.url_profile_id,
                    "safe-debloat",
                    enabled,
                    form_changed,
                );
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Downloads windust.exe only over HTTPS from github.com / *.githubusercontent.com and verifies the exact SHA-256 hash before running.",
                        "Descarga windust.exe solo por HTTPS desde github.com / *.githubusercontent.com y verifica el SHA-256 exacto antes de ejecutar.",
                    ))
                    .size(10.8)
                    .color(TEXT_MUTED),
                );
            }
            UnattendWindustMode::None => {
                ui.label(
                    RichText::new(tr(
                        lang,
                        "No FirstLogon WinDust command will be scheduled in autounattend.xml.",
                        "No se programara ningun comando de WinDust en FirstLogon dentro de autounattend.xml.",
                    ))
                    .size(11.0)
                    .color(TEXT_MUTED),
                );
            }
        }
    });

    ui.add_space(10.0);

    // 3. Atomic Save output path card.
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_header(ui, s.unattend_output_path, None);
        ui.add_space(6.0);

        ui.add_enabled(
            enabled,
            TextEdit::singleline(&mut state.unattend.output_path)
                .desired_width(f32::INFINITY)
                .font(egui::TextStyle::Monospace),
        );
        ui.add_space(8.0);

        let can_save = enabled && state.save_autounattend_cmd().is_some();
        ui.horizontal(|ui| {
            if theme::primary_button(ui, s.action_save_autounattend, can_save).clicked()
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
        });
    });
}

fn draw_xml_preview(ui: &mut Ui, state: &GuiState) {
    let s = i18n::strings(state.lang);

    if let Some(err) = &state.unattend.validation_error {
        theme::banner_frame(Tone::Error).show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::section_header(ui, s.unattend_validation_error, None);
            ui.add_space(4.0);
            ui.label(RichText::new(err).size(12.0).color(Tone::Error.fg()));
        });
        ui.add_space(8.0);
    }

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let line_count = state.unattend.cached_xml_preview.lines().count();
        let meta = format!("{line_count} line(s)");
        theme::section_header(ui, s.unattend_preview_label, Some(&meta));
        ui.add_space(6.0);

        let preview_height = (ui.available_height() - 12.0).max(260.0);
        Frame::new()
            .fill(BG_BASE)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(preview_height);
                ScrollArea::both()
                    .id_salt("unattend_xml_preview_scroll")
                    .auto_shrink([false, false])
                    .max_height(preview_height)
                    .show(ui, |ui| {
                        if state.unattend.cached_xml_preview.is_empty() {
                            ui.label(
                                RichText::new(tr(
                                    state.lang,
                                    "Fix validation errors on the left to preview autounattend.xml.",
                                    "Corrige los errores de validacion a la izquierda para previsualizar autounattend.xml.",
                                ))
                                .font(FontId::new(11.2, FontFamily::Monospace))
                                .color(TEXT_MUTED),
                            );
                        } else {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&state.unattend.cached_xml_preview)
                                        .font(FontId::new(11.0, FontFamily::Monospace))
                                        .color(TEXT_PRIMARY),
                                )
                                .selectable(true),
                            );
                        }
                    });
            });
    });
}

fn form_text_row(
    ui: &mut Ui,
    label: &str,
    value: &mut String,
    hint: &str,
    enabled: bool,
    form_changed: &mut bool,
) {
    ui.label(
        RichText::new(label)
            .size(11.3)
            .color(TEXT_SECONDARY)
            .strong(),
    );
    ui.add_space(2.0);
    let resp = ui.add_enabled(
        enabled,
        TextEdit::singleline(value)
            .desired_width(f32::INFINITY)
            .hint_text(hint)
            .font(egui::TextStyle::Monospace),
    );
    if resp.changed() {
        *form_changed = true;
    }
    ui.add_space(6.0);
}
