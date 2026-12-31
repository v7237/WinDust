use egui::{
    Align2, CornerRadius, FontFamily, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2,
};
use windust_catalog::CatalogTrustState;
use windust_core::{DriftItem, PlanStep};

use crate::state::GuiState;
use crate::theme::{
    self, BG_BASE, BG_ELEVATED, BG_SURFACE, BORDER_HIGH, BORDER_STRONG, BORDER_SUBTLE, INVERT_BG,
    INVERT_FG, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, Tone,
};

/// Visual node state rendered in ARPANET 1977 monochrome schematic diagrams (`0%` idle CPU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchematicNodeState {
    /// Hollow circle `o` (not engaged in current plan/scan).
    Inactive,
    /// Crisp hollow square `[ ]` (verified / ready).
    Ready,
    /// Solid inverted white square `[#]` (active / applied / carrying steps).
    Active,
    /// Hollow triangle `/_\` (advisory warning / drift detected).
    Warn,
    /// Crossed square `[X]` (blocking check or error).
    Blocked,
}

/// Pure data descriptor for a single node in an ARPANET-style logical schematic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchematicNode {
    pub id: &'static str,
    pub detail: String,
    pub state: SchematicNodeState,
}

/// Computes the 6-node transaction pipeline schematic for `Plan & Apply` (pure data, testable).
#[must_use]
pub fn build_plan_pipeline_nodes(state: &GuiState) -> Vec<SchematicNode> {
    let catalog_detail = match &state.catalog_trust {
        CatalogTrustState::Embedded => "EMBEDDED".to_owned(),
        CatalogTrustState::SignedCache { .. } => "ED25519".to_owned(),
    };

    let (preflight_detail, preflight_state) = match &state.preflight {
        None => ("PENDING".to_owned(), SchematicNodeState::Inactive),
        Some(pf) if pf.has_blocking() => ("BLOCKED".to_owned(), SchematicNodeState::Blocked),
        Some(pf)
            if pf
                .checks
                .iter()
                .any(|c| c.severity == windust_core::CheckSeverity::Warn) =>
        {
            ("WARN".to_owned(), SchematicNodeState::Warn)
        }
        Some(_) => ("PASS".to_owned(), SchematicNodeState::Ready),
    };

    let (prefetch_detail, prefetch_state, ops_detail, ops_state) = match &state.current_plan {
        None => (
            "0 ASSETS".to_owned(),
            SchematicNodeState::Inactive,
            "0 STEPS".to_owned(),
            SchematicNodeState::Inactive,
        ),
        Some(plan) => {
            let portable_count = plan
                .steps
                .iter()
                .filter(|s| {
                    matches!(
                        s,
                        PlanStep::InstallApp { provider, .. }
                            if matches!(provider, windust_core::ResolvedProvider::GitHubRelease)
                    )
                })
                .count();
            let pf_detail = if portable_count > 0 {
                format!("{portable_count} SHA-256")
            } else {
                "OFFLINE".to_owned()
            };
            let pf_st = if portable_count > 0 {
                SchematicNodeState::Active
            } else {
                SchematicNodeState::Ready
            };

            let step_count = plan.steps.len();
            let o_detail = if plan.has_tier1_steps {
                format!("{step_count} [T0+T1]")
            } else {
                format!("{step_count} STEPS")
            };
            let o_st = if step_count == 0 {
                SchematicNodeState::Inactive
            } else if plan.has_tier1_steps {
                SchematicNodeState::Warn
            } else {
                SchematicNodeState::Active
            };
            (pf_detail, pf_st, o_detail, o_st)
        }
    };

    let wal_detail = if state.selected_app_presets.is_empty() {
        "ATOMIC".to_owned()
    } else {
        "ATOMIC+BAK".to_owned()
    };

    let active_sessions = state.active_session_count();
    let (rb_detail, rb_state) = if active_sessions > 0 {
        (
            format!("{active_sessions} LIFO"),
            SchematicNodeState::Active,
        )
    } else {
        ("STANDBY".to_owned(), SchematicNodeState::Ready)
    };

    vec![
        SchematicNode {
            id: "CATALOG",
            detail: catalog_detail,
            state: SchematicNodeState::Ready,
        },
        SchematicNode {
            id: "PREFLIGHT",
            detail: preflight_detail,
            state: preflight_state,
        },
        SchematicNode {
            id: "PREFETCH",
            detail: prefetch_detail,
            state: prefetch_state,
        },
        SchematicNode {
            id: "WAL",
            detail: wal_detail,
            state: SchematicNodeState::Ready,
        },
        SchematicNode {
            id: "OS OPS",
            detail: ops_detail,
            state: ops_state,
        },
        SchematicNode {
            id: "ROLLBACK",
            detail: rb_detail,
            state: rb_state,
        },
    ]
}

