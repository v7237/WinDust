use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use windust_catalog::{AppCategory, Catalog, SCHEMA_VERSION, Tier, TweakId, UserProfileFile};
use windust_core::{
    ApplyOptions, ApplyReport, DoctorFixReport, DoctorReport, ExecutionPlan, PlanOptions,
    PlanSource, PreflightReport, RollbackReport, RollbackTarget, SessionSummary, StatusReport,
    WinDustPaths,
};
use windust_winops::{
    InstallProbe, OptimizationCategory, OptimizationItem, OptimizationSafety, all_optimizations,
    optimization_ids_for_tweak, optimizations_by_category,
};

use crate::theme::{NavIcon, Tone};
use crate::worker::{SystemSnapshot, WorkerCmd, WorkerEvent};

/// Active top-level navigation view (5 dedicated executive views).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Optimizations,
    AppReplacements,
    PlanApply,
    Doctor,
    Rollback,
}

impl NavTab {
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Optimizations => "Optimizations",
            Self::AppReplacements => "App Replacements",
            Self::PlanApply => "Plan & Apply",
            Self::Doctor => "Doctor",
            Self::Rollback => "Rollback",
        }
    }

    #[must_use]
    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Optimizations => {
                "Granular, 100% reversible Windows 11 privacy, AI, UX, service, and browser tweaks."
            }
            Self::AppReplacements => {
                "Ranked native replacements grouped by the Windows 11 bottlenecks they solve."
            }
            Self::PlanApply => {
                "Review pre-flight readiness and ordered steps before mutating the OS."
            }
            Self::Doctor => "Detect and repair configuration drift across active WinDust sessions.",
            Self::Rollback => {
                "Inspect journal history and revert sessions cleanly in strict LIFO order."
            }
        }
    }

    #[must_use]
    pub const fn icon(self) -> NavIcon {
        match self {
            Self::Optimizations => NavIcon::Optimizations,
            Self::AppReplacements => NavIcon::AppReplacements,
            Self::PlanApply => NavIcon::PlanApply,
            Self::Doctor => NavIcon::Doctor,
            Self::Rollback => NavIcon::Rollback,
        }
    }
}

/// Quick safety filter on the `Optimizations` view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptSafetyFilter {
    All,
    Safe,
    OptIn,
}

impl OptSafetyFilter {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Safe => "Safe",
            Self::OptIn => "Opt-In",
        }
    }
}

/// Stability tier filter on the `App Replacements` view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTierFilter {
    All,
    Stable,
    RustEdge,
}

impl AppTierFilter {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All Tiers",
            Self::Stable => "Stable",
            Self::RustEdge => "Rust-Edge",
        }
    }
}

/// Pending confirmation modal before executing any OS-mutating operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingConfirm {
    ApplyPlan {
        profile_name: String,
        step_count: usize,
        requires_admin: bool,
    },
    RepairDrift {
        drift_count: usize,
        requires_admin: bool,
    },
    Rollback {
        target: RollbackTarget,
        description: String,
    },
}

/// Inline modal for importing or exporting a `profile.toml` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileIoMode {
    Import,
    Export,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileIoModal {
    pub mode: ProfileIoMode,
    pub path_input: String,
}

/// Status strip notification message with semantic tone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusNotice {
    pub tone: Tone,
    pub message: String,
}

/// Pure, headless-testable state machine for the WinDust native GUI.
pub struct GuiState {
    pub catalog: Arc<Catalog>,
    pub paths: WinDustPaths,
    pub renderer_label: &'static str,

    pub active_tab: NavTab,
    pub busy_label: Option<String>,
    pub notice: StatusNotice,

    // Selection state (shared across Optimizations & App Replacements)
    pub active_preset_id: Option<String>,
    pub custom_profile_name: String,
    pub selected_optimizations: BTreeSet<String>,
    pub selected_apps: BTreeSet<String>,
    pub ifeo_taskmgr_app: Option<String>,

    // Optimizations view UI state
    pub opt_search_query: String,
    pub opt_safety_filter: OptSafetyFilter,
    pub expanded_opt_categories: BTreeSet<String>,
    pub expanded_opt_details: BTreeSet<String>,

