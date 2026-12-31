use std::collections::HashSet;
use std::path::PathBuf;

use crossterm::event::KeyCode;
use windust_catalog::{
    AppEntry, Catalog, CatalogTrustState, SCHEMA_VERSION, TweakId, UserProfileFile,
    save_user_profile,
};
use windust_core::i18n::{self, Lang};
use windust_core::{
    AppPresetId, ApplyOptions, DoctorReport, DriftGuardStatus, Engine, ExecutionPlan, JournalEntry,
    JournalSession, LiveItemState, LiveStateSnapshot, PlanOptions, PlanSource, PreflightOptions,
    PreflightReport, RollbackTarget, SessionSummary, StatusReport, WinDustPaths,
};
use windust_winops::{
    DnsPreset, InstallProbe, OptimizationSafety, OptimizationTier, PowerSchemePreset,
    SystemBackend, all_optimizations, optimization_ids_for_tweak,
};

use crate::commands::{LiveStateSummary, format_opt_reg, format_tier_badge};

const PAGE_STEP: usize = 10;

/// Four tabs of the WinDust TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Catalog = 0,
    PlanApply = 1,
    Doctor = 2,
    Rollback = 3,
}

impl Tab {
    pub const ALL: [Self; 4] = [Self::Catalog, Self::PlanApply, Self::Doctor, Self::Rollback];

    #[must_use]
    pub const fn title(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Catalog, Lang::En) => "[1] CATALOG",
            (Self::PlanApply, Lang::En) => "[2] PLAN & APPLY",
            (Self::Doctor, Lang::En) => "[3] DOCTOR",
            (Self::Rollback, Lang::En) => "[4] ROLLBACK",
            (Self::Catalog, Lang::Es) => "[1] CATALOGO",
            (Self::PlanApply, Lang::Es) => "[2] PLAN/APLICAR",
            (Self::Doctor, Lang::Es) => "[3] DOCTOR",
            (Self::Rollback, Lang::Es) => "[4] REVERTIR",
        }
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Catalog => Self::PlanApply,
            Self::PlanApply => Self::Doctor,
            Self::Doctor => Self::Rollback,
            Self::Rollback => Self::Catalog,
        }
    }

    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::Catalog => Self::Rollback,
            Self::PlanApply => Self::Catalog,
            Self::Doctor => Self::PlanApply,
            Self::Rollback => Self::Doctor,
        }
    }
}

/// View filter for Tab 1 (Catalog).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CatalogFilter {
    #[default]
    All,
    Optimizations,
    Apps,
    Presets,
    DriftedOrCustom,
}

impl CatalogFilter {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Optimizations,
            Self::Optimizations => Self::Apps,
            Self::Apps => Self::Presets,
            Self::Presets => Self::DriftedOrCustom,
            Self::DriftedOrCustom => Self::All,
        }
    }

    #[must_use]
    pub const fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::All, Lang::En) => "ALL",
            (Self::Optimizations, Lang::En) => "OPTS",
            (Self::Apps, Lang::En) => "APPS",
            (Self::Presets, Lang::En) => "PRESETS",
            (Self::DriftedOrCustom, Lang::En) => "DRIFT/CUSTOM",
            (Self::All, Lang::Es) => "TODO",
            (Self::Optimizations, Lang::Es) => "OPTS",
            (Self::Apps, Lang::Es) => "APPS",
            (Self::Presets, Lang::Es) => "PRESETS",
            (Self::DriftedOrCustom, Lang::Es) => "DERIVA/PERS",
        }
    }
}

/// Interactive catalog item row in Tab 1 (optimization, application, or cohesion preset).
#[derive(Debug, Clone)]
pub enum CatalogRow {
    Optimization {
        id: &'static str,
        category_title: &'static str,
        title: &'static str,
        description: &'static str,
        safety: OptimizationSafety,
        tier: OptimizationTier,
        requires_admin: bool,
        live_state: LiveItemState,
        live_detail: String,
    },
    App {
        id: String,
        name: String,
        category_title: &'static str,
        tier_badge: &'static str,
        description: String,
        probe: InstallProbe,
    },
    Preset {
        id: AppPresetId,
        title: &'static str,
        description: &'static str,
    },
}

/// Complete state of the 4-tab `ratatui` TUI backed directly by `windust_core::Engine`.
pub struct TuiApp<'a> {
    pub engine: Engine<'a>,
    pub active_tab: Tab,
    pub should_quit: bool,
    pub lang: Lang,
    pub catalog_trust: CatalogTrustState,
    pub is_elevated: bool,

    // Tab 1: Profiles, Live State, Catalog, Power/DNS/Presets
    pub profile_ids: Vec<String>,
    pub selected_profile_idx: usize,
    pub selected_apps: HashSet<String>,
    pub selected_optimizations: HashSet<String>,
    pub selected_tweaks: HashSet<TweakId>,
    pub ifeo_taskmgr_app: Option<String>,
    pub power_scheme: Option<PowerSchemePreset>,
    pub dns_preset: Option<DnsPreset>,
    pub selected_presets: HashSet<AppPresetId>,
    pub catalog_filter: CatalogFilter,
    pub live_snapshot: Option<LiveStateSnapshot>,
    pub live_summary: LiveStateSummary,
    pub catalog_rows: Vec<CatalogRow>,
    pub catalog_cursor: usize,

    // Tab 2: Plan & Apply
    pub skip_restore_point: bool,
    pub allow_tier1: bool,
    pub current_plan: Option<ExecutionPlan>,
    pub plan_error: Option<String>,
    pub current_preflight: PreflightReport,
    pub plan_cursor: usize,
    pub last_apply_progress_pct: u16,
    pub pending_default_apps_offer: bool,

    // Tab 3: Doctor & Drift Guard
    pub doctor_report: Option<DoctorReport>,
    pub drift_guard_status: Option<DriftGuardStatus>,
    pub doctor_cursor: usize,

    // Tab 4: Rollback & WAL History Inspector
    pub status_report: Option<StatusReport>,
    pub history_rows: Vec<SessionSummary>,
    pub history_cursor: usize,
    pub selected_session_detail: Option<JournalSession>,

    // Footer status message
    pub status_message: String,
}