/// Computes the 6-branch live subsystem audit topology for `Doctor` (pure data, testable).
#[must_use]
pub fn build_doctor_topology_nodes(state: &GuiState) -> Vec<SchematicNode> {
    let mut reg_drift = 0usize;
    let mut svc_drift = 0usize;
    let mut task_drift = 0usize;
    let mut net_pwr_drift = 0usize;
    let mut preset_app_drift = 0usize;
    let mut tier1_drift = 0usize;

    if let Some(report) = &state.doctor_report {
        for item in &report.items {
            match item {
                DriftItem::RegistryPolicy { .. }
                | DriftItem::Ifeo { .. }
                | DriftItem::Autostart { .. } => reg_drift += 1,
                DriftItem::Service { .. } => svc_drift += 1,
                DriftItem::ScheduledTask { .. } => task_drift += 1,
                DriftItem::PowerScheme { .. } | DriftItem::Dns { .. } => net_pwr_drift += 1,
                DriftItem::AppPreset { .. } | DriftItem::ManagedAppMissing { .. } => {
                    preset_app_drift += 1
                }
                DriftItem::AppxPackage { .. } | DriftItem::OptionalFeature { .. } => {
                    tier1_drift += 1
                }
            }
        }
    }

    let scanned = state.doctor_report.is_some();
    let active_sessions = state.active_session_count();

    let node_for = |id: &'static str, count: usize| -> SchematicNode {
        if !scanned {
            SchematicNode {
                id,
                detail: "UNSCANNED".to_owned(),
                state: SchematicNodeState::Inactive,
            }
        } else if count > 0 {
            SchematicNode {
                id,
                detail: format!("{count} DRIFT"),
                state: SchematicNodeState::Warn,
            }
        } else if active_sessions > 0 {
            SchematicNode {
                id,
                detail: "ALIGNED".to_owned(),
                state: SchematicNodeState::Ready,
            }
        } else {
            SchematicNode {
                id,
                detail: "IDLE".to_owned(),
                state: SchematicNodeState::Inactive,
            }
        }
    };

    vec![
        node_for("REGISTRY", reg_drift),
        node_for("SERVICES", svc_drift),
        node_for("TASKS", task_drift),
        node_for("PWR/DNS", net_pwr_drift),
        node_for("APPS/CFG", preset_app_drift),
        node_for("TIER-1", tier1_drift),
    ]
}

/// Renders the static ARPANET 1977 logical execution pipeline across the top of `Plan & Apply`.
/// Strictly 0% idle CPU: painted once per normal UI frame with zero timers or animations.
pub fn draw_plan_pipeline_schematic(ui: &mut Ui, state: &GuiState) {
    let nodes = build_plan_pipeline_nodes(state);
    let title = "ARPANET LOGICAL MAP // TRANSACTION PIPELINE";
    let right_tag = if state
        .current_plan
        .as_ref()
        .is_some_and(|p| p.requires_admin)
    {
        "[ADMIN PATH]"
    } else {
        "[USER PATH]"
    };
    let alert_tone = if state
        .preflight
        .as_ref()
        .is_some_and(windust_core::PreflightReport::has_blocking)
    {
        Tone::Error
    } else {
        Tone::Neutral
    };
    draw_horizontal_bus_schematic(ui, title, right_tag, &nodes, alert_tone);
}