    // App Replacements view UI state
    pub selected_app_category: Option<AppCategory>,
    pub app_tier_filter: AppTierFilter,
    pub app_search_query: String,
    pub app_probes: BTreeMap<String, InstallProbe>,

    // Plan & Apply options and results
    pub skip_restore_point: bool,
    pub keep_partial: bool,
    pub force_pending_reboot: bool,
    pub current_plan: Option<ExecutionPlan>,
    pub plan_error: Option<String>,
    pub preflight: Option<PreflightReport>,
    pub last_apply: Option<ApplyReport>,

    // Doctor state
    pub doctor_report: Option<DoctorReport>,
    pub doctor_error: Option<String>,
    pub last_doctor_fix: Option<DoctorFixReport>,

    // Rollback & Status state
    pub status_report: Option<StatusReport>,
    pub status_error: Option<String>,
    pub selected_session_id: Option<String>,
    pub last_rollback: Option<RollbackReport>,

    // Left rail static system telemetry
    pub system: SystemSnapshot,

    // Modals
    pub pending_confirm: Option<PendingConfirm>,
    pub profile_modal: Option<ProfileIoModal>,
}

impl GuiState {
    /// Initializes GUI state from the embedded catalog, defaulting to the `stable` (Balanced) preset.
    #[must_use]
    pub fn new(catalog: Arc<Catalog>, paths: WinDustPaths, renderer_label: &'static str) -> Self {
        let mut expanded = BTreeSet::new();
        expanded.insert(OptimizationCategory::PrivacyTelemetry.as_str().to_owned());
        expanded.insert(OptimizationCategory::AiCopilot.as_str().to_owned());

        let mut state = Self {
            catalog,
            paths,
            renderer_label,
            active_tab: NavTab::Optimizations,
            busy_label: None,
            notice: StatusNotice {
                tone: Tone::Neutral,
                message: "Ready.".to_owned(),
            },
            active_preset_id: None,
            custom_profile_name: "stable".to_owned(),
            selected_optimizations: BTreeSet::new(),
            selected_apps: BTreeSet::new(),
            ifeo_taskmgr_app: None,
            opt_search_query: String::new(),
            opt_safety_filter: OptSafetyFilter::All,
            expanded_opt_categories: expanded,
            expanded_opt_details: BTreeSet::new(),
            selected_app_category: None,
            app_tier_filter: AppTierFilter::All,
            app_search_query: String::new(),
            app_probes: BTreeMap::new(),
            skip_restore_point: false,
            keep_partial: false,
            force_pending_reboot: false,
            current_plan: None,
            plan_error: None,
            preflight: None,
            last_apply: None,
            doctor_report: None,
            doctor_error: None,
            last_doctor_fix: None,
            status_report: None,
            status_error: None,
            selected_session_id: None,
            last_rollback: None,
            system: SystemSnapshot {
                windows_build: None,
                elevated: None,
                winget_available: false,
            },
            pending_confirm: None,
            profile_modal: None,
        };

        if !state.select_builtin_preset("stable")
            && let Some(first) = state.catalog.profiles.first().map(|p| p.id.clone())
        {
            state.select_builtin_preset(&first);
        }
        state
    }

    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.busy_label.is_some()
    }

    pub fn set_busy(&mut self, label: impl Into<String>) {
        self.busy_label = Some(label.into());
    }

    /// Expands a built-in profile's `optimizations` plus any legacy `tweaks` into canonical IDs.
    fn resolve_profile_optimization_set(
        optimizations: &[String],
        tweaks: &[TweakId],
    ) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        for id in optimizations {
            set.insert(id.clone());
        }
        for tweak in tweaks {
            for id in optimization_ids_for_tweak(*tweak) {
                set.insert((*id).to_owned());
            }
        }
        set
    }

    /// Loads a built-in preset (`safe-debloat`, `stable`, `performance`, `rust-edge`).
    pub fn select_builtin_preset(&mut self, profile_id: &str) -> bool {
        let Some(def) = self.catalog.find_profile(profile_id).cloned() else {
            return false;
        };
        self.active_preset_id = Some(def.id.clone());
        self.custom_profile_name = def.id;
        self.selected_optimizations =
            Self::resolve_profile_optimization_set(&def.optimizations, &def.tweaks);
        self.selected_apps = def.apps.into_iter().collect();
        self.ifeo_taskmgr_app = def.ifeo_taskmgr_app;
        true
    }

    /// Applies an imported `UserProfileFile` into the interactive selection.
    pub fn apply_user_profile(&mut self, profile: &UserProfileFile) {
        self.active_preset_id = None;
        self.custom_profile_name = profile.name.clone();
        self.selected_optimizations =
            Self::resolve_profile_optimization_set(&profile.optimizations, &profile.tweaks);
        self.selected_apps = profile.apps.iter().cloned().collect();
        self.ifeo_taskmgr_app = profile.ifeo_taskmgr_app.clone();
        self.sync_active_preset_match();
    }

    #[must_use]
    pub fn is_optimization_selected(&self, opt_id: &str) -> bool {
        self.selected_optimizations.contains(opt_id)
    }

    pub fn set_optimization_selected(&mut self, opt_id: &str, selected: bool) {
        if selected {
            self.selected_optimizations.insert(opt_id.to_owned());
        } else {
            self.selected_optimizations.remove(opt_id);
        }
        self.sync_active_preset_match();
    }

    /// Selects or clears every optimization belonging to `category`.
    pub fn set_category_optimizations(&mut self, category: OptimizationCategory, selected: bool) {
        for item in optimizations_by_category(category) {
            if selected {
                self.selected_optimizations.insert(item.id.to_owned());
            } else {
                self.selected_optimizations.remove(item.id);
            }
        }
        self.sync_active_preset_match();
    }

    #[must_use]
    pub fn is_category_expanded(&self, category: OptimizationCategory) -> bool {
        self.expanded_opt_categories.contains(category.as_str())
    }

    pub fn toggle_category_expanded(&mut self, category: OptimizationCategory) {
        let key = category.as_str();
        if self.expanded_opt_categories.contains(key) {
            self.expanded_opt_categories.remove(key);
        } else {
            self.expanded_opt_categories.insert(key.to_owned());
        }
    }

    #[must_use]
    pub fn is_opt_details_expanded(&self, opt_id: &str) -> bool {
        self.expanded_opt_details.contains(opt_id)
    }

    pub fn toggle_opt_details(&mut self, opt_id: &str) {
        if self.expanded_opt_details.contains(opt_id) {
            self.expanded_opt_details.remove(opt_id);
        } else {
            self.expanded_opt_details.insert(opt_id.to_owned());
        }
    }

    #[must_use]
    pub fn is_app_selected(&self, app_id: &str) -> bool {
        self.selected_apps.contains(app_id)
    }

    pub fn set_app_selected(&mut self, app_id: &str, selected: bool) {
        if selected {
            self.selected_apps.insert(app_id.to_owned());
        } else {
            self.selected_apps.remove(app_id);
        }
        self.sync_active_preset_match();
    }

    fn sync_active_preset_match(&mut self) {
        let matched = self.catalog.profiles.iter().find(|p| {
            let p_opts = Self::resolve_profile_optimization_set(&p.optimizations, &p.tweaks);
            let p_apps: BTreeSet<String> = p.apps.iter().cloned().collect();
            p_opts == self.selected_optimizations
                && p_apps == self.selected_apps
                && p.ifeo_taskmgr_app == self.ifeo_taskmgr_app
        });
        if let Some(profile) = matched {
            self.active_preset_id = Some(profile.id.clone());
            self.custom_profile_name = profile.id.clone();
        } else {
            self.active_preset_id = None;
            if self
                .catalog
                .find_profile(&self.custom_profile_name)
                .is_some()
            {
                self.custom_profile_name = "custom".to_owned();
            }
        }
    }

    /// Returns selected optimization IDs in canonical `all_optimizations()` order.
    #[must_use]
    pub fn ordered_selected_optimizations(&self) -> Vec<String> {
        all_optimizations()
            .iter()
            .filter(|item| self.selected_optimizations.contains(item.id))
            .map(|item| item.id.to_owned())
            .collect()
    }

    /// Returns selected app IDs in catalog order.
    #[must_use]
    pub fn ordered_selected_apps(&self) -> Vec<String> {
        self.catalog
            .apps
            .iter()
            .filter(|app| self.selected_apps.contains(&app.id))
            .map(|app| app.id.clone())
            .collect()
    }

    /// Count of currently selected optimizations that require Administrator elevation.
    #[must_use]
    pub fn selected_admin_optimization_count(&self) -> usize {
        all_optimizations()
            .iter()
            .filter(|item| self.selected_optimizations.contains(item.id) && item.requires_admin())
            .count()
    }

    /// Count of `(selected, total)` optimizations inside a specific category.
    #[must_use]
    pub fn category_selection_counts(&self, category: OptimizationCategory) -> (usize, usize) {
        let items = optimizations_by_category(category);
        let selected = items
            .iter()
            .filter(|item| self.selected_optimizations.contains(item.id))
            .count();
        (selected, items.len())
    }

    /// Builds the `PlanSource` passed to `windust_core::Engine::plan`.
    #[must_use]
    pub fn build_plan_source(&self) -> PlanSource {
        if let Some(preset_id) = &self.active_preset_id {
            PlanSource::BuiltinProfile(preset_id.clone())
        } else {
            let tweaks = if self.ifeo_taskmgr_app.is_some() {
                vec![TweakId::IfeoTaskmgr]
            } else {
                Vec::new()
            };
            PlanSource::Custom {
                name: self.custom_profile_name.clone(),
                apps: self.ordered_selected_apps(),
                tweaks,
                optimizations: self.ordered_selected_optimizations(),
                ifeo_taskmgr_app: self.ifeo_taskmgr_app.clone(),
            }
        }
    }

    /// Builds `PlanOptions` matching current GUI toggles.
    #[must_use]
    pub fn plan_options(&self) -> PlanOptions {
        PlanOptions {
            skip_restore_point: self.skip_restore_point,
        }
    }

    /// Builds `ApplyOptions` matching current GUI toggles.
    #[must_use]
    pub fn apply_options(&self, dry_run: bool) -> ApplyOptions {
        ApplyOptions {
            dry_run,
            keep_partial: self.keep_partial,
            force_pending_reboot: self.force_pending_reboot,
            min_free_disk_bytes: None,
        }
    }

    /// Builds a validated-ready `UserProfileFile` snapshot preserving granular `optimizations`.
    #[must_use]
    pub fn build_user_profile_file(&self) -> UserProfileFile {
        let tweaks = if self.ifeo_taskmgr_app.is_some() {
            vec![TweakId::IfeoTaskmgr]
        } else {
            Vec::new()
        };
        UserProfileFile {
            schema_version: SCHEMA_VERSION,
            name: self.custom_profile_name.clone(),
            base_profile: self.active_preset_id.clone(),
            apps: self.ordered_selected_apps(),
            tweaks,
            optimizations: self.ordered_selected_optimizations(),
            ifeo_taskmgr_app: self.ifeo_taskmgr_app.clone(),
        }
    }

    /// Builds a `WorkerCmd::RefreshAll` reflecting current selection and options.
    #[must_use]
    pub fn refresh_all_cmd(&self) -> WorkerCmd {
        WorkerCmd::RefreshAll {
            source: self.build_plan_source(),
            plan_opts: self.plan_options(),
            force_pending_reboot: self.force_pending_reboot,
        }
    }

    /// Builds a `WorkerCmd::RefreshPlan` reflecting current selection and options.
    #[must_use]
    pub fn refresh_plan_cmd(&self) -> WorkerCmd {
        WorkerCmd::RefreshPlan {
            source: self.build_plan_source(),
            plan_opts: self.plan_options(),
            force_pending_reboot: self.force_pending_reboot,
        }
    }

    /// Default path pre-filled in the inline `profile.toml` Import/Export modal.
    #[must_use]
    pub fn default_profile_path(&self) -> PathBuf {
        self.paths.home.join("profiles").join("profile.toml")
    }

    pub fn open_profile_modal(&mut self, mode: ProfileIoMode) {
        let default_path = self.default_profile_path().to_string_lossy().into_owned();
        self.profile_modal = Some(ProfileIoModal {
            mode,
            path_input: default_path,
        });
    }

    /// Number of drifted items detected by the latest `Doctor` run.
    #[must_use]
    pub fn drift_count(&self) -> usize {
        self.doctor_report
            .as_ref()
            .map_or(0, DoctorReport::drift_count)
    }

    /// Number of active sessions in the latest `Status` report.
    #[must_use]
    pub fn active_session_count(&self) -> usize {
        self.status_report
            .as_ref()
            .map_or(0, |s| s.active_sessions.len())
    }

    /// Number of preexisting protected applications recorded across active sessions.
    #[must_use]
    pub fn preexisting_protected_count(&self) -> usize {
        self.status_report.as_ref().map_or(0, |s| {
            s.managed_apps.iter().filter(|a| a.preexisting).count()
        })
    }

    /// Number of steps in the currently resolved `ExecutionPlan`.
    #[must_use]
    pub fn planned_step_count(&self) -> usize {
        self.current_plan.as_ref().map_or(0, |p| p.steps.len())
    }

    /// Returns history sessions ordered most-recent-first for the Rollback view.
    #[must_use]
    pub fn sessions_newest_first(&self) -> Vec<&SessionSummary> {
        let Some(status) = &self.status_report else {
            return Vec::new();
        };
        let mut sessions: Vec<&SessionSummary> = status.history.iter().collect();
        sessions.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        sessions
    }

    /// Returns whether an `OptimizationItem` matches the active safety filter and search query.
    #[must_use]
    pub fn optimization_matches_filter(&self, item: &OptimizationItem) -> bool {
        let safety_ok = match self.opt_safety_filter {
            OptSafetyFilter::All => true,
            OptSafetyFilter::Safe => item.safety == OptimizationSafety::Safe,
            OptSafetyFilter::OptIn => item.safety == OptimizationSafety::OptIn,
        };
        if !safety_ok {
            return false;
        }
        let query = self.opt_search_query.trim().to_ascii_lowercase();
        if query.is_empty() {
            return true;
        }
        item.id.to_ascii_lowercase().contains(&query)
            || item.title.to_ascii_lowercase().contains(&query)
            || item.description.to_ascii_lowercase().contains(&query)
            || item.impact.to_ascii_lowercase().contains(&query)
            || item.category.title().to_ascii_lowercase().contains(&query)
    }

    /// Returns whether an application matches the active category, tier filter, and search query.
    #[must_use]
    pub fn app_matches_filter(&self, app_id: &str) -> bool {
        let Some(app) = self.catalog.find_app(app_id) else {
            return false;
        };
        if let Some(cat) = self.selected_app_category
            && app.category != cat
        {
            return false;
        }
        let tier_ok = match self.app_tier_filter {
            AppTierFilter::All => true,
            AppTierFilter::Stable => app.tier == Tier::Stable,
            AppTierFilter::RustEdge => app.tier == Tier::Experimental,
        };
        if !tier_ok {
            return false;
        }
        let query = self.app_search_query.trim().to_ascii_lowercase();
        if query.is_empty() {
            return true;
        }
        app.id.to_ascii_lowercase().contains(&query)
            || app.name.to_ascii_lowercase().contains(&query)
            || app.author.to_ascii_lowercase().contains(&query)
            || app.stack.to_ascii_lowercase().contains(&query)
            || app.impact_note.to_ascii_lowercase().contains(&query)
            || app.description.to_ascii_lowercase().contains(&query)
            || app.category.title().to_ascii_lowercase().contains(&query)
    }

    /// Deterministic state transition for every `WorkerEvent`.
    /// Returns an optional follow-up command (e.g. refreshing plan right after importing a profile).
    pub fn apply_event(&mut self, event: WorkerEvent) -> Option<WorkerCmd> {
        self.busy_label = None;

        match event {
            WorkerEvent::AllRefreshed {
                system,
                probes,
                plan,
                preflight,
                doctor,
                status,
            } => {
                self.system = system;
                self.store_probes(probes);
                self.store_plan(plan, preflight);
                self.store_doctor(doctor);
                self.store_status(status);
                self.notice = StatusNotice {
                    tone: Tone::Ok,
                    message: "System state refreshed.".to_owned(),
                };
                None
            }

            WorkerEvent::ProbesRefreshed { probes } => {
                let count = probes.len();
                self.store_probes(probes);
                self.notice = StatusNotice {
                    tone: Tone::Ok,
                    message: format!("Probed {count} catalog applications."),
                };
                None
            }

            WorkerEvent::PlanRefreshed {
                system,
                plan,
                preflight,
            } => {
                self.system = system;
                self.store_plan(plan, preflight);
                if let Some(err) = &self.plan_error {
                    self.notice = StatusNotice {
                        tone: Tone::Error,
                        message: format!("Plan validation failed: {err}"),
                    };
                } else if let Some(plan) = &self.current_plan {
                    self.notice = StatusNotice {
                        tone: Tone::Neutral,
                        message: format!(
                            "Plan ready for '{}' ({} step(s)).",
                            plan.profile_name,
                            plan.steps.len()
                        ),
                    };
                }
                None
            }

            WorkerEvent::ApplyFinished {
                result,
                probes,
                doctor,
                status,
            } => {
                self.store_probes(probes);
                self.store_doctor(doctor);
                self.store_status(status);
                match result {
                    Ok(report) => {
                        let msg = if report.dry_run {
                            format!(
                                "Dry-run completed ({} planned step(s), 0 OS changes).",
                                report.plan.steps.len()
                            )
                        } else {
                            format!(
                                "Apply completed: {} step(s) executed, {} journal entry/entries.",
                                report.steps_executed, report.entries_recorded
                            )
                        };
                        let tone = if report.warnings.is_empty() {
                            Tone::Ok
                        } else {
                            Tone::Warn
                        };
                        self.last_apply = Some(report);
                        self.notice = StatusNotice { tone, message: msg };
                    }
                    Err(err) => {
                        self.notice = StatusNotice {
                            tone: Tone::Error,
                            message: format!("Apply failed: {err}"),
                        };
                    }
                }
                None
            }

            WorkerEvent::DoctorRefreshed { result } => {
                self.store_doctor(result);
                if let Some(err) = &self.doctor_error {
                    self.notice = StatusNotice {
                        tone: Tone::Error,
                        message: format!("Doctor scan failed: {err}"),
                    };
                } else if let Some(rep) = &self.doctor_report {
                    self.notice = if rep.is_clean() {
                        StatusNotice {
                            tone: Tone::Ok,
                            message: format!(
                                "Doctor clean ({} active session(s) checked).",
                                rep.checked_sessions
                            ),
                        }
                    } else {
                        StatusNotice {
                            tone: Tone::Warn,
                            message: format!(
                                "Doctor detected {} drift item(s).",
                                rep.drift_count()
                            ),
                        }
                    };
                }
                None
            }

            WorkerEvent::DoctorFixFinished {
                result,
                doctor,
                status,
            } => {
                self.store_doctor(doctor);
                self.store_status(status);
                match result {
                    Ok(fix) => {
                        let msg = if fix.dry_run {
                            format!(
                                "Doctor fix dry-run: {} drift item(s) would be repaired.",
                                fix.report.drift_count()
                            )
                        } else if fix.repaired_count == 0 {
                            "No drift items needed repair.".to_owned()
                        } else {
                            format!("Repaired {} drift item(s).", fix.repaired_count)
                        };
                        self.last_doctor_fix = Some(fix);
                        self.notice = StatusNotice {
                            tone: Tone::Ok,
                            message: msg,
                        };
                    }
                    Err(err) => {
                        self.notice = StatusNotice {
                            tone: Tone::Error,
                            message: format!("Doctor repair failed: {err}"),
                        };
                    }
                }
                None
            }

            WorkerEvent::StatusRefreshed { system, result } => {
                self.system = system;
                self.store_status(result);
                if let Some(err) = &self.status_error {
                    self.notice = StatusNotice {
                        tone: Tone::Error,
                        message: format!("Status refresh failed: {err}"),
                    };
                } else {
                    self.notice = StatusNotice {
                        tone: Tone::Ok,
                        message: format!(
                            "Journal history refreshed ({} active session(s)).",
                            self.active_session_count()
                        ),
                    };
                }
                None
            }

            WorkerEvent::RollbackFinished {
                result,
                probes,
                doctor,
                status,
            } => {
                self.store_probes(probes);
                self.store_doctor(doctor);
                self.store_status(status);
                match result {
                    Ok(report) => {
                        let msg = if report.dry_run {
                            format!(
                                "Rollback dry-run: {} session(s), {} action(s).",
                                report.reverted_sessions.len(),
                                report.actions.len()
                            )
                        } else {
                            format!(
                                "Rolled back {} session(s) ({} action(s)).",
                                report.reverted_sessions.len(),
                                report.actions.len()
                            )
                        };
                        let tone = if report.warnings.is_empty() {
                            Tone::Ok
                        } else {
                            Tone::Warn
                        };
                        self.last_rollback = Some(report);
                        self.notice = StatusNotice { tone, message: msg };
                    }
                    Err(err) => {
                        self.notice = StatusNotice {
                            tone: Tone::Error,
                            message: format!("Rollback failed: {err}"),
                        };
                    }
                }
                None
            }

            WorkerEvent::ProfileExported { path, result } => {
                match result {
                    Ok(()) => {
                        self.profile_modal = None;
                        self.notice = StatusNotice {
                            tone: Tone::Ok,
                            message: format!("Exported profile to '{}'.", path.display()),
                        };
                    }
                    Err(err) => {
                        self.notice = StatusNotice {
                            tone: Tone::Error,
                            message: format!("Export failed: {err}"),
                        };
                    }
                }
                None
            }

            WorkerEvent::ProfileImported { path, result } => match result {
                Ok(profile) => {
                    self.apply_user_profile(&profile);
                    self.profile_modal = None;
                    self.notice = StatusNotice {
                        tone: Tone::Ok,
                        message: format!(
                            "Imported profile '{}' from '{}'.",
                            profile.name,
                            path.display()
                        ),
                    };
                    self.set_busy("Refreshing plan...");
                    Some(self.refresh_plan_cmd())
                }
                Err(err) => {
                    self.notice = StatusNotice {
                        tone: Tone::Error,
                        message: format!("Import failed: {err}"),
                    };
                    None
                }
            },

            WorkerEvent::DefaultAppsOpened { result } => {
                self.notice = match result {
                    Ok(()) => StatusNotice {
                        tone: Tone::Ok,
                        message: "Opened Windows Default Apps settings.".to_owned(),
                    },
                    Err(err) => StatusNotice {
                        tone: Tone::Error,
                        message: format!("Could not open Default Apps settings: {err}"),
                    },
                };
                None
            }
        }
    }

    fn store_probes(&mut self, probes: Vec<(String, InstallProbe)>) {
        self.app_probes.clear();
        for (id, probe) in probes {
            self.app_probes.insert(id, probe);
        }
    }

    fn store_plan(&mut self, plan: Result<ExecutionPlan, String>, preflight: PreflightReport) {
        self.preflight = Some(preflight);
        match plan {
            Ok(p) => {
                self.current_plan = Some(p);
                self.plan_error = None;
            }
            Err(err) => {
                self.current_plan = None;
                self.plan_error = Some(err);
            }
        }
    }

    fn store_doctor(&mut self, result: Result<DoctorReport, String>) {
        match result {
            Ok(rep) => {
                self.doctor_report = Some(rep);
                self.doctor_error = None;
            }
            Err(err) => {
                self.doctor_error = Some(err);
            }
        }
    }

    fn store_status(&mut self, result: Result<StatusReport, String>) {
        match result {
            Ok(rep) => {
                self.status_report = Some(rep);
                self.status_error = None;
                let still_exists = self.selected_session_id.as_ref().is_some_and(|id| {
                    self.status_report
                        .as_ref()
                        .is_some_and(|s| s.history.iter().any(|h| &h.id == id))
                });
                if !still_exists {
                    self.selected_session_id =
                        self.sessions_newest_first().first().map(|s| s.id.clone());
                }
            }
            Err(err) => {
                self.status_error = Some(err);
            }
        }
    }
}