impl<'a> TuiApp<'a> {
    #[cfg(test)]
    #[must_use]
    pub fn new(backend: &'a dyn SystemBackend, catalog: &'a Catalog, paths: WinDustPaths) -> Self {
        Self::with_context(
            backend,
            catalog,
            paths,
            CatalogTrustState::Embedded,
            Lang::En,
        )
    }

    #[must_use]
    pub fn with_context(
        backend: &'a dyn SystemBackend,
        catalog: &'a Catalog,
        paths: WinDustPaths,
        catalog_trust: CatalogTrustState,
        lang: Lang,
    ) -> Self {
        let engine = Engine::new(backend, catalog, paths);
        let profile_ids: Vec<String> = catalog.profiles.iter().map(|p| p.id.clone()).collect();
        let default_idx = profile_ids
            .iter()
            .position(|id| id == "stable")
            .unwrap_or(0);

        let initial_preflight = engine.preflight(None, PreflightOptions::default());
        let is_elevated = backend.inspector().is_elevated().unwrap_or(false);

        let mut app = Self {
            engine,
            active_tab: Tab::Catalog,
            should_quit: false,
            lang,
            catalog_trust,
            is_elevated,
            profile_ids,
            selected_profile_idx: default_idx,
            selected_apps: HashSet::new(),
            selected_optimizations: HashSet::new(),
            selected_tweaks: HashSet::new(),
            ifeo_taskmgr_app: None,
            power_scheme: None,
            dns_preset: None,
            selected_presets: HashSet::new(),
            catalog_filter: CatalogFilter::All,
            live_snapshot: None,
            live_summary: LiveStateSummary {
                total: 0,
                windows_default: 0,
                windust_applied: 0,
                user_custom: 0,
                drifted: 0,
            },
            catalog_rows: Vec::new(),
            catalog_cursor: 0,
            skip_restore_point: false,
            allow_tier1: false,
            current_plan: None,
            plan_error: None,
            current_preflight: initial_preflight,
            plan_cursor: 0,
            last_apply_progress_pct: 0,
            pending_default_apps_offer: false,
            doctor_report: None,
            drift_guard_status: None,
            doctor_cursor: 0,
            status_report: None,
            history_rows: Vec::new(),
            history_cursor: 0,
            selected_session_detail: None,
            status_message: Self::ready_message(lang),
        };

        app.load_selected_profile();
        app.refresh_catalog_probes();
        app.refresh_plan();
        app.refresh_doctor();
        app.refresh_status();
        app.status_message = Self::ready_message(lang);
        app
    }

    fn ready_message(lang: Lang) -> String {
        match lang {
            Lang::En => {
                "Ready. [Space] toggle | [p] profile | [v] filter | [w] power | [n] DNS | [g] EN/ES"
                    .to_owned()
            }
            Lang::Es => {
                "Listo. [Space] alternar | [p] perfil | [v] filtro | [w] energia | [n] DNS | [g] EN/ES"
                    .to_owned()
            }
        }
    }

    #[must_use]
    pub fn selected_profile_id(&self) -> &str {
        self.profile_ids
            .get(self.selected_profile_idx)
            .map(String::as_str)
            .unwrap_or("custom")
    }

    /// Returns the filtered indices into `catalog_rows` for the active [`CatalogFilter`].
    #[must_use]
    pub fn visible_catalog_indices(&self) -> Vec<usize> {
        self.catalog_rows
            .iter()
            .enumerate()
            .filter(|(_, row)| match self.catalog_filter {
                CatalogFilter::All => true,
                CatalogFilter::Optimizations => matches!(row, CatalogRow::Optimization { .. }),
                CatalogFilter::Apps => matches!(row, CatalogRow::App { .. }),
                CatalogFilter::Presets => matches!(row, CatalogRow::Preset { .. }),
                CatalogFilter::DriftedOrCustom => matches!(
                    row,
                    CatalogRow::Optimization {
                        live_state: LiveItemState::Drifted | LiveItemState::UserCustom,
                        ..
                    }
                ),
            })
            .map(|(idx, _)| idx)
            .collect()
    }

    /// Returns the currently focused [`CatalogRow`], respecting the active filter.
    #[must_use]
    pub fn focused_catalog_row(&self) -> Option<&CatalogRow> {
        let visible = self.visible_catalog_indices();
        let row_idx = visible.get(self.catalog_cursor).copied()?;
        self.catalog_rows.get(row_idx)
    }

    fn clamp_catalog_cursor(&mut self) {
        let visible_len = self.visible_catalog_indices().len();
        if visible_len == 0 {
            self.catalog_cursor = 0;
        } else if self.catalog_cursor >= visible_len {
            self.catalog_cursor = visible_len - 1;
        }
    }

    pub fn load_selected_profile(&mut self) {
        let profile_id = self.selected_profile_id().to_owned();
        if let Some(profile) = self.engine.catalog().find_profile(&profile_id) {
            self.selected_apps = profile.apps.iter().cloned().collect();
            let mut opts: HashSet<String> = profile.optimizations.iter().cloned().collect();
            for &tweak in &profile.tweaks {
                for id in optimization_ids_for_tweak(tweak) {
                    opts.insert(id.to_owned());
                }
            }
            self.selected_optimizations = opts;
            self.selected_tweaks = profile
                .tweaks
                .iter()
                .copied()
                .filter(|t| matches!(t, TweakId::IfeoTaskmgr))
                .collect();
            self.ifeo_taskmgr_app = profile.ifeo_taskmgr_app.clone();
            self.mark_plan_dirty();
            self.status_message = match self.lang {
                Lang::En => format!(
                    "Loaded profile '{}' ({} apps, {} optimizations).",
                    profile.id,
                    profile.apps.len(),
                    self.selected_optimizations.len()
                ),
                Lang::Es => format!(
                    "Perfil '{}' cargado ({} apps, {} optimizaciones).",
                    profile.id,
                    profile.apps.len(),
                    self.selected_optimizations.len()
                ),
            };
        }
    }