/// Renders the static ARPANET 1977 live audit topology inside `Doctor`
/// (with an ACiD NFO double-line alert frame whenever drift is detected).
pub fn draw_doctor_topology_schematic(ui: &mut Ui, state: &GuiState) {
    let nodes = build_doctor_topology_nodes(state);
    let title = "ARPANET LOGICAL MAP // WAL vs HOST AUDIT TOPOLOGY";
    let right_tag = match &state.drift_guard_status {
        Some(dg) if dg.enabled && dg.auto_fix => "[GUARD: AUTO-FIX]",
        Some(dg) if dg.enabled => "[GUARD: NOTIFY]",
        _ => "[GUARD: OFF]",
    };
    let alert_tone = if state.drift_count() > 0 {
        Tone::Warn
    } else {
        Tone::Neutral
    };
    draw_horizontal_bus_schematic(ui, title, right_tag, &nodes, alert_tone);
}

fn draw_horizontal_bus_schematic(
    ui: &mut Ui,
    title: &str,
    right_tag: &str,
    nodes: &[SchematicNode],
    alert_tone: Tone,
) {
    let border = if alert_tone.uses_double_border() {
        BORDER_HIGH
    } else {
        BORDER_STRONG
    };
    let resp = Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;

            // Top schematic header bar matching `console_pane`
            Frame::new()
                .fill(BG_SURFACE)
                .corner_radius(CornerRadius::ZERO)
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("[ {title} ]"))
                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                    .color(TEXT_BRIGHT)
                                    .strong(),
                            )
                            .extend(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(right_tag)
                                        .font(FontId::new(9.5, FontFamily::Monospace))
                                        .color(TEXT_SECONDARY),
                                )
                                .extend(),
                            );
                        });
                    });
                });

            theme::console_separator(ui);

            Frame::new()
                .fill(BG_BASE)
                .corner_radius(CornerRadius::ZERO)
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    let width = ui.available_width().max(320.0);
                    let height = 64.0_f32;
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());

                    if ui.is_rect_visible(rect) && !nodes.is_empty() {
                        let p = ui.painter();
                        let count = nodes.len();
                        let slot_w = rect.width() / (count as f32);
                        let box_w = (slot_w - 10.0).clamp(62.0, 122.0);
                        let box_h = 30.0_f32;
                        let bus_y = rect.top() + 9.0;
                        let box_top = rect.top() + 20.0;

                        let first_x = rect.left() + slot_w * 0.5;
                        let last_x = rect.right() - slot_w * 0.5;

                        // Main orthogonal ARPANET horizontal trunk bus
                        p.line_segment(
                            [Pos2::new(first_x, bus_y), Pos2::new(last_x, bus_y)],
                            Stroke::new(1.0_f32, BORDER_STRONG),
                        );

                        let id_font = FontId::new(9.5, FontFamily::Monospace);
                        let detail_font = FontId::new(8.5, FontFamily::Monospace);

                        for (idx, node) in nodes.iter().enumerate() {
                            let cx = rect.left() + slot_w * (idx as f32 + 0.5);

                            // Orthogonal drop line from trunk bus to node box
                            p.line_segment(
                                [Pos2::new(cx, bus_y), Pos2::new(cx, box_top)],
                                Stroke::new(1.0_f32, BORDER_STRONG),
                            );

                            // Node glyph directly on trunk junction (ARPANET IMP/TIP marker)
                            draw_node_glyph(p, Pos2::new(cx, bus_y), node.state);

                            // Rectilinear node box
                            let node_rect = Rect::from_min_size(
                                Pos2::new(cx - box_w * 0.5, box_top),
                                Vec2::new(box_w, box_h),
                            );

                            let (fill, node_border, id_color, detail_color) = match node.state {
                                SchematicNodeState::Active => {
                                    (INVERT_BG, BORDER_HIGH, INVERT_FG, INVERT_FG)
                                }
                                SchematicNodeState::Blocked => {
                                    (BG_ELEVATED, BORDER_HIGH, TEXT_BRIGHT, TEXT_PRIMARY)
                                }
                                SchematicNodeState::Warn => {
                                    (BG_ELEVATED, BORDER_HIGH, TEXT_BRIGHT, TEXT_SECONDARY)
                                }
                                SchematicNodeState::Ready => {
                                    (BG_SURFACE, BORDER_STRONG, TEXT_PRIMARY, TEXT_SECONDARY)
                                }
                                SchematicNodeState::Inactive => {
                                    (BG_BASE, BORDER_SUBTLE, TEXT_MUTED, TEXT_MUTED)
                                }
                            };

                            p.rect_filled(node_rect, CornerRadius::ZERO, fill);
                            p.rect_stroke(
                                node_rect,
                                CornerRadius::ZERO,
                                Stroke::new(1.0_f32, node_border),
                                StrokeKind::Inside,
                            );
                            if matches!(
                                node.state,
                                SchematicNodeState::Warn | SchematicNodeState::Blocked
                            ) {
                                p.rect_stroke(
                                    node_rect.shrink(2.0),
                                    CornerRadius::ZERO,
                                    Stroke::new(1.0_f32, BORDER_STRONG),
                                    StrokeKind::Inside,
                                );
                            }

                            p.text(
                                Pos2::new(cx, node_rect.top() + 9.0),
                                Align2::CENTER_CENTER,
                                node.id,
                                id_font.clone(),
                                id_color,
                            );
                            p.text(
                                Pos2::new(cx, node_rect.bottom() - 8.5),
                                Align2::CENTER_CENTER,
                                &node.detail,
                                detail_font.clone(),
                                detail_color,
                            );
                        }

                        // Bottom ARPANET-style symbol legend
                        let legend_y = rect.bottom() - 5.0;
                        let legend_font = FontId::new(8.5, FontFamily::Monospace);
                        let items = [
                            (SchematicNodeState::Inactive, "IDLE"),
                            (SchematicNodeState::Ready, "READY"),
                            (SchematicNodeState::Active, "ACTIVE"),
                            (SchematicNodeState::Warn, "WARN/DRIFT"),
                            (SchematicNodeState::Blocked, "BLOCKED"),
                        ];
                        let mut lx = rect.left() + 6.0;
                        for (st, label) in items {
                            draw_node_glyph(p, Pos2::new(lx, legend_y), st);
                            p.text(
                                Pos2::new(lx + 9.0, legend_y),
                                Align2::LEFT_CENTER,
                                label,
                                legend_font.clone(),
                                TEXT_MUTED,
                            );
                            lx += 22.0 + (label.len() as f32) * 5.6;
                        }
                    }
                });
        });

    theme::paint_double_border_if_alert(ui, resp.response.rect, alert_tone);
}

