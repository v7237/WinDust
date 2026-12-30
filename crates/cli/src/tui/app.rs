use std::collections::HashSet;
use std::path::PathBuf;

use crossterm::event::KeyCode;
use windust_catalog::{
    AppEntry, Catalog, SCHEMA_VERSION, TweakId, UserProfileFile, save_user_profile,
};
use windust_core::{
    ApplyOptions, DoctorReport, Engine, ExecutionPlan, PlanOptions, PlanSource, PreflightOptions,
    PreflightReport, RollbackTarget, SessionSummary, StatusReport, WinDustPaths,
};
use windust_winops::{
    InstallProbe, OptimizationSafety, OptimizationTier, SystemBackend, all_optimizations,
    optimization_ids_for_tweak,
};

use crate::commands::format_tier_badge;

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
    pub const fn title(self) -> &'static str {
        match self {
            Self::Catalog => "1. Profiles & Catalog",
            Self::PlanApply => "2. Plan & Apply",
            Self::Doctor => "3. Doctor",
            Self::Rollback => "4. Rollback & History",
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

/// Interactive catalog item row in Tab 1 (either a granular optimization or an application).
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
    },
    App {
        id: String,
        name: String,
        category_title: &'static str,
        tier_badge: &'static str,
        description: String,
        probe: InstallProbe,
    },
}

/// Complete state of the 4-tab `ratatui` TUI backed directly by `windust_core::Engine`.
pub struct TuiApp<'a> {
    pub engine: Engine<'a>,
    pub active_tab: Tab,
    pub should_quit: bool,

    // Tab 1: Profiles & Catalog
    pub profile_ids: Vec<String>,
    pub selected_profile_idx: usize,
    pub selected_apps: HashSet<String>,
    pub selected_optimizations: HashSet<String>,
    pub selected_tweaks: HashSet<TweakId>,
    pub ifeo_taskmgr_app: Option<String>,
    pub catalog_rows: Vec<CatalogRow>,
    pub catalog_cursor: usize,

    // Tab 2: Plan & Apply
    pub skip_restore_point: bool,
    pub allow_tier1: bool,
    pub current_plan: Option<ExecutionPlan>,
    pub plan_error: Option<String>,
    pub current_preflight: PreflightReport,
    pub last_apply_progress_pct: u16,
    pub pending_default_apps_offer: bool,

    // Tab 3: Doctor
    pub doctor_report: Option<DoctorReport>,
    pub doctor_cursor: usize,

    // Tab 4: Rollback & History
    pub status_report: Option<StatusReport>,
    pub history_rows: Vec<SessionSummary>,
    pub history_cursor: usize,

    // Footer status message
    pub status_message: String,
}

impl<'a> TuiApp<'a> {
    #[must_use]
    pub fn new(backend: &'a dyn SystemBackend, catalog: &'a Catalog, paths: WinDustPaths) -> Self {
        let engine = Engine::new(backend, catalog, paths);
        let profile_ids: Vec<String> = catalog.profiles.iter().map(|p| p.id.clone()).collect();
        let default_idx = profile_ids
            .iter()
            .position(|id| id == "stable")
            .unwrap_or(0);

        let initial_preflight = engine.preflight(None, PreflightOptions::default());

        let mut app = Self {
            engine,
            active_tab: Tab::Catalog,
            should_quit: false,
            profile_ids,
            selected_profile_idx: default_idx,
            selected_apps: HashSet::new(),
            selected_optimizations: HashSet::new(),
            selected_tweaks: HashSet::new(),
            ifeo_taskmgr_app: None,
            catalog_rows: Vec::new(),
            catalog_cursor: 0,
            skip_restore_point: false,
            allow_tier1: false,
            current_plan: None,
            plan_error: None,
            current_preflight: initial_preflight,
            last_apply_progress_pct: 0,
            pending_default_apps_offer: false,
            doctor_report: None,
            doctor_cursor: 0,
            status_report: None,
            history_rows: Vec::new(),
            history_cursor: 0,
            status_message: "Ready. Use Tab/1-4 to switch tabs, Space to toggle, q/Esc to quit."
                .to_owned(),
        };

        app.load_selected_profile();
        app.refresh_catalog_probes();
        app.refresh_plan();
        app.refresh_doctor();
        app.refresh_status();
        app
    }