    fn mark_plan_dirty(&mut self) {
        self.last_apply_progress_pct = 0;
        self.pending_default_apps_offer = false;
    }

    pub fn refresh_catalog_probes(&mut self) {
        self.is_elevated = self
            .engine
            .backend()
            .inspector()
            .is_elevated()
            .unwrap_or(false);
        match self
            .engine
            .inspect_live_state_with_probes(self.catalog_trust.clone(), true)
        {
            Ok(snapshot) => {
                self.live_summary = LiveStateSummary::from_snapshot(&snapshot);
                self.live_snapshot = Some(snapshot);
            }
            Err(err) => {
                self.status_message = format!("Live state inspection failed: {err}");
            }
        }

        let optimizations = all_optimizations();
        let mut rows = Vec::with_capacity(
            optimizations.len() + self.engine.catalog().apps.len() + AppPresetId::ALL.len(),
        );
        for opt in optimizations {
            let (live_state, live_detail) = self
                .live_snapshot
                .as_ref()
                .and_then(|snap| snap.optimizations.get(opt.id))
                .map_or_else(
                    || (LiveItemState::WindowsDefault, String::new()),
                    |status| (status.state, status.detail.clone()),
                );
            rows.push(CatalogRow::Optimization {
                id: opt.id,
                category_title: opt.category.title(),
                title: opt.title,
                description: opt.description,
                safety: opt.safety,
                tier: opt.tier(),
                requires_admin: opt.requires_admin(),
                live_state,
                live_detail,
            });
        }
        for app_entry in &self.engine.catalog().apps {
            rows.push(self.build_app_row(app_entry));
        }
        for &preset in AppPresetId::ALL {
            rows.push(CatalogRow::Preset {
                id: preset,
                title: i18n::preset_title(preset, self.lang),
                description: i18n::preset_description(preset, self.lang),
            });
        }
        self.catalog_rows = rows;
        self.clamp_catalog_cursor();
    }

    fn build_app_row(&self, entry: &AppEntry) -> CatalogRow {
        let probe = self
            .live_snapshot
            .as_ref()
            .and_then(|snap| snap.app_probe(&entry.id))
            .cloned()
            .unwrap_or_else(|| self.engine.probe_app(entry));
        CatalogRow::App {
            id: entry.id.clone(),
            name: entry.name.clone(),
            category_title: entry.category.title(),
            tier_badge: format_tier_badge(entry.tier),
            description: entry.description.clone(),
            probe,
        }
    }

    fn ordered_selected_optimizations(&self) -> Vec<String> {
        all_optimizations()
            .iter()
            .filter(|opt| self.selected_optimizations.contains(opt.id))
            .map(|opt| opt.id.to_owned())
            .collect()
    }

    fn ordered_selected_presets(&self) -> Vec<AppPresetId> {
        AppPresetId::ALL
            .iter()
            .copied()
            .filter(|preset| self.selected_presets.contains(preset))
            .collect()
    }

    fn build_plan_source(&self) -> PlanSource {
        let apps: Vec<String> = self
            .engine
            .catalog()
            .apps
            .iter()
            .filter(|a| self.selected_apps.contains(&a.id))
            .map(|a| a.id.clone())
            .collect();
        let tweaks: Vec<TweakId> = self.selected_tweaks.iter().copied().collect();
        let optimizations = self.ordered_selected_optimizations();
        PlanSource::Custom {
            name: self.selected_profile_id().to_owned(),
            apps,
            tweaks,
            optimizations,
            ifeo_taskmgr_app: self.ifeo_taskmgr_app.clone(),
        }
    }

    pub fn refresh_plan(&mut self) {
        let source = self.build_plan_source();
        let opts = PlanOptions {
            skip_restore_point: self.skip_restore_point,
            allow_tier1: self.allow_tier1,
            power_scheme: self.power_scheme,
            dns_preset: self.dns_preset,
            app_presets: self.ordered_selected_presets(),
        };
        match self.engine.plan(&source, &opts) {
            Ok(plan) => {
                self.current_preflight = self.engine.preflight(
                    Some(&plan),
                    PreflightOptions {
                        dry_run: false,
                        ..PreflightOptions::default()
                    },
                );
                let step_len = plan.steps.len();
                self.current_plan = Some(plan);
                self.plan_error = None;
                if step_len == 0 {
                    self.plan_cursor = 0;
                } else if self.plan_cursor >= step_len {
                    self.plan_cursor = step_len - 1;
                }
            }
            Err(err) => {
                self.current_plan = None;
                self.plan_error = Some(err.to_string());
                self.plan_cursor = 0;
                self.current_preflight = self.engine.preflight(None, PreflightOptions::default());
            }
        }
    }

    pub fn refresh_doctor(&mut self) {
        self.drift_guard_status = self.engine.drift_guard_status().ok();
        match self.engine.doctor() {
            Ok(report) => {
                let len = report.items.len();
                self.doctor_report = Some(report);
                if len == 0 {
                    self.doctor_cursor = 0;
                } else if self.doctor_cursor >= len {
                    self.doctor_cursor = len - 1;
                }
            }
            Err(err) => {
                self.status_message = format!("Doctor check failed: {err}");
            }
        }
    }

    pub fn refresh_status(&mut self) {
        match self.engine.status() {
            Ok(report) => {
                let mut rows = report.history.clone();
                rows.reverse(); // newest first for convenient selection
                self.history_rows = rows;
                self.status_report = Some(report);
                if self.history_rows.is_empty() {
                    self.history_cursor = 0;
                } else if self.history_cursor >= self.history_rows.len() {
                    self.history_cursor = self.history_rows.len() - 1;
                }
                self.refresh_selected_session_detail();
            }
            Err(err) => {
                self.status_message = format!("Status refresh failed: {err}");
            }
        }
    }