fn draw_node_glyph(p: &egui::Painter, center: Pos2, state: SchematicNodeState) {
    // Clear bus line behind glyph for crisp ARPANET contrast
    p.rect_filled(
        Rect::from_center_size(center, Vec2::splat(9.0)),
        CornerRadius::ZERO,
        BG_BASE,
    );
    match state {
        SchematicNodeState::Inactive => {
            p.circle_stroke(center, 3.6, Stroke::new(1.1_f32, TEXT_MUTED));
        }
        SchematicNodeState::Ready => {
            let r = Rect::from_center_size(center, Vec2::splat(7.0));
            p.rect_stroke(
                r,
                CornerRadius::ZERO,
                Stroke::new(1.2_f32, TEXT_PRIMARY),
                StrokeKind::Inside,
            );
        }
        SchematicNodeState::Active => {
            let r = Rect::from_center_size(center, Vec2::splat(7.5));
            p.rect_filled(r, CornerRadius::ZERO, INVERT_BG);
        }
        SchematicNodeState::Warn => {
            let pts = [
                Pos2::new(center.x, center.y - 4.2),
                Pos2::new(center.x + 4.2, center.y + 3.4),
                Pos2::new(center.x - 4.2, center.y + 3.4),
                Pos2::new(center.x, center.y - 4.2),
            ];
            for seg in pts.windows(2) {
                p.line_segment([seg[0], seg[1]], Stroke::new(1.2_f32, BORDER_HIGH));
            }
        }
        SchematicNodeState::Blocked => {
            let r = Rect::from_center_size(center, Vec2::splat(7.5));
            p.rect_stroke(
                r,
                CornerRadius::ZERO,
                Stroke::new(1.2_f32, BORDER_HIGH),
                StrokeKind::Inside,
            );
            p.line_segment(
                [r.left_top(), r.right_bottom()],
                Stroke::new(1.1_f32, BORDER_HIGH),
            );
            p.line_segment(
                [r.right_top(), r.left_bottom()],
                Stroke::new(1.1_f32, BORDER_HIGH),
            );
            let _ = Shape::Noop;
        }
    }
}