    #[must_use]
    pub fn selected_profile_id(&self) -> &str {
        self.profile_ids
            .get(self.selected_profile_idx)
            .map(String::as_str)
            .unwrap_or("custom")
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
            self.status_message = format!(
                "Loaded profile '{}' ({} apps, {} optimizations).",
                profile.id,
                profile.apps.len(),
                self.selected_optimizations.len()
            );
        }
    }

    pub fn refresh_catalog_probes(&mut self) {
        let optimizations = all_optimizations();
        let mut rows = Vec::with_capacity(optimizations.len() + self.engine.catalog().apps.len());
        for opt in optimizations {
            rows.push(CatalogRow::Optimization {
                id: opt.id,
                category_title: opt.category.title(),
                title: opt.title,
                description: opt.description,
                safety: opt.safety,
                tier: opt.tier(),
                requires_admin: opt.requires_admin(),
            });
        }
        for app_entry in &self.engine.catalog().apps {
            rows.push(self.build_app_row(app_entry));
        }
        self.catalog_rows = rows;
        if self.catalog_cursor >= self.catalog_rows.len() && !self.catalog_rows.is_empty() {
            self.catalog_cursor = self.catalog_rows.len() - 1;
        }
    }

    fn build_app_row(&self, entry: &AppEntry) -> CatalogRow {
        let probe = self.engine.probe_app(entry);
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
            ..PlanOptions::default()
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
                self.current_plan = Some(plan);
                self.plan_error = None;
            }
            Err(err) => {
                self.current_plan = None;
                self.plan_error = Some(err.to_string());
                self.current_preflight = self.engine.preflight(None, PreflightOptions::default());
            }
        }
    }

    pub fn refresh_doctor(&mut self) {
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
            }
            Err(err) => {
                self.status_message = format!("Status refresh failed: {err}");
            }
        }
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
            _ => {}
        }

        match self.active_tab {
            Tab::Catalog => self.handle_catalog_key(code),
            Tab::PlanApply => self.handle_plan_apply_key(code),
            Tab::Doctor => self.handle_doctor_key(code),
            Tab::Rollback => self.handle_rollback_key(code),
        }
    }

    fn on_tab_entered(&mut self) {
        match self.active_tab {
            Tab::Catalog => {}
            Tab::PlanApply => self.refresh_plan(),
            Tab::Doctor => self.refresh_doctor(),
            Tab::Rollback => self.refresh_status(),
        }
    }

    fn handle_catalog_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.catalog_cursor = self.catalog_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.catalog_rows.is_empty()
                    && self.catalog_cursor + 1 < self.catalog_rows.len()
                {
                    self.catalog_cursor += 1;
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
            KeyCode::Char(' ') | KeyCode::Enter => {
                self.toggle_current_catalog_row();
                self.refresh_plan();
            }
            KeyCode::Char('e') => {
                self.export_current_profile();
            }
            KeyCode::Char('r') => {
                self.refresh_catalog_probes();
                self.status_message = "Refreshed application probe states.".to_owned();
            }
            _ => {}
        }
    }

    fn toggle_current_catalog_row(&mut self) {
        let Some(row) = self.catalog_rows.get(self.catalog_cursor).cloned() else {
            return;
        };
        match row {
            CatalogRow::Optimization { id, .. } => {
                if !self.selected_optimizations.remove(id) {
                    self.selected_optimizations.insert(id.to_owned());
                }
                self.status_message = format!("Toggled optimization '{id}'.");
            }
            CatalogRow::App { id, .. } => {
                if !self.selected_apps.remove(&id) {
                    self.selected_apps.insert(id.clone());
                }
                self.status_message = format!("Toggled application '{id}'.");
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
        match code {
            KeyCode::Char('r') => {
                self.refresh_plan();
                self.status_message = "Refreshed execution plan and pre-flight checks.".to_owned();
            }
            KeyCode::Char('s') => {
                self.skip_restore_point = !self.skip_restore_point;
                self.refresh_plan();
                self.status_message = format!(
                    "Skip restore point: {}",
                    if self.skip_restore_point { "ON" } else { "OFF" }
                );
            }
            KeyCode::Char('t') => {
                self.allow_tier1 = !self.allow_tier1;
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
                        "[DRY-RUN] Verified {} planned step(s) — 0 OS mutations.",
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
                    self.refresh_catalog_probes();
                    self.refresh_doctor();
                    self.refresh_status();
                }
            }
            Err(err) => {
                self.last_apply_progress_pct = 0;
                self.status_message = format!("Apply aborted: {err}");
            }
        }
    }

    fn handle_doctor_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.doctor_cursor = self.doctor_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = self.doctor_report.as_ref().map_or(0, |r| r.items.len());
                if len > 0 && self.doctor_cursor + 1 < len {
                    self.doctor_cursor += 1;
                }
            }
            KeyCode::Char('r') => {
                self.refresh_doctor();
                self.status_message = "Re-scanned system for configuration drift.".to_owned();
            }
            KeyCode::Char('f') => match self.engine.doctor_fix(false) {
                Ok(fix) => {
                    if fix.repaired_count == 0 {
                        self.status_message = "Doctor: no drift items to repair.".to_owned();
                    } else {
                        self.status_message = format!(
                            "Doctor repaired {} drift item(s) in Repair session {}.",
                            fix.repaired_count,
                            fix.session_id.as_deref().unwrap_or("<none>")
                        );
                    }
                    self.refresh_doctor();
                    self.refresh_status();
                    self.refresh_catalog_probes();
                }
                Err(err) => {
                    self.status_message = format!("Doctor fix failed: {err}");
                }
            },
            _ => {}
        }
    }

    fn handle_rollback_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.history_cursor = self.history_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.history_rows.is_empty()
                    && self.history_cursor + 1 < self.history_rows.len()
                {
                    self.history_cursor += 1;
                }
            }
            KeyCode::Char('R') => {
                self.refresh_status();
                self.status_message = "Refreshed journal history.".to_owned();
            }
            KeyCode::Char('r') => {
                let Some(selected) = self.history_rows.get(self.history_cursor).cloned() else {
                    self.status_message = "No journal session selected.".to_owned();
                    return;
                };
                self.execute_rollback(RollbackTarget::Session(selected.id));
            }
            KeyCode::Char('l') => {
                self.execute_rollback(RollbackTarget::Last);
            }
            _ => {}
        }
    }

    fn execute_rollback(&mut self, target: RollbackTarget) {
        match self.engine.rollback(target, false) {
            Ok(report) => {
                self.status_message = format!(
                    "Rolled back {} session(s) ({} action(s), {} preexisting preserved).",
                    report.reverted_sessions.len(),
                    report.actions.len(),
                    report.skipped_preexisting.len()
                );
                self.refresh_status();
                self.refresh_doctor();
                self.refresh_catalog_probes();
                self.refresh_plan();
            }
            Err(err) => {
                self.status_message = format!("Rollback failed: {err}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use windust_winops::MockSystemBackend;

    use super::*;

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
    fn tui_renders_all_four_tabs_without_panicking() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let tmp = tempfile::tempdir().unwrap();
        let catalog = Catalog::load_embedded().unwrap();
        let backend = MockSystemBackend::new();
        let paths = WinDustPaths::from_home(tmp.path().to_path_buf());

        let mut app = TuiApp::new(&backend, &catalog, paths);
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();

        for tab in Tab::ALL {
            app.active_tab = tab;
            terminal
                .draw(|frame| crate::tui::ui::draw(frame, &app))
                .expect("tab should draw cleanly");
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
}