    pub fn refresh_selected_session_detail(&mut self) {
        self.selected_session_detail = self
            .history_rows
            .get(self.history_cursor)
            .and_then(|summary| self.engine.journal().load_session(&summary.id).ok());
    }

    fn refresh_all_state(&mut self) {
        self.refresh_catalog_probes();
        self.refresh_plan();
        self.refresh_doctor();
        self.refresh_status();
    }

    pub fn handle_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                return;
            }
            KeyCode::Tab => {
                self.active_tab = self.active_tab.next();
                self.on_tab_entered();
                return;
            }
            KeyCode::BackTab => {
                self.active_tab = self.active_tab.prev();
                self.on_tab_entered();
                return;
            }
            KeyCode::Char('1') => {
                self.active_tab = Tab::Catalog;
                self.on_tab_entered();
                return;
            }
            KeyCode::Char('2') => {
                self.active_tab = Tab::PlanApply;
                self.on_tab_entered();
                return;
            }
            KeyCode::Char('3') => {
                self.active_tab = Tab::Doctor;
                self.on_tab_entered();
                return;
            }
            KeyCode::Char('4') => {
                self.active_tab = Tab::Rollback;
                self.on_tab_entered();
                return;
            }
            KeyCode::Char('g') => {
                self.lang = self.lang.toggle();
                self.refresh_preset_row_labels();
                self.status_message = match self.lang {
                    Lang::En => "Language switched to English [EN].".to_owned(),
                    Lang::Es => "Idioma cambiado a Espanol [ES].".to_owned(),
                };
                return;
            }
            _ => {}
        }

        match self.active_tab {
            Tab::Catalog => self.handle_catalog_key(code),
            Tab::PlanApply => self.handle_plan_apply_key(code),
            Tab::Doctor => self.handle_doctor_key(code),
            Tab::Rollback => self.handle_rollback_key(code),
        }
    }

    fn refresh_preset_row_labels(&mut self) {
        for row in &mut self.catalog_rows {
            if let CatalogRow::Preset {
                id,
                title,
                description,
            } = row
            {
                *title = i18n::preset_title(*id, self.lang);
                *description = i18n::preset_description(*id, self.lang);
            }
        }
    }

    fn on_tab_entered(&mut self) {
        match self.active_tab {
            Tab::Catalog => self.clamp_catalog_cursor(),
            Tab::PlanApply => self.refresh_plan(),
            Tab::Doctor => self.refresh_doctor(),
            Tab::Rollback => self.refresh_status(),
        }
    }

    fn handle_catalog_key(&mut self, code: KeyCode) {
        let visible_len = self.visible_catalog_indices().len();
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.catalog_cursor = self.catalog_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if visible_len > 0 && self.catalog_cursor + 1 < visible_len {
                    self.catalog_cursor += 1;
                }
            }
            KeyCode::PageUp => {
                self.catalog_cursor = self.catalog_cursor.saturating_sub(PAGE_STEP);
            }
            KeyCode::PageDown => {
                if visible_len > 0 {
                    self.catalog_cursor = (self.catalog_cursor + PAGE_STEP).min(visible_len - 1);
                }
            }
            KeyCode::Home => {
                self.catalog_cursor = 0;
            }
            KeyCode::End => {
                if visible_len > 0 {
                    self.catalog_cursor = visible_len - 1;
                }
            }
            KeyCode::Left | KeyCode::Char('[') => {
                if !self.profile_ids.is_empty() {
                    self.selected_profile_idx = if self.selected_profile_idx == 0 {
                        self.profile_ids.len() - 1
                    } else {
                        self.selected_profile_idx - 1
                    };
                    self.load_selected_profile();
                    self.refresh_plan();
                }
            }
            KeyCode::Right | KeyCode::Char(']') | KeyCode::Char('p') => {
                if !self.profile_ids.is_empty() {
                    self.selected_profile_idx =
                        (self.selected_profile_idx + 1) % self.profile_ids.len();
                    self.load_selected_profile();
                    self.refresh_plan();
                }
            }
            KeyCode::Char('v') => {
                self.catalog_filter = self.catalog_filter.next();
                self.catalog_cursor = 0;
                self.clamp_catalog_cursor();
                self.status_message = format!(
                    "Filter: {} ({} item(s))",
                    self.catalog_filter.label(self.lang),
                    self.visible_catalog_indices().len()
                );
            }
            KeyCode::Char('w') => {
                self.cycle_power_scheme();
            }
            KeyCode::Char('n') => {
                self.cycle_dns_preset();
            }
            KeyCode::Char(' ') | KeyCode::Enter => {
                self.toggle_current_catalog_row();
                self.mark_plan_dirty();
                self.refresh_plan();
            }
            KeyCode::Char('d') => {
                self.active_tab = Tab::PlanApply;
                self.run_apply_action(true);
            }
            KeyCode::Char('a') => {
                self.active_tab = Tab::PlanApply;
                self.refresh_plan();
                self.status_message = match self.lang {
                    Lang::En => {
                        "Review execution plan & pre-flight checks, then press [a] to apply or [d] for dry-run."
                            .to_owned()
                    }
                    Lang::Es => {
                        "Revisa el plan y verificaciones previas; pulsa [a] para aplicar o [d] para simulacion."
                            .to_owned()
                    }
                };
            }
            KeyCode::Char('e') => {
                self.export_current_profile();
            }
            KeyCode::Char('r') => {
                self.refresh_catalog_probes();
                self.refresh_plan();
                self.status_message = match self.lang {
                    Lang::En => format!(
                        "Refreshed Live State (DEF={} WD={} CUS={} DRF={}) & app probes.",
                        self.live_summary.windows_default,
                        self.live_summary.windust_applied,
                        self.live_summary.user_custom,
                        self.live_summary.drifted
                    ),
                    Lang::Es => format!(
                        "Estado en vivo actualizado (PRED={} WD={} PERS={} DER={}) y apps.",
                        self.live_summary.windows_default,
                        self.live_summary.windust_applied,
                        self.live_summary.user_custom,
                        self.live_summary.drifted
                    ),
                };
            }
            _ => {}
        }
    }

    fn cycle_power_scheme(&mut self) {
        self.power_scheme = match self.power_scheme {
            None => PowerSchemePreset::ALL.first().copied(),
            Some(current) => PowerSchemePreset::ALL
                .iter()
                .position(|&p| p == current)
                .and_then(|idx| PowerSchemePreset::ALL.get(idx + 1).copied()),
        };
        self.mark_plan_dirty();
        self.refresh_plan();
        let label = self.power_scheme.map_or_else(
            || i18n::strings(self.lang).power_none,
            |p| i18n::power_scheme_label(p, self.lang),
        );
        self.status_message = format!("{}: {label}", i18n::strings(self.lang).power_label);
    }

    fn cycle_dns_preset(&mut self) {
        self.dns_preset = match self.dns_preset {
            None => DnsPreset::ALL.first().copied(),
            Some(current) => DnsPreset::ALL
                .iter()
                .position(|&p| p == current)
                .and_then(|idx| DnsPreset::ALL.get(idx + 1).copied()),
        };
        self.mark_plan_dirty();
        self.refresh_plan();
        let label = self.dns_preset.map_or_else(
            || i18n::strings(self.lang).dns_none,
            |d| i18n::dns_preset_label(d, self.lang),
        );
        self.status_message = format!("{}: {label}", i18n::strings(self.lang).dns_label);
    }

    fn toggle_current_catalog_row(&mut self) {
        let Some(row) = self.focused_catalog_row().cloned() else {
            return;
        };
        match row {
            CatalogRow::Optimization { id, .. } => {
                let enabled = if self.selected_optimizations.remove(id) {
                    false
                } else {
                    self.selected_optimizations.insert(id.to_owned());
                    true
                };
                self.status_message = format!(
                    "{} optimization '{id}'.",
                    if enabled { "Selected" } else { "Unselected" }
                );
            }
            CatalogRow::App { id, .. } => {
                let enabled = if self.selected_apps.remove(&id) {
                    false
                } else {
                    self.selected_apps.insert(id.clone());
                    true
                };
                self.status_message = format!(
                    "{} application '{id}'.",
                    if enabled { "Selected" } else { "Unselected" }
                );
            }
            CatalogRow::Preset { id, .. } => {
                let enabled = if self.selected_presets.remove(&id) {
                    false
                } else {
                    self.selected_presets.insert(id);
                    true
                };
                self.status_message = format!(
                    "{} cohesion preset '{}'.",
                    if enabled { "Selected" } else { "Unselected" },
                    id.as_str()
                );
            }
        }
    }

    fn export_current_profile(&mut self) {
        let output_path = PathBuf::from("profile.toml");
        let apps: Vec<String> = self
            .engine
            .catalog()
            .apps
            .iter()
            .filter(|a| self.selected_apps.contains(&a.id))
            .map(|a| a.id.clone())
            .collect();
        let tweaks: Vec<TweakId> = self.selected_tweaks.iter().copied().collect();
        let optimizations = self.ordered_selected_optimizations();

        let profile = UserProfileFile {
            schema_version: SCHEMA_VERSION,
            name: format!("{}-custom", self.selected_profile_id()),
            base_profile: Some(self.selected_profile_id().to_owned()),
            apps,
            tweaks,
            optimizations,
            ifeo_taskmgr_app: self.ifeo_taskmgr_app.clone(),
        };

        match save_user_profile(&output_path, &profile, self.engine.catalog()) {
            Ok(()) => {
                self.status_message = format!("Exported profile.toml to {}", output_path.display());
            }
            Err(err) => {
                self.status_message = format!("Export failed: {err}");
            }
        }
    }

    fn handle_plan_apply_key(&mut self, code: KeyCode) {
        let step_len = self.current_plan.as_ref().map_or(0, |p| p.steps.len());
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.plan_cursor = self.plan_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if step_len > 0 && self.plan_cursor + 1 < step_len {
                    self.plan_cursor += 1;
                }
            }
            KeyCode::PageUp => {
                self.plan_cursor = self.plan_cursor.saturating_sub(PAGE_STEP);
            }
            KeyCode::PageDown => {
                if step_len > 0 {
                    self.plan_cursor = (self.plan_cursor + PAGE_STEP).min(step_len - 1);
                }
            }
            KeyCode::Home => {
                self.plan_cursor = 0;
            }
            KeyCode::End => {
                if step_len > 0 {
                    self.plan_cursor = step_len - 1;
                }
            }
            KeyCode::Char('r') => {
                self.refresh_plan();
                self.status_message = match self.lang {
                    Lang::En => "Refreshed execution plan and pre-flight checks.".to_owned(),
                    Lang::Es => {
                        "Plan de ejecucion y verificaciones previas actualizados.".to_owned()
                    }
                };
            }
            KeyCode::Char('s') => {
                self.skip_restore_point = !self.skip_restore_point;
                self.mark_plan_dirty();
                self.refresh_plan();
                self.status_message = format!(
                    "Skip restore point: {}",
                    if self.skip_restore_point { "ON" } else { "OFF" }
                );
            }
            KeyCode::Char('t') => {
                self.allow_tier1 = !self.allow_tier1;
                self.mark_plan_dirty();
                self.refresh_plan();
                self.status_message = format!(
                    "Allow Tier 1 (Appx / Optional Features): {}",
                    if self.allow_tier1 { "ON" } else { "OFF" }
                );
            }
            KeyCode::Char('d') => {
                self.run_apply_action(true);
            }
            KeyCode::Char('a') => {
                self.run_apply_action(false);
            }
            KeyCode::Char('o') if self.pending_default_apps_offer => {
                self.pending_default_apps_offer = false;
                match self
                    .engine
                    .backend()
                    .inspector()
                    .open_default_apps_settings()
                {
                    Ok(()) => {
                        self.status_message =
                            "Opened Windows Default Apps (ms-settings:defaultapps).".to_owned();
                    }
                    Err(err) => {
                        self.status_message =
                            format!("Could not open Default Apps settings: {err}");
                    }
                }
            }
            _ => {}
        }
    }

    fn run_apply_action(&mut self, dry_run: bool) {
        self.refresh_plan();
        let Some(plan) = self.current_plan.clone() else {
            self.status_message = format!(
                "Cannot apply invalid plan: {}",
                self.plan_error.as_deref().unwrap_or("unknown error")
            );
            return;
        };

        self.last_apply_progress_pct = 25;
        let opts = ApplyOptions {
            dry_run,
            keep_partial: false,
            force_pending_reboot: false,
            min_free_disk_bytes: None,
        };

        match self.engine.apply(&plan, &opts) {
            Ok(report) => {
                self.last_apply_progress_pct = 100;
                if report.dry_run {
                    self.pending_default_apps_offer = false;
                    self.status_message = format!(
                        "{} Verified {} planned step(s) — 0 OS mutations.",
                        i18n::strings(self.lang).cli_dry_run_tag,
                        report.plan.steps.len()
                    );
                } else {
                    self.pending_default_apps_offer = report.suggests_default_apps;
                    let offer = if report.suggests_default_apps {
                        " Press 'o' to open ms-settings:defaultapps."
                    } else {
                        ""
                    };
                    self.status_message = format!(
                        "Applied {} step(s) (session {}).{offer}",
                        report.steps_executed,
                        report.session_id.as_deref().unwrap_or("<none>")
                    );
                    self.refresh_all_state();
                }
            }
            Err(err) => {
                self.last_apply_progress_pct = 0;
                self.status_message = format!("Apply aborted: {err}");
            }
        }
    }

    fn handle_doctor_key(&mut self, code: KeyCode) {
        let len = self.doctor_report.as_ref().map_or(0, |r| r.items.len());
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.doctor_cursor = self.doctor_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 && self.doctor_cursor + 1 < len {
                    self.doctor_cursor += 1;
                }
            }
            KeyCode::PageUp => {
                self.doctor_cursor = self.doctor_cursor.saturating_sub(PAGE_STEP);
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.doctor_cursor = (self.doctor_cursor + PAGE_STEP).min(len - 1);
                }
            }
            KeyCode::Home => {
                self.doctor_cursor = 0;
            }
            KeyCode::End => {
                if len > 0 {
                    self.doctor_cursor = len - 1;
                }
            }
            KeyCode::Char('r') => {
                self.refresh_doctor();
                self.status_message = match self.lang {
                    Lang::En => "Re-scanned system for configuration drift.".to_owned(),
                    Lang::Es => "Sistema re-escaneado en busca de deriva.".to_owned(),
                };
            }
            KeyCode::Char('d') => match self.engine.doctor_fix(true) {
                Ok(fix) => {
                    self.status_message = format!(
                        "{} Doctor preview: {} drift item(s) would be repaired (0 OS mutations).",
                        i18n::strings(self.lang).cli_dry_run_tag,
                        fix.report.drift_count()
                    );
                    self.doctor_report = Some(fix.report);
                }
                Err(err) => {
                    self.status_message = format!("Doctor dry-run failed: {err}");
                }
            },
            KeyCode::Char('f') | KeyCode::Char('a') => match self.engine.doctor_fix(false) {
                Ok(fix) => {
                    if fix.repaired_count == 0 {
                        self.status_message =
                            i18n::strings(self.lang).cli_doctor_already_clean.to_owned();
                    } else {
                        self.status_message = format!(
                            "Doctor repaired {} drift item(s) in Repair session {}.",
                            fix.repaired_count,
                            fix.session_id.as_deref().unwrap_or("<none>")
                        );
                    }
                    self.refresh_all_state();
                }
                Err(err) => {
                    self.status_message = format!("Doctor fix failed: {err}");
                }
            },
            _ => {}
        }
    }

    fn handle_rollback_key(&mut self, code: KeyCode) {
        let len = self.history_rows.len();
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                let prev = self.history_cursor;
                self.history_cursor = self.history_cursor.saturating_sub(1);
                if self.history_cursor != prev {
                    self.refresh_selected_session_detail();
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 && self.history_cursor + 1 < len {
                    self.history_cursor += 1;
                    self.refresh_selected_session_detail();
                }
            }
            KeyCode::PageUp => {
                let prev = self.history_cursor;
                self.history_cursor = self.history_cursor.saturating_sub(PAGE_STEP);
                if self.history_cursor != prev {
                    self.refresh_selected_session_detail();
                }
            }
            KeyCode::PageDown => {
                if len > 0 {
                    let prev = self.history_cursor;
                    self.history_cursor = (self.history_cursor + PAGE_STEP).min(len - 1);
                    if self.history_cursor != prev {
                        self.refresh_selected_session_detail();
                    }
                }
            }
            KeyCode::Home => {
                if self.history_cursor != 0 {
                    self.history_cursor = 0;
                    self.refresh_selected_session_detail();
                }
            }
            KeyCode::End => {
                if len > 0 && self.history_cursor != len - 1 {
                    self.history_cursor = len - 1;
                    self.refresh_selected_session_detail();
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_status();
                self.status_message = match self.lang {
                    Lang::En => "Refreshed journal history & session inspector.".to_owned(),
                    Lang::Es => "Historial del journal e inspector actualizados.".to_owned(),
                };
            }
            KeyCode::Char('d') => {
                let Some(selected) = self.history_rows.get(self.history_cursor).cloned() else {
                    self.status_message = "No journal session selected.".to_owned();
                    return;
                };
                self.execute_rollback(RollbackTarget::Session(selected.id), true);
            }
            KeyCode::Char('x') | KeyCode::Enter => {
                let Some(selected) = self.history_rows.get(self.history_cursor).cloned() else {
                    self.status_message = "No journal session selected.".to_owned();
                    return;
                };
                self.execute_rollback(RollbackTarget::Session(selected.id), false);
            }
            KeyCode::Char('l') => {
                self.execute_rollback(RollbackTarget::Last, false);
            }
            _ => {}
        }
    }

    fn execute_rollback(&mut self, target: RollbackTarget, dry_run: bool) {
        match self.engine.rollback(target, dry_run) {
            Ok(report) => {
                if report.dry_run {
                    self.status_message = format!(
                        "{} Rollback preview: {} session(s), {} action(s), {} preexisting preserved.",
                        i18n::strings(self.lang).cli_dry_run_tag,
                        report.reverted_sessions.len(),
                        report.actions.len(),
                        report.skipped_preexisting.len()
                    );
                } else {
                    self.status_message = format!(
                        "Rolled back {} session(s) ({} action(s), {} preexisting preserved).",
                        report.reverted_sessions.len(),
                        report.actions.len(),
                        report.skipped_preexisting.len()
                    );
                    self.refresh_all_state();
                }
            }
            Err(err) => {
                self.status_message = format!("Rollback failed: {err}");
            }
        }
    }
}

/// Compact human-readable 1-line summary of a WAL [`JournalEntry`] for the Rollback Inspector.
#[must_use]
pub fn describe_journal_entry(entry: &JournalEntry) -> String {
    let admin = if entry.rollback_requires_admin() {
        " [ADM]"
    } else {
        ""
    };
    match entry {
        JournalEntry::RegistryChange {
            key,
            prior,
            applied,
            ..
        } => format!(
            "[REG] {:?}\\{}\\{}: {} -> {}{admin}",
            key.hive,
            key.path,
            key.name,
            format_opt_reg(prior.as_ref()),
            format_opt_reg(applied.as_ref())
        ),
        JournalEntry::ServiceChange {
            service,
            prior_start_type,
            applied_start_type,
            ..
        } => format!("[SVC] {service}: {prior_start_type:?} -> {applied_start_type:?}{admin}"),
        JournalEntry::IfeoChange {
            target_exe,
            applied_debugger,
            ..
        } => format!("[IFEO] {target_exe} -> {applied_debugger}{admin}"),
        JournalEntry::PackageInstall {
            app_id,
            provider,
            preexisting,
            ..
        } => format!(
            "[APP] {app_id} via {provider}{}",
            if *preexisting {
                " [preexisting-kept]"
            } else {
                ""
            }
        ),
        JournalEntry::AutostartChange { name, .. } => format!("[AUTO] HKCU\\Run\\{name}"),
        JournalEntry::RestorePoint {
            description,
            created,
            ..
        } => format!(
            "[RP] {description} ({})",
            if *created { "created" } else { "skipped" }
        ),
        JournalEntry::ScheduledTaskChange {
            task_path,
            prior_enabled,
            applied_enabled,
            ..
        } => format!("[TASK] {task_path}: {prior_enabled} -> {applied_enabled}{admin}"),
        JournalEntry::AppxRemoval { package_name, .. } => {
            format!("[APPX] removed {package_name} [T1]{admin}")
        }
        JournalEntry::OptionalFeatureChange {
            feature_name,
            prior_enabled,
            applied_enabled,
            ..
        } => format!("[FEAT] {feature_name}: {prior_enabled} -> {applied_enabled} [T1]{admin}"),
        JournalEntry::PowerSchemeChange {
            prior_guid,
            applied_guid,
            ..
        } => format!("[PWR] {prior_guid} -> {applied_guid}"),
        JournalEntry::DnsChange {
            prior,
            applied_preset,
            ..
        } => format!(
            "[DNS] {}: {} -> {}{admin}",
            prior.interface_name,
            if prior.is_dhcp {
                "dhcp".to_owned()
            } else {
                prior.servers.join(",")
            },
            applied_preset.as_str()
        ),
        JournalEntry::AppPresetChange {
            app_id,
            config_path,
            backup_path,
            ..
        } => format!(
            "[PRESET] {app_id} -> {}{}",
            config_path.display(),
            if backup_path.is_some() {
                " (backup)"
            } else {
                ""
            }
        ),
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;
    use windust_winops::MockSystemBackend;

    use super::*;

    fn is_monochrome_color(color: Color) -> bool {
        match color {
            Color::Reset | Color::Black | Color::White | Color::Gray | Color::DarkGray => true,
            Color::Rgb(r, g, b) => r == g && g == b,
            _ => false,
        }
    }

    #[test]
    fn tui_app_initializes_navigates_tabs_and_quits_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = Catalog::load_embedded().unwrap();
        let backend = MockSystemBackend::new();
        let paths = WinDustPaths::from_home(tmp.path().to_path_buf());

        let mut app = TuiApp::new(&backend, &catalog, paths);
        assert_eq!(app.active_tab, Tab::Catalog);
        assert_eq!(app.selected_profile_id(), "stable");
        assert!(!app.catalog_rows.is_empty());
        assert!(app.current_plan.is_some());
        assert_eq!(
            app.live_summary.total,
            windust_winops::all_optimizations().len()
        );

        app.handle_key(KeyCode::Tab);
        assert_eq!(app.active_tab, Tab::PlanApply);
        app.handle_key(KeyCode::Tab);
        assert_eq!(app.active_tab, Tab::Doctor);
        app.handle_key(KeyCode::Tab);
        assert_eq!(app.active_tab, Tab::Rollback);
        app.handle_key(KeyCode::Char('q'));
        assert!(app.should_quit);
    }

    #[test]
    fn tui_renders_all_four_tabs_without_panicking_and_is_pure_monochrome() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = Catalog::load_embedded().unwrap();
        let backend = MockSystemBackend::new();
        let paths = WinDustPaths::from_home(tmp.path().to_path_buf());

        let mut app = TuiApp::new(&backend, &catalog, paths);

        for (width, height) in [(120, 36), (80, 24), (60, 16), (40, 10), (20, 6)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            for tab in Tab::ALL {
                app.active_tab = tab;
                terminal
                    .draw(|frame| crate::tui::ui::draw(frame, &app))
                    .unwrap_or_else(|e| {
                        panic!("tab {tab:?} failed to draw at {width}x{height}: {e}")
                    });

                let buf = terminal.backend().buffer();
                for cell in buf.content() {
                    assert!(
                        is_monochrome_color(cell.fg),
                        "non-monochrome fg {:?} on tab {tab:?} at {width}x{height}",
                        cell.fg
                    );
                    assert!(
                        is_monochrome_color(cell.bg),
                        "non-monochrome bg {:?} on tab {tab:?} at {width}x{height}",
                        cell.bg
                    );
                }
            }
        }
    }

    #[test]
    fn tui_toggling_granular_optimization_updates_plan() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = Catalog::load_embedded().unwrap();
        let backend = MockSystemBackend::new();
        let paths = WinDustPaths::from_home(tmp.path().to_path_buf());

        let mut app = TuiApp::new(&backend, &catalog, paths);
        let initial_opt_count = app.current_plan.as_ref().unwrap().optimizations.len();
        assert!(initial_opt_count >= 36);

        // Cursor 0 is the first granular optimization; toggling it updates the plan count by 1.
        app.handle_key(KeyCode::Char(' '));
        let updated_opt_count = app.current_plan.as_ref().unwrap().optimizations.len();
        assert_ne!(updated_opt_count, initial_opt_count);
    }

    #[test]
    fn tui_power_dns_presets_filter_and_session_inspection_work() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = Catalog::load_embedded().unwrap();
        let backend = MockSystemBackend::new();
        let paths = WinDustPaths::from_home(tmp.path().to_path_buf());

        let mut app = TuiApp::new(&backend, &catalog, paths);

        // Cycle Power Scheme (`w`) and DNS (`n`) and verify plan includes them
        app.handle_key(KeyCode::Char('w'));
        assert_eq!(app.power_scheme, Some(PowerSchemePreset::Balanced));
        app.handle_key(KeyCode::Char('n'));
        assert_eq!(app.dns_preset, Some(DnsPreset::Cloudflare));

        // Filter to Presets (`v` x 3: All -> Opts -> Apps -> Presets) and toggle first preset
        app.handle_key(KeyCode::Char('v'));
        assert_eq!(app.catalog_filter, CatalogFilter::Optimizations);
        app.handle_key(KeyCode::Char('v'));
        assert_eq!(app.catalog_filter, CatalogFilter::Apps);
        app.handle_key(KeyCode::Char('v'));
        assert_eq!(app.catalog_filter, CatalogFilter::Presets);
        app.handle_key(KeyCode::Char(' '));
        assert_eq!(app.selected_presets.len(), 1);

        let plan = app.current_plan.as_ref().unwrap();
        assert!(
            plan.steps
                .iter()
                .any(|s| matches!(s, windust_core::PlanStep::SetPowerScheme { .. }))
        );
        assert!(
            plan.steps
                .iter()
                .any(|s| matches!(s, windust_core::PlanStep::SetDns { .. }))
        );
        assert!(
            plan.steps
                .iter()
                .any(|s| matches!(s, windust_core::PlanStep::ApplyAppPreset { .. }))
        );

        // Switch to safe-debloat, skip restore point, clear presets/apps, and apply in Tab 2
        app.selected_apps.clear();
        app.selected_presets.clear();
        app.power_scheme = None;
        app.dns_preset = None;
        app.selected_optimizations.clear();
        app.selected_optimizations
            .insert("privacy_telemetry_basic".to_owned());
        app.skip_restore_point = true;
        app.handle_key(KeyCode::Char('2'));
        app.handle_key(KeyCode::Char('d'));
        assert!(app.status_message.contains("[DRY-RUN]"));
        assert!(app.history_rows.is_empty());

        app.handle_key(KeyCode::Char('a'));
        assert_eq!(app.history_rows.len(), 1);
        assert_eq!(app.live_summary.windust_applied, 1);

        // Tab 4: pressing `r` MUST refresh (NOT revert!), and session inspector has entries
        app.handle_key(KeyCode::Char('4'));
        assert!(app.selected_session_detail.is_some());
        assert!(
            !app.selected_session_detail
                .as_ref()
                .unwrap()
                .entries
                .is_empty()
        );
        app.handle_key(KeyCode::Char('r'));
        assert_eq!(app.history_rows.len(), 1);
        assert_eq!(
            app.history_rows[0].status,
            windust_core::SessionStatus::Applied
        );

        // Pressing `d` in Tab 4 previews rollback without reverting
        app.handle_key(KeyCode::Char('d'));
        assert!(app.status_message.contains("[DRY-RUN]"));
        assert_eq!(
            app.history_rows[0].status,
            windust_core::SessionStatus::Applied
        );

        // Render all 4 tabs with live data / active session at 80x24 and verify footer + checkboxes
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        for tab in Tab::ALL {
            app.active_tab = tab;
            terminal
                .draw(|frame| crate::tui::ui::draw(frame, &app))
                .expect("tab with active session should draw cleanly at 80x24");
            let rendered: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(
                rendered
                    .contains("[1-4/Tab] [↑↓] [Space] [d] Dry-Run [a] Apply [r] Refresh [q] Quit"),
                "hotkey footer missing on tab {tab:?}"
            );
            if tab == Tab::Catalog {
                assert!(
                    rendered.contains("[X]") || rendered.contains("[ ]"),
                    "catalog checkboxes missing"
                );
            }
        }
    }
}
