use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windust_catalog::{
    AppCategory, Catalog, CatalogTrustState, SCHEMA_VERSION, Tier, TweakId, UserProfileFile,
};
use windust_core::{
    AppPresetId, ApplyOptions, ApplyReport, DoctorFixReport, DoctorReport, DriftGuardConfig,
    DriftGuardStatus, ExecutionPlan, Lang, LiveItemState, LiveOptimizationStatus,
    LiveStateSnapshot, PlanOptions, PlanSource, PlanStep, PreflightReport, RollbackReport,
    RollbackTarget, SessionSummary, StatusReport, UnattendConfig, UnattendWindustSource,
    UpgradeReport, UpgradeStatus, WinDustPaths, generate_autounattend_xml, i18n,
};
use windust_winops::{
    DnsPreset, DriftGuardTrigger, InstallProbe, MaintenanceResult, MaintenanceTaskId,
    OptimizationCategory, OptimizationItem, OptimizationSafety, OptimizationTier,
    PowerSchemePreset, WindowsEdition, all_optimizations, optimization_ids_for_tweak,
    optimizations_by_category,
};

use crate::theme::{NavIcon, Tone};
use crate::worker::{SystemSnapshot, WorkerCmd, WorkerEvent};

/// Active top-level navigation view (7 dedicated executive views).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Optimizations,
    AppReplacements,
    PlanApply,
    Doctor,
    Rollback,
    Maintenance,
    UnattendBuilder,
}

impl NavTab {
    pub const ALL: &'static [Self] = &[
        Self::Optimizations,
        Self::AppReplacements,
        Self::PlanApply,
        Self::Doctor,
        Self::Rollback,
        Self::Maintenance,
        Self::UnattendBuilder,
    ];

    /// Function-key label rendered in the horizontal console tab bar (`F1`..`F7`).
    #[must_use]
    pub const fn fkey_label(self) -> &'static str {
        match self {
            Self::Optimizations => "F1",
            Self::AppReplacements => "F2",
            Self::PlanApply => "F3",
            Self::Doctor => "F4",
            Self::Rollback => "F5",
            Self::Maintenance => "F6",
            Self::UnattendBuilder => "F7",
        }
    }

    /// Compact uppercase tab name fitting cleanly across 760px..1080px horizontal terminal bars.
    #[must_use]
    pub const fn console_tab_label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Optimizations, Lang::En) => "OPTIMIZE",
            (Self::Optimizations, Lang::Es) => "OPTIMIZAR",
            (Self::AppReplacements, _) => "APPS",
            (Self::PlanApply, _) => "PLAN",
            (Self::Doctor, _) => "DOCTOR",
            (Self::Rollback, _) => "ROLLBACK",
            (Self::Maintenance, Lang::En) => "MAINT",
            (Self::Maintenance, Lang::Es) => "MANT",
            (Self::UnattendBuilder, _) => "UNATTEND",
        }
    }

    /// Resolves a zero-based function key index (`0` = F1 .. `6` = F7) to a `NavTab`.
    #[must_use]
    pub const fn from_fkey_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Optimizations),
            1 => Some(Self::AppReplacements),
            2 => Some(Self::PlanApply),
            3 => Some(Self::Doctor),
            4 => Some(Self::Rollback),
            5 => Some(Self::Maintenance),
            6 => Some(Self::UnattendBuilder),
            _ => None,
        }
    }

    #[allow(dead_code)]
    #[must_use]
    pub const fn title_for(self, lang: Lang) -> &'static str {
        let s = i18n::strings(lang);
        match self {
            Self::Optimizations => s.nav_optimizations,
            Self::AppReplacements => s.nav_apps,
            Self::PlanApply => s.nav_plan_apply,
            Self::Doctor => s.nav_doctor,
            Self::Rollback => s.nav_rollback,
            Self::Maintenance => s.nav_maintenance,
            Self::UnattendBuilder => s.nav_unattend,
        }
    }

    #[allow(dead_code)]
    #[must_use]
    pub const fn subtitle_for(self, lang: Lang) -> &'static str {
        let s = i18n::strings(lang);
        match self {
            Self::Optimizations => s.nav_optimizations_subtitle,
            Self::AppReplacements => s.nav_apps_subtitle,
            Self::PlanApply => s.nav_plan_apply_subtitle,
            Self::Doctor => s.nav_doctor_subtitle,
            Self::Rollback => s.nav_rollback_subtitle,
            Self::Maintenance => s.nav_maintenance_subtitle,
            Self::UnattendBuilder => s.nav_unattend_subtitle,
        }
    }

    #[allow(dead_code)]
    #[must_use]
    pub const fn icon(self) -> NavIcon {
        match self {
            Self::Optimizations => NavIcon::Optimizations,
            Self::AppReplacements => NavIcon::AppReplacements,
            Self::PlanApply => NavIcon::PlanApply,
            Self::Doctor => NavIcon::Doctor,
            Self::Rollback => NavIcon::Rollback,
            Self::Maintenance => NavIcon::Maintenance,
            Self::UnattendBuilder => NavIcon::UnattendBuilder,
        }
    }
}

/// Quick live-state filter on the `Optimizations` view (`All` / `Drifted` / `Custom` / `WinDust`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptLiveStateFilter {
    #[default]
    All,
    Drifted,
    Custom,
    WinDust,
}

impl OptLiveStateFilter {
    #[allow(dead_code)]
    pub const ALL: &'static [Self] = &[Self::All, Self::Drifted, Self::Custom, Self::WinDust];

    #[allow(dead_code)]
    #[must_use]
    pub const fn label(self, lang: Lang) -> &'static str {
        let s = i18n::strings(lang);
        match self {
            Self::All => s.filter_all,
            Self::Drifted => s.filter_drifted,
            Self::Custom => s.filter_custom,
            Self::WinDust => s.filter_windust,
        }
    }
}

/// FirstLogon WinDust bootstrap mode inside the Unattend Builder form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnattendWindustMode {
    #[default]
    OfflineUsb,
    Sha256Url,
    None,
}

/// Headless-testable state for the `Unattend Builder` view.
/// Preview XML is regenerated ONLY on form edits (strict 0% idle CPU invariant).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnattendBuilderState {
    pub config: UnattendConfig,
    pub windust_mode: UnattendWindustMode,
    pub embedded_profile_id: String,
    pub url_input: String,
    pub sha256_input: String,
    pub url_profile_id: String,
    pub display_name_input: String,
    pub password_input: String,
    pub output_path: String,
    pub cached_xml_preview: String,
    pub validation_error: Option<String>,
    pub preview_generation_count: usize,
    pub last_save_notice: Option<StatusNotice>,
}

impl UnattendBuilderState {
    #[must_use]
    pub fn new(default_output_path: PathBuf) -> Self {
        let config = UnattendConfig::default();
        let mut state = Self {
            config,
            windust_mode: UnattendWindustMode::OfflineUsb,
            embedded_profile_id: "safe-debloat".to_owned(),
            url_input: "https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe"
                .to_owned(),
            sha256_input: String::new(),
            url_profile_id: "safe-debloat".to_owned(),
            display_name_input: String::new(),
            password_input: String::new(),
            output_path: default_output_path.to_string_lossy().into_owned(),
            cached_xml_preview: String::new(),
            validation_error: None,
            preview_generation_count: 0,
            last_save_notice: None,
        };
        state.rebuild_preview();
        state
    }

    /// Synchronizes form inputs into `self.config` and deterministically refreshes the XML preview
    /// and validation error state. Called ONLY when inputs change, never per frame.
    pub fn rebuild_preview(&mut self) {
        self.config.display_name = if self.display_name_input.trim().is_empty() {
            None
        } else {
            Some(self.display_name_input.clone())
        };
        self.config.password = if self.password_input.is_empty() {
            None
        } else {
            Some(self.password_input.clone())
        };
        self.config.windust_source = match self.windust_mode {
            UnattendWindustMode::OfflineUsb => UnattendWindustSource::EmbeddedProfile {
                profile_id: self.embedded_profile_id.clone(),
            },
            UnattendWindustMode::Sha256Url => UnattendWindustSource::Sha256Url {
                url: self.url_input.clone(),
                sha256: self.sha256_input.clone(),
                profile_id: if self.url_profile_id.trim().is_empty() {
                    None
                } else {
                    Some(self.url_profile_id.clone())
                },
            },
            UnattendWindustMode::None => UnattendWindustSource::None,
        };

        self.preview_generation_count += 1;
        match generate_autounattend_xml(&self.config) {
            Ok(xml) => {
                self.validation_error = None;
                self.cached_xml_preview = xml;
            }
            Err(err) => {
                self.validation_error = Some(err.to_string());
                self.cached_xml_preview.clear();
            }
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
    #[allow(dead_code)]
    #[must_use]
    pub const fn label_for(self, lang: Lang) -> &'static str {
        let s = i18n::strings(lang);
        match self {
            Self::All => s.filter_all,
            Self::Safe => s.filter_safe,
            Self::OptIn => s.filter_opt_in,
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
    #[allow(dead_code)]
    #[must_use]
    pub const fn label_for(self, lang: Lang) -> &'static str {
        let s = i18n::strings(lang);
        match self {
            Self::All => s.filter_all_tiers,
            Self::Stable => s.filter_stable,
            Self::RustEdge => s.filter_rust_edge,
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
        custom_overrides: Vec<String>,
        has_tier1_steps: bool,
        tier1_warnings: Vec<String>,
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

/// Single streamed output line displayed inside the `Maintenance` Live Log Console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenanceLogEntry {
    pub task: MaintenanceTaskId,
    pub line: String,
    pub is_stderr: bool,
}

/// Inline modal for importing/exporting `profile.toml` or exporting an auditable `.ps1` plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileIoMode {
    Import,
    Export,
    ExportPs1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileIoModal {
    pub mode: ProfileIoMode,
    pub path_input: String,
}

/// Target item selected from the `Ctrl+K` quick-search palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteTarget {
    Optimization {
        id: String,
        category: OptimizationCategory,
    },
    App {
        id: String,
        category: AppCategory,
    },
    Maintenance {
        task: MaintenanceTaskId,
    },
}

/// Single ranked search hit rendered inside the `Ctrl+K` quick-search palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteResult {
    pub target: PaletteTarget,
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub id: String,
}

/// Headless-testable state for the `Ctrl+K` quick-search palette overlay.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuickSearchState {
    pub open: bool,
    pub query: String,
    pub selected_index: usize,
    pub needs_focus: bool,
}

/// Sub-mode switch inside the `[F1] OPTIMIZE` console view (`[TWEAKS]` vs `[POWER/DNS/PRESETS]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptSubMode {
    #[default]
    Tweaks,
    PowerDnsPresets,
}

/// Maximum number of lines retained in the bottom console output ring buffer.
pub const CONSOLE_LOG_MAX_LINES: usize = 200;

/// Single timestamped stdout-style line displayed in the bottom `-- CONSOLE OUTPUT --` pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleLogLine {
    pub timestamp: String,
    pub tone: Tone,
    pub text: String,
}

/// Formats current UTC wall-clock time as `HH:MM:SS` using only `std::time` (zero extra deps).
#[must_use]
pub fn current_console_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day_secs = secs % 86_400;
    let h = day_secs / 3_600;
    let m = (day_secs % 3_600) / 60;
    let s = day_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Formats a concise shell-style command summary for the bottom console log.
#[must_use]
pub fn describe_worker_cmd(cmd: &WorkerCmd) -> String {
    match cmd {
        WorkerCmd::RefreshAll { .. } => "refresh --offline".to_owned(),
        WorkerCmd::RefreshLiveState => "status --live-state".to_owned(),
        WorkerCmd::ProbeAll => "apps --probe".to_owned(),
        WorkerCmd::RefreshPlan { source, .. } => match source {
            PlanSource::BuiltinProfile(id) => format!("plan --profile {id}"),
            PlanSource::UserProfile(profile) => format!("plan --user-profile {}", profile.name),
            PlanSource::Custom { name, .. } => format!("plan --custom {name}"),
        },
        WorkerCmd::Apply { plan, opts } => {
            if opts.dry_run {
                format!("apply --profile {} --dry-run", plan.profile_name)
            } else {
                format!("apply --profile {}", plan.profile_name)
            }
        }
        WorkerCmd::RefreshDoctor => "doctor --scan".to_owned(),
        WorkerCmd::DoctorFix { dry_run } => {
            if *dry_run {
                "doctor --fix --dry-run".to_owned()
            } else {
                "doctor --fix".to_owned()
            }
        }
        WorkerCmd::RefreshStatus => "status --history".to_owned(),
        WorkerCmd::Rollback { target, dry_run } => {
            let tgt = match target {
                RollbackTarget::Last => "--last".to_owned(),
                RollbackTarget::All => "--all".to_owned(),
                RollbackTarget::Session(id) => format!("--session {id}"),
            };
            if *dry_run {
                format!("rollback {tgt} --dry-run")
            } else {
                format!("rollback {tgt}")
            }
        }
        WorkerCmd::ExportProfile { path, .. } => format!("profile export {}", path.display()),
        WorkerCmd::ImportProfile { path } => format!("profile import {}", path.display()),
        WorkerCmd::ExportPlanPs1 { path, .. } => format!("plan --export-ps1 {}", path.display()),
        WorkerCmd::SyncCatalog => "catalog sync --verify-ed25519".to_owned(),
        WorkerCmd::UpgradeApps { dry_run } => {
            if *dry_run {
                "upgrade --dry-run".to_owned()
            } else {
                "upgrade --apply".to_owned()
            }
        }
        WorkerCmd::RefreshDriftGuard => "drift-guard status".to_owned(),
        WorkerCmd::EnableDriftGuard { config } => {
            if config.auto_fix {
                "drift-guard enable --auto-fix".to_owned()
            } else {
                "drift-guard enable --notify-only".to_owned()
            }
        }
        WorkerCmd::DisableDriftGuard => "drift-guard disable".to_owned(),
        WorkerCmd::RunMaintenance { task, dry_run, .. } => {
            if *dry_run {
                format!("maint {} --dry-run", task.as_str())
            } else {
                format!("maint {}", task.as_str())
            }
        }
        WorkerCmd::SaveAutounattendXml { path, .. } => {
            format!("unattend save {}", path.display())
        }
        WorkerCmd::OpenDefaultApps => "shell open ms-settings:defaultapps".to_owned(),
        WorkerCmd::Shutdown => "worker shutdown".to_owned(),
    }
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
    pub catalog_trust: CatalogTrustState,
    pub paths: WinDustPaths,
    pub renderer_label: &'static str,

    pub active_tab: NavTab,
    pub lang: Lang,
    pub busy_label: Option<String>,
    pub notice: StatusNotice,

    // Selection state (shared across Optimizations & App Replacements)
    pub active_preset_id: Option<String>,
    pub custom_profile_name: String,
    pub selected_optimizations: BTreeSet<String>,
    pub selected_apps: BTreeSet<String>,
    pub ifeo_taskmgr_app: Option<String>,
    pub selected_app_presets: Vec<AppPresetId>,
    pub selected_power_scheme: Option<PowerSchemePreset>,
    pub selected_dns_preset: Option<DnsPreset>,

    // Optimizations view UI state
    pub allow_tier1: bool,
    pub opt_sub_mode: OptSubMode,
    pub opt_search_query: String,
    pub opt_safety_filter: OptSafetyFilter,
    pub opt_live_state_filter: OptLiveStateFilter,
    pub expanded_opt_categories: BTreeSet<String>,
    #[allow(dead_code)]
    pub expanded_opt_details: BTreeSet<String>,
    pub focused_opt_id: Option<String>,
    pub live_state: Option<LiveStateSnapshot>,
    pub live_state_error: Option<String>,

    // App Replacements view UI state
    pub selected_app_category: Option<AppCategory>,
    pub app_tier_filter: AppTierFilter,
    pub app_search_query: String,
    pub focused_app_id: Option<String>,
    pub app_probes: BTreeMap<String, InstallProbe>,
    pub last_upgrade: Option<UpgradeReport>,
    pub upgrade_error: Option<String>,

    // Quick search palette (`Ctrl+K`) and jump-to-target navigation state
    pub palette: QuickSearchState,
    pub highlighted_opt_id: Option<String>,
    pub scroll_to_opt_id: Option<String>,
    pub highlighted_app_id: Option<String>,
    pub scroll_to_app_id: Option<String>,
    pub highlighted_maintenance_task: Option<MaintenanceTaskId>,
    pub scroll_to_maintenance_task: Option<MaintenanceTaskId>,
    pub focused_maintenance_task: MaintenanceTaskId,

    // Bottom stdout-style console log ring buffer
    pub console_log: Vec<ConsoleLogLine>,
    pub console_log_expanded: bool,

    // Plan & Apply options and results
    pub skip_restore_point: bool,
    pub keep_partial: bool,
    pub force_pending_reboot: bool,
    pub current_plan: Option<ExecutionPlan>,
    pub plan_error: Option<String>,
    pub preflight: Option<PreflightReport>,
    pub last_apply: Option<ApplyReport>,

    // Doctor & Drift Guard state
    pub doctor_report: Option<DoctorReport>,
    pub doctor_error: Option<String>,
    pub last_doctor_fix: Option<DoctorFixReport>,
    pub drift_guard_status: Option<DriftGuardStatus>,
    pub drift_guard_error: Option<String>,
    pub drift_guard_trigger: DriftGuardTrigger,
    pub drift_guard_auto_fix: bool,

    // Rollback & Status state
    pub status_report: Option<StatusReport>,
    pub status_error: Option<String>,
    pub selected_session_id: Option<String>,
    pub last_rollback: Option<RollbackReport>,

    // Maintenance view state (strict 0% idle CPU: live log updates via worker events only)
    pub maintenance_running: Option<MaintenanceTaskId>,
    pub maintenance_cancel: Option<Arc<AtomicBool>>,
    pub maintenance_logs: Vec<MaintenanceLogEntry>,
    pub last_maintenance_result: Option<MaintenanceResult>,
    pub maintenance_error: Option<String>,

    // Unattend Builder view state (deterministic preview regenerated only on edits)
    pub unattend: UnattendBuilderState,

    // Left rail static system telemetry
    pub system: SystemSnapshot,

    // Modals
    pub pending_confirm: Option<PendingConfirm>,
    pub profile_modal: Option<ProfileIoModal>,
}

impl GuiState {
    /// Initializes GUI state from a validated catalog and trust provenance, defaulting to `stable`.
    #[must_use]
    pub fn new(
        catalog: Arc<Catalog>,
        catalog_trust: CatalogTrustState,
        paths: WinDustPaths,
        renderer_label: &'static str,
    ) -> Self {
        let mut expanded = BTreeSet::new();
        expanded.insert(OptimizationCategory::PrivacyTelemetry.as_str().to_owned());
        expanded.insert(OptimizationCategory::AiCopilot.as_str().to_owned());

        let default_unattend_path = paths.home.join("autounattend.xml");
        let initial_opt_id = all_optimizations().first().map(|item| item.id.to_owned());
        let initial_app_id = catalog.apps.first().map(|app| app.id.clone());
        let app_count = catalog.apps.len();
        let opt_count = all_optimizations().len();
        let initial_log = vec![ConsoleLogLine {
            timestamp: current_console_timestamp(),
            tone: Tone::Neutral,
            text: format!(
                "windust v{} ready ({opt_count} optimizations, {app_count} apps, offline-first)",
                env!("CARGO_PKG_VERSION")
            ),
        }];
        let mut state = Self {
            catalog,
            catalog_trust,
            paths,
            renderer_label,
            active_tab: NavTab::Optimizations,
            lang: i18n::detect_system_lang(),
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
            selected_app_presets: Vec::new(),
            selected_power_scheme: None,
            selected_dns_preset: None,
            allow_tier1: false,
            opt_sub_mode: OptSubMode::Tweaks,
            opt_search_query: String::new(),
            opt_safety_filter: OptSafetyFilter::All,
            opt_live_state_filter: OptLiveStateFilter::All,
            expanded_opt_categories: expanded,
            expanded_opt_details: BTreeSet::new(),
            focused_opt_id: initial_opt_id,
            live_state: None,
            live_state_error: None,
            selected_app_category: None,
            app_tier_filter: AppTierFilter::All,
            app_search_query: String::new(),
            focused_app_id: initial_app_id,
            app_probes: BTreeMap::new(),
            last_upgrade: None,
            upgrade_error: None,
            palette: QuickSearchState::default(),
            highlighted_opt_id: None,
            scroll_to_opt_id: None,
            highlighted_app_id: None,
            scroll_to_app_id: None,
            highlighted_maintenance_task: None,
            scroll_to_maintenance_task: None,
            focused_maintenance_task: MaintenanceTaskId::ALL[0],
            console_log: initial_log,
            console_log_expanded: false,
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
            drift_guard_status: None,
            drift_guard_error: None,
            drift_guard_trigger: DriftGuardTrigger::Logon,
            drift_guard_auto_fix: false,
            status_report: None,
            status_error: None,
            selected_session_id: None,
            last_rollback: None,
            maintenance_running: None,
            maintenance_cancel: None,
            maintenance_logs: Vec::new(),
            last_maintenance_result: None,
            maintenance_error: None,
            unattend: UnattendBuilderState::new(default_unattend_path),
            system: SystemSnapshot {
                windows_build: None,
                windows_display_version: None,
                windows_edition: None,
                elevated: None,
                winget_available: false,
                is_battery_device: None,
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

    /// Switches the active UI language (`EN` / `ES`) instantaneously with 0% idle CPU.
    pub fn set_lang(&mut self, lang: Lang) {
        self.lang = lang;
    }

    /// Appends a timestamped stdout-style line to the bottom console output ring buffer.
    pub fn push_console_log(&mut self, tone: Tone, text: impl Into<String>) {
        self.console_log.push(ConsoleLogLine {
            timestamp: current_console_timestamp(),
            tone,
            text: text.into(),
        });
        if self.console_log.len() > CONSOLE_LOG_MAX_LINES {
            let overflow = self.console_log.len() - CONSOLE_LOG_MAX_LINES;
            self.console_log.drain(0..overflow);
        }
    }

    /// Logs a dispatched worker command (`$ <cmd>`) into the bottom console output buffer.
    pub fn log_worker_cmd(&mut self, cmd: &WorkerCmd) {
        let summary = describe_worker_cmd(cmd);
        self.push_console_log(Tone::Neutral, format!("$ {summary}"));
    }

    /// Toggles the bottom console output pane between compact (3 lines) and expanded height.
    pub fn toggle_console_log_expanded(&mut self) {
        self.console_log_expanded = !self.console_log_expanded;
    }

    /// Switches the active console view tab (`F1`..`F7`).
    pub fn switch_tab(&mut self, tab: NavTab) {
        self.active_tab = tab;
    }

    /// Returns visible optimization IDs matching the active filters in canonical category order.
    #[must_use]
    pub fn visible_optimization_ids(&self) -> Vec<&'static str> {
        let mut ids = Vec::new();
        for &cat in OptimizationCategory::ALL {
            for item in optimizations_by_category(cat) {
                if self.optimization_matches_filter(&item) {
                    ids.push(item.id);
                }
            }
        }
        ids
    }

    /// Moves the focused optimization cursor up (`-1`) or down (`+1`) within `visible_ids` (wrapping cleanly).
    pub fn move_opt_focus_in(&mut self, delta: isize, visible_ids: &[&str]) {
        if visible_ids.is_empty() {
            self.focused_opt_id = None;
            return;
        }
        let current = self
            .focused_opt_id
            .as_deref()
            .and_then(|id| visible_ids.iter().position(|c| *c == id))
            .map_or(if delta >= 0 { -1_isize } else { 0_isize }, |i| i as isize);
        let next = (current + delta).rem_euclid(visible_ids.len() as isize) as usize;
        let next_id = visible_ids[next].to_owned();
        self.focused_opt_id = Some(next_id.clone());
        self.scroll_to_opt_id = Some(next_id);
    }

    /// Moves the focused optimization cursor across currently visible optimizations.
    pub fn move_opt_focus(&mut self, delta: isize) {
        let visible = self.visible_optimization_ids();
        self.move_opt_focus_in(delta, &visible);
    }

    /// Toggles selection of the currently focused optimization (respecting the Tier 1 opt-in gate).
    /// Returns `true` when selection state changed.
    pub fn toggle_focused_optimization(&mut self) -> bool {
        let Some(opt_id) = self.focused_opt_id.clone() else {
            return false;
        };
        let Some(item) = all_optimizations().iter().find(|i| i.id == opt_id) else {
            return false;
        };
        if item.tier() == OptimizationTier::Tier1 && !self.allow_tier1 {
            return false;
        }
        let next = !self.is_optimization_selected(&opt_id);
        self.set_optimization_selected(&opt_id, next);
        true
    }

    /// Returns visible catalog app IDs matching active filters in deterministic category/rank order.
    #[must_use]
    pub fn visible_app_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        let categories: Vec<AppCategory> = if let Some(cat) = self.selected_app_category {
            vec![cat]
        } else {
            self.catalog.categories_present()
        };
        for cat in categories {
            for app in self.catalog.apps_in_category(cat) {
                if self.app_matches_filter(&app.id) {
                    ids.push(app.id.clone());
                }
            }
        }
        ids
    }

    /// Moves the focused application cursor up (`-1`) or down (`+1`) within `visible_ids` (wrapping cleanly).
    pub fn move_app_focus_in(&mut self, delta: isize, visible_ids: &[String]) {
        if visible_ids.is_empty() {
            self.focused_app_id = None;
            return;
        }
        let current = self
            .focused_app_id
            .as_deref()
            .and_then(|id| visible_ids.iter().position(|c| c == id))
            .map_or(if delta >= 0 { -1_isize } else { 0_isize }, |i| i as isize);
        let next = (current + delta).rem_euclid(visible_ids.len() as isize) as usize;
        let next_id = visible_ids[next].clone();
        self.focused_app_id = Some(next_id.clone());
        self.scroll_to_app_id = Some(next_id);
    }

    /// Moves the focused application cursor across currently visible catalog apps.
    pub fn move_app_focus(&mut self, delta: isize) {
        let visible = self.visible_app_ids();
        self.move_app_focus_in(delta, &visible);
    }

    /// Toggles selection of the currently focused catalog application.
    /// Returns `true` when selection state changed.
    pub fn toggle_focused_app(&mut self) -> bool {
        let Some(app_id) = self.focused_app_id.clone() else {
            return false;
        };
        if self.catalog.find_app(&app_id).is_none() {
            return false;
        }
        let next = !self.is_app_selected(&app_id);
        self.set_app_selected(&app_id, next);
        true
    }

    /// Returns whether a curated application cohesion preset is currently selected.
    #[must_use]
    pub fn is_app_preset_selected(&self, preset: AppPresetId) -> bool {
        self.selected_app_presets.contains(&preset)
    }

    /// Selects or deselects a curated application cohesion preset, maintaining canonical order.
    pub fn set_app_preset_selected(&mut self, preset: AppPresetId, selected: bool) {
        if selected {
            if !self.selected_app_presets.contains(&preset) {
                self.selected_app_presets.push(preset);
                self.selected_app_presets.sort_by_key(|p| {
                    AppPresetId::ALL
                        .iter()
                        .position(|candidate| candidate == p)
                        .unwrap_or(usize::MAX)
                });
            }
        } else {
            self.selected_app_presets.retain(|p| *p != preset);
        }
    }

    /// Updates the optional Power Scheme preset included in `PlanOptions`.
    pub fn set_power_scheme(&mut self, scheme: Option<PowerSchemePreset>) {
        self.selected_power_scheme = scheme;
    }

    /// Updates the optional DNS preset included in `PlanOptions`.
    pub fn set_dns_preset(&mut self, preset: Option<DnsPreset>) {
        self.selected_dns_preset = preset;
    }

    /// Refreshes the cached `autounattend.xml` preview after a form edit.
    pub fn rebuild_unattend_preview(&mut self) {
        self.unattend.rebuild_preview();
    }

    /// Builds `WorkerCmd::SaveAutounattendXml` when the current `UnattendConfig` and path are valid.
    #[must_use]
    pub fn save_autounattend_cmd(&self) -> Option<WorkerCmd> {
        let trimmed = self.unattend.output_path.trim();
        if trimmed.is_empty() || self.unattend.validation_error.is_some() {
            return None;
        }
        Some(WorkerCmd::SaveAutounattendXml {
            path: PathBuf::from(trimmed),
            config: self.unattend.config.clone(),
        })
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

    #[allow(dead_code)]
    #[must_use]
    pub fn is_category_expanded(&self, category: OptimizationCategory) -> bool {
        self.expanded_opt_categories.contains(category.as_str())
    }

    #[allow(dead_code)]
    pub fn toggle_category_expanded(&mut self, category: OptimizationCategory) {
        let key = category.as_str();
        if self.expanded_opt_categories.contains(key) {
            self.expanded_opt_categories.remove(key);
        } else {
            self.expanded_opt_categories.insert(key.to_owned());
        }
    }

    #[allow(dead_code)]
    #[must_use]
    pub fn is_opt_details_expanded(&self, opt_id: &str) -> bool {
        self.expanded_opt_details.contains(opt_id)
    }

    #[allow(dead_code)]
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

    /// Toggles explicit Tier 1 opt-in. Disabling Tier 1 immediately clears any selected Tier 1 items
    /// while leaving Tier 0 selections intact.
    pub fn set_allow_tier1(&mut self, allow: bool) {
        self.allow_tier1 = allow;
        if !allow {
            for item in all_optimizations() {
                if item.tier() == OptimizationTier::Tier1 {
                    self.selected_optimizations.remove(item.id);
                }
            }
            self.sync_active_preset_match();
        }
    }

    /// Returns currently selected Tier 1 optimization IDs in canonical order.
    #[allow(dead_code)]
    #[must_use]
    pub fn selected_tier1_optimization_ids(&self) -> Vec<String> {
        all_optimizations()
            .iter()
            .filter(|item| {
                item.tier() == OptimizationTier::Tier1
                    && self.selected_optimizations.contains(item.id)
            })
            .map(|item| item.id.to_owned())
            .collect()
    }

    /// Returns `true` when the detected host OS edition is Windows 11 Home.
    #[must_use]
    pub fn is_windows_home(&self) -> bool {
        self.system.windows_edition == Some(WindowsEdition::Home)
    }

    /// Returns an inline Windows 11 Home edition notice for features gated to Pro/Enterprise/Education.
    /// WSL2 (`feature_wsl2`) intentionally returns `None` so it remains selectable on Windows 11 Home.
    #[must_use]
    pub fn home_edition_warning_for_opt(&self, opt_id: &str) -> Option<&'static str> {
        if !self.is_windows_home() {
            return None;
        }
        match opt_id {
            "wu_security_only_wufb" => Some(
                "Windows 11 Home detected: Windows Update for Business (WUfB) deferral policies require Pro, Enterprise, or Education and are blocked in pre-flight on Home.",
            ),
            "feature_windows_sandbox" => Some(
                "Windows 11 Home detected: Windows Sandbox requires Windows 11 Pro, Enterprise, or Education and is unavailable on Home.",
            ),
            "feature_hyper_v" => Some(
                "Windows 11 Home detected: Hyper-V requires Windows 11 Pro, Enterprise, or Education and is unavailable on Home.",
            ),
            _ => None,
        }
    }

    /// Collects explicit Tier 1 confirmation warnings (online Store restore / reboot required) for `plan`.
    #[must_use]
    pub fn tier1_warnings_for_plan(&self, plan: &ExecutionPlan) -> Vec<String> {
        if !plan.has_tier1_steps {
            return Vec::new();
        }
        let mut warnings = Vec::new();
        let appx_steps: Vec<(&str, &str)> = plan
            .steps
            .iter()
            .filter_map(|step| match step {
                PlanStep::RemoveAppxPackage {
                    package_family_name,
                    store_id,
                    ..
                } => Some((package_family_name.as_str(), store_id.as_str())),
                _ => None,
            })
            .collect();
        if !appx_steps.is_empty() {
            warnings.push(format!(
                "Appx Bloatware Removal ({} package(s)): rollback requires online Microsoft Store / WinGet connectivity using saved StoreId metadata (offline restore is not possible).",
                appx_steps.len()
            ));
        }

        let feature_count = plan
            .steps
            .iter()
            .filter(|step| matches!(step, PlanStep::ConfigureOptionalFeature { .. }))
            .count();
        if feature_count > 0 {
            warnings.push(format!(
                "Windows Optional Features ({feature_count} feature group(s)): enabling or disabling features via DISM (/NoRestart) may require a Windows reboot to complete."
            ));
        }

        for w in &plan.warnings {
            if !warnings.iter().any(|existing| existing == w) {
                warnings.push(w.clone());
            }
        }
        warnings
    }

    /// Builds the reinforced `PendingConfirm::ApplyPlan` payload including custom override and Tier 1 warnings.
    #[must_use]
    pub fn build_apply_confirm(&self, plan: &ExecutionPlan) -> PendingConfirm {
        PendingConfirm::ApplyPlan {
            profile_name: plan.profile_name.clone(),
            step_count: plan.steps.len(),
            requires_admin: plan.requires_admin,
            custom_overrides: self.custom_override_optimizations_for_plan(plan),
            has_tier1_steps: plan.has_tier1_steps,
            tier1_warnings: self.tier1_warnings_for_plan(plan),
        }
    }

    /// Builds `PlanOptions` matching current GUI toggles (Tier 1 remains false unless explicitly opted in).
    #[must_use]
    pub fn plan_options(&self) -> PlanOptions {
        PlanOptions {
            skip_restore_point: self.skip_restore_point,
            allow_tier1: self.allow_tier1,
            power_scheme: self.selected_power_scheme,
            dns_preset: self.selected_dns_preset,
            app_presets: self.selected_app_presets.clone(),
        }
    }

    /// Builds the `DriftGuardConfig` matching the Doctor Drift Guard card controls (notify-only by default).
    #[must_use]
    pub fn drift_guard_config(&self) -> DriftGuardConfig {
        DriftGuardConfig {
            auto_fix: self.drift_guard_auto_fix,
            trigger: self.drift_guard_trigger,
        }
    }

    /// Prepares shared cancellation state and builds `WorkerCmd::RunMaintenance` for `task`.
    pub fn start_maintenance_cmd(&mut self, task: MaintenanceTaskId, dry_run: bool) -> WorkerCmd {
        let cancel = Arc::new(AtomicBool::new(false));
        self.maintenance_running = Some(task);
        self.maintenance_cancel = Some(Arc::clone(&cancel));
        self.maintenance_error = None;
        WorkerCmd::RunMaintenance {
            task,
            dry_run,
            cancel,
        }
    }

    /// Signals cooperative cancellation to the currently running maintenance task (if any).
    pub fn cancel_maintenance(&mut self) -> bool {
        if let Some(flag) = &self.maintenance_cancel {
            flag.store(true, Ordering::SeqCst);
            self.notice = StatusNotice {
                tone: Tone::Warn,
                message: "Cancellation requested for active maintenance task...".to_owned(),
            };
            true
        } else {
            false
        }
    }

    /// Clears the monospace Live Log Console buffer.
    pub fn clear_maintenance_logs(&mut self) {
        self.maintenance_logs.clear();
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

    /// Default path pre-filled in the inline `Export .ps1` modal.
    #[must_use]
    pub fn default_ps1_export_path(&self) -> PathBuf {
        let raw_name = self
            .current_plan
            .as_ref()
            .map_or(self.custom_profile_name.as_str(), |p| {
                p.profile_name.as_str()
            });
        let safe_name: String = raw_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let stem = if safe_name.trim_matches('-').is_empty() {
            "windust-plan"
        } else {
            safe_name.as_str()
        };
        self.paths.home.join("profiles").join(format!("{stem}.ps1"))
    }

    pub fn open_profile_modal(&mut self, mode: ProfileIoMode) {
        let default_path = match mode {
            ProfileIoMode::Import | ProfileIoMode::Export => self.default_profile_path(),
            ProfileIoMode::ExportPs1 => self.default_ps1_export_path(),
        };
        self.profile_modal = Some(ProfileIoModal {
            mode,
            path_input: default_path.to_string_lossy().into_owned(),
        });
    }

    /// Returns the latest live optimization status record if live inspection has completed.
    #[must_use]
    pub fn live_optimization_status(&self, opt_id: &str) -> Option<&LiveOptimizationStatus> {
        self.live_state
            .as_ref()
            .and_then(|snap| snap.optimizations.get(opt_id))
    }

    /// Returns the latest live classification (`DEFAULT`/`WINDUST`/`CUSTOM`/`DRIFTED`) for an optimization.
    #[must_use]
    pub fn live_optimization_state(&self, opt_id: &str) -> Option<LiveItemState> {
        self.live_state
            .as_ref()
            .and_then(|snap| snap.optimization_state(opt_id))
    }

    /// Returns `true` when `opt_id` is currently selected AND classified as `UserCustom` on this host.
    #[must_use]
    pub fn is_selected_custom_override(&self, opt_id: &str) -> bool {
        self.is_optimization_selected(opt_id)
            && self.live_optimization_state(opt_id) == Some(LiveItemState::UserCustom)
    }

    /// Returns currently selected optimization IDs (in canonical order) classified as `UserCustom`.
    #[allow(dead_code)]
    #[must_use]
    pub fn selected_custom_override_ids(&self) -> Vec<String> {
        all_optimizations()
            .iter()
            .filter(|item| self.is_selected_custom_override(item.id))
            .map(|item| item.id.to_owned())
            .collect()
    }

    /// Returns planned optimization IDs inside `plan` whose live OS state is `UserCustom`.
    #[must_use]
    pub fn custom_override_optimizations_for_plan(&self, plan: &ExecutionPlan) -> Vec<String> {
        plan.optimizations
            .iter()
            .filter(|id| self.live_optimization_state(id) == Some(LiveItemState::UserCustom))
            .cloned()
            .collect()
    }

    /// Opens the `Ctrl+K` quick-search palette and focuses its text input.
    pub fn open_palette(&mut self) {
        self.palette.open = true;
        self.palette.selected_index = 0;
        self.palette.needs_focus = true;
    }

    /// Toggles the `Ctrl+K` quick-search palette.
    pub fn toggle_palette(&mut self) {
        if self.palette.open {
            self.close_palette();
        } else {
            self.open_palette();
        }
    }

    /// Closes the `Ctrl+K` quick-search palette and clears its ephemeral query.
    pub fn close_palette(&mut self) {
        self.palette.open = false;
        self.palette.query.clear();
        self.palette.selected_index = 0;
        self.palette.needs_focus = false;
    }

    /// Moves the highlighted result row inside the `Ctrl+K` quick-search palette.
    pub fn palette_move_selection(&mut self, delta: isize, total: usize) {
        if total == 0 {
            self.palette.selected_index = 0;
            return;
        }
        let current = self.palette.selected_index.min(total - 1) as isize;
        let next = (current + delta).rem_euclid(total as isize) as usize;
        self.palette.selected_index = next;
    }

    /// Filters and ranks all optimizations and catalog apps against `self.palette.query`.
    #[must_use]
    pub fn quick_search_results(&self) -> Vec<PaletteResult> {
        let query = self.palette.query.trim().to_ascii_lowercase();
        let mut ranked: Vec<(u8, u8, PaletteResult)> = Vec::new();

        for item in all_optimizations() {
            let id_lower = item.id.to_ascii_lowercase();
            let title_lower = item.title.to_ascii_lowercase();
            let cat_lower = item.category.title().to_ascii_lowercase();
            let desc_lower = item.description.to_ascii_lowercase();
            let impact_lower = item.impact.to_ascii_lowercase();

            let score = if query.is_empty() {
                Some(2)
            } else if id_lower == query || title_lower == query {
                Some(0)
            } else if id_lower.starts_with(&query) || title_lower.starts_with(&query) {
                Some(1)
            } else if title_lower.contains(&query) || id_lower.contains(&query) {
                Some(2)
            } else if cat_lower.contains(&query) {
                Some(3)
            } else if desc_lower.contains(&query) || impact_lower.contains(&query) {
                Some(4)
            } else {
                None
            };

            if let Some(rank_score) = score {
                let badge = if item.tier() == OptimizationTier::Tier1 {
                    "TIER 1".to_owned()
                } else {
                    "OPT".to_owned()
                };
                ranked.push((
                    rank_score,
                    0,
                    PaletteResult {
                        target: PaletteTarget::Optimization {
                            id: item.id.to_owned(),
                            category: item.category,
                        },
                        title: item.title.to_owned(),
                        subtitle: format!("{}  |  {}", item.category.title(), item.id),
                        badge,
                        id: item.id.to_owned(),
                    },
                ));
            }
        }

        for app in &self.catalog.apps {
            let id_lower = app.id.to_ascii_lowercase();
            let name_lower = app.name.to_ascii_lowercase();
            let cat_lower = app.category.title().to_ascii_lowercase();
            let replaces_entry = app.replaces.as_deref().unwrap_or("");
            let replaces_lower = replaces_entry.to_ascii_lowercase();
            let replaces_cat_lower = app.category.replaces_label().to_ascii_lowercase();
            let author_lower = app.author.to_ascii_lowercase();
            let stack_lower = app.stack.to_ascii_lowercase();
            let note_lower = app.impact_note.to_ascii_lowercase();
            let desc_lower = app.description.to_ascii_lowercase();

            let score = if query.is_empty() {
                Some(2)
            } else if id_lower == query || name_lower == query {
                Some(0)
            } else if id_lower.starts_with(&query) || name_lower.starts_with(&query) {
                Some(1)
            } else if name_lower.contains(&query) || id_lower.contains(&query) {
                Some(2)
            } else if cat_lower.contains(&query)
                || replaces_lower.contains(&query)
                || replaces_cat_lower.contains(&query)
            {
                Some(3)
            } else if author_lower.contains(&query)
                || stack_lower.contains(&query)
                || note_lower.contains(&query)
                || desc_lower.contains(&query)
            {
                Some(4)
            } else {
                None
            };

            if let Some(rank_score) = score {
                let replaces_text = if replaces_entry.is_empty() {
                    app.category.replaces_label().to_owned()
                } else {
                    format!("Replaces {replaces_entry}")
                };
                ranked.push((
                    rank_score,
                    1,
                    PaletteResult {
                        target: PaletteTarget::App {
                            id: app.id.clone(),
                            category: app.category,
                        },
                        title: app.name.clone(),
                        subtitle: format!("{}  |  {replaces_text}", app.category.title()),
                        badge: "APP".to_owned(),
                        id: app.id.clone(),
                    },
                ));
            }
        }

        for &task in MaintenanceTaskId::ALL {
            let slug_lower = task.as_str().to_ascii_lowercase();
            let title_lower = task.title().to_ascii_lowercase();
            let desc_lower = task.description().to_ascii_lowercase();

            let score = if query.is_empty() {
                Some(2)
            } else if slug_lower == query || title_lower == query {
                Some(0)
            } else if slug_lower.starts_with(&query) || title_lower.starts_with(&query) {
                Some(1)
            } else if title_lower.contains(&query) || slug_lower.contains(&query) {
                Some(2)
            } else if "maintenance".contains(&query) {
                Some(3)
            } else if desc_lower.contains(&query) {
                Some(4)
            } else {
                None
            };

            if let Some(rank_score) = score {
                ranked.push((
                    rank_score,
                    2,
                    PaletteResult {
                        target: PaletteTarget::Maintenance { task },
                        title: task.title().to_owned(),
                        subtitle: format!("Maintenance  |  {}", task.description()),
                        badge: "MAINT".to_owned(),
                        id: task.as_str().to_owned(),
                    },
                ));
            }
        }

        ranked.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.title.cmp(&b.2.title))
                .then_with(|| a.2.id.cmp(&b.2.id))
        });

        ranked.into_iter().map(|(_, _, item)| item).collect()
    }

    /// Jumps directly to a `PaletteTarget`, clearing conflicting filters, expanding its
    /// optimization accordion if needed, and setting highlight/scroll targets.
    pub fn jump_to_palette_target(&mut self, target: &PaletteTarget) {
        match target {
            PaletteTarget::Optimization { id, category } => {
                self.active_tab = NavTab::Optimizations;
                self.opt_sub_mode = OptSubMode::Tweaks;
                self.opt_search_query.clear();
                self.opt_safety_filter = OptSafetyFilter::All;
                self.opt_live_state_filter = OptLiveStateFilter::All;
                self.expanded_opt_categories
                    .insert(category.as_str().to_owned());
                self.focused_opt_id = Some(id.clone());
                self.highlighted_opt_id = Some(id.clone());
                self.scroll_to_opt_id = Some(id.clone());
                self.highlighted_app_id = None;
                self.scroll_to_app_id = None;
                self.highlighted_maintenance_task = None;
                self.scroll_to_maintenance_task = None;
            }
            PaletteTarget::App { id, .. } => {
                self.active_tab = NavTab::AppReplacements;
                self.app_search_query.clear();
                self.app_tier_filter = AppTierFilter::All;
                self.selected_app_category = None;
                self.focused_app_id = Some(id.clone());
                self.highlighted_app_id = Some(id.clone());
                self.scroll_to_app_id = Some(id.clone());
                self.highlighted_opt_id = None;
                self.scroll_to_opt_id = None;
                self.highlighted_maintenance_task = None;
                self.scroll_to_maintenance_task = None;
            }
            PaletteTarget::Maintenance { task } => {
                self.active_tab = NavTab::Maintenance;
                self.focused_maintenance_task = *task;
                self.highlighted_maintenance_task = Some(*task);
                self.scroll_to_maintenance_task = Some(*task);
                self.highlighted_opt_id = None;
                self.scroll_to_opt_id = None;
                self.highlighted_app_id = None;
                self.scroll_to_app_id = None;
            }
        }
        self.close_palette();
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

    /// Returns whether an `OptimizationItem` matches the active safety filter, live-state filter, and search query.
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
        let live_ok = match self.opt_live_state_filter {
            OptLiveStateFilter::All => true,
            OptLiveStateFilter::Drifted => {
                self.live_optimization_state(item.id) == Some(LiveItemState::Drifted)
            }
            OptLiveStateFilter::Custom => {
                self.live_optimization_state(item.id) == Some(LiveItemState::UserCustom)
            }
            OptLiveStateFilter::WinDust => {
                self.live_optimization_state(item.id) == Some(LiveItemState::WinDustApplied)
            }
        };
        if !live_ok {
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
        if let WorkerEvent::MaintenanceLogLine {
            task,
            line,
            is_stderr,
        } = event
        {
            // Streaming log line: preserve busy_label and active cancel token while task runs.
            self.maintenance_logs.push(MaintenanceLogEntry {
                task,
                line,
                is_stderr,
            });
            return None;
        }

        self.busy_label = None;

        let follow_up = match event {
            WorkerEvent::MaintenanceLogLine { .. } => unreachable!(),

            WorkerEvent::AllRefreshed {
                system,
                probes,
                live_state,
                plan,
                preflight,
                doctor,
                drift_guard,
                status,
            } => {
                self.system = system;
                self.store_probes(probes);
                self.store_live_state(live_state);
                self.store_plan(plan, preflight);
                self.store_doctor(doctor);
                self.store_drift_guard(drift_guard);
                self.store_status(status);
                let tier0_count = all_optimizations()
                    .iter()
                    .filter(|o| o.tier() == OptimizationTier::Tier0)
                    .count();
                let app_count = self.catalog.apps.len();
                let steps = self.planned_step_count();
                self.notice = StatusNotice {
                    tone: Tone::Ok,
                    message: format!(
                        "refresh --offline -> ok ({tier0_count} tier0, {app_count} apps, {steps} planned steps)"
                    ),
                };
                None
            }

            WorkerEvent::LiveStateRefreshed { result } => {
                self.store_live_state(result);
                if let Some(err) = &self.live_state_error {
                    self.notice = StatusNotice {
                        tone: Tone::Error,
                        message: format!("Live state inspection failed: {err}"),
                    };
                } else if let Some(snap) = &self.live_state {
                    self.notice = StatusNotice {
                        tone: Tone::Ok,
                        message: format!(
                            "Live state refreshed ({} WinDust, {} custom, {} drifted).",
                            snap.count_by_state(LiveItemState::WinDustApplied),
                            snap.count_by_state(LiveItemState::UserCustom),
                            snap.count_by_state(LiveItemState::Drifted),
                        ),
                    };
                }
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
                live_state,
                doctor,
                status,
            } => {
                self.store_probes(probes);
                self.store_live_state(live_state);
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

            WorkerEvent::DoctorRefreshed { result, live_state } => {
                self.store_live_state(live_state);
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
                live_state,
                doctor,
                status,
            } => {
                self.store_live_state(live_state);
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
                live_state,
                doctor,
                status,
            } => {
                self.store_probes(probes);
                self.store_live_state(live_state);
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

            WorkerEvent::PlanPs1Exported { path, result } => {
                match result {
                    Ok(()) => {
                        self.profile_modal = None;
                        self.notice = StatusNotice {
                            tone: Tone::Ok,
                            message: format!("Exported PowerShell script to '{}'.", path.display()),
                        };
                    }
                    Err(err) => {
                        self.notice = StatusNotice {
                            tone: Tone::Error,
                            message: format!("PowerShell export failed: {err}"),
                        };
                    }
                }
                None
            }

            WorkerEvent::CatalogSynced { result } => match result {
                Ok((new_catalog, new_trust)) => {
                    self.catalog = new_catalog;
                    self.catalog_trust = new_trust.clone();
                    let label = match &new_trust {
                        CatalogTrustState::Embedded => "Embedded".to_owned(),
                        CatalogTrustState::SignedCache { key_id, .. } => {
                            format!("Signed ({key_id})")
                        }
                    };
                    self.notice = StatusNotice {
                        tone: Tone::Ok,
                        message: format!(
                            "Catalog synced and verified ({label}, {} apps).",
                            self.catalog.apps.len()
                        ),
                    };
                    self.set_busy("Refreshing plan...");
                    Some(self.refresh_all_cmd())
                }
                Err(err) => {
                    self.notice = StatusNotice {
                        tone: Tone::Error,
                        message: format!("Catalog sync failed (keeping current catalog): {err}"),
                    };
                    None
                }
            },

            WorkerEvent::UpgradeAppsFinished { result, probes } => {
                self.store_probes(probes);
                match result {
                    Ok(report) => {
                        let failed_count = report
                            .items
                            .iter()
                            .filter(|i| matches!(i.status, UpgradeStatus::Failed(_)))
                            .count();
                        let upgraded_count = report
                            .items
                            .iter()
                            .filter(|i| {
                                matches!(
                                    i.status,
                                    UpgradeStatus::Upgraded | UpgradeStatus::WouldUpgrade
                                )
                            })
                            .count();
                        let tone = if failed_count > 0 {
                            Tone::Warn
                        } else {
                            Tone::Ok
                        };
                        let msg = if report.dry_run {
                            format!(
                                "Upgrade check complete: {} app(s) checked, {} upgrade(s) available.",
                                report.items.len(),
                                upgraded_count
                            )
                        } else {
                            format!(
                                "Managed app upgrade finished: {} upgraded, {} failed ({} checked).",
                                upgraded_count,
                                failed_count,
                                report.items.len()
                            )
                        };
                        self.last_upgrade = Some(report);
                        self.upgrade_error = None;
                        self.notice = StatusNotice { tone, message: msg };
                    }
                    Err(err) => {
                        self.upgrade_error = Some(err.clone());
                        self.notice = StatusNotice {
                            tone: Tone::Error,
                            message: format!("Managed app upgrade failed: {err}"),
                        };
                    }
                }
                None
            }

            WorkerEvent::DriftGuardRefreshed { result } => {
                self.store_drift_guard(result);
                if let Some(err) = &self.drift_guard_error {
                    self.notice = StatusNotice {
                        tone: Tone::Error,
                        message: format!("Drift Guard status check failed: {err}"),
                    };
                } else if let Some(status) = &self.drift_guard_status {
                    self.notice = StatusNotice {
                        tone: Tone::Ok,
                        message: if status.enabled {
                            if status.auto_fix {
                                "Drift Guard is Active (Auto-Fix Opt-In).".to_owned()
                            } else {
                                "Drift Guard is Active (Notify-Only).".to_owned()
                            }
                        } else {
                            "Drift Guard is Inactive.".to_owned()
                        },
                    };
                }
                None
            }

            WorkerEvent::DriftGuardUpdated {
                enabled_action,
                result,
            } => {
                self.store_drift_guard(result);
                if let Some(err) = &self.drift_guard_error {
                    self.notice = StatusNotice {
                        tone: Tone::Error,
                        message: format!("Drift Guard update failed: {err}"),
                    };
                } else if let Some(status) = &self.drift_guard_status {
                    let msg = if enabled_action && status.enabled {
                        if status.auto_fix {
                            "Drift Guard enabled in Auto-Fix (Opt-In) mode.".to_owned()
                        } else {
                            "Drift Guard enabled in Notify-Only mode.".to_owned()
                        }
                    } else {
                        "Drift Guard disabled and \\WinDust\\DriftGuard task removed.".to_owned()
                    };
                    self.notice = StatusNotice {
                        tone: Tone::Ok,
                        message: msg,
                    };
                }
                None
            }

            WorkerEvent::MaintenanceFinished { task, result } => {
                self.maintenance_running = None;
                self.maintenance_cancel = None;
                match result {
                    Ok(res) => {
                        let tone = if !res.succeeded {
                            Tone::Error
                        } else if res.reboot_recommended {
                            Tone::Warn
                        } else {
                            Tone::Ok
                        };
                        let msg = if res.succeeded {
                            format!("{} completed: {}", task.title(), res.summary)
                        } else {
                            format!("{} finished with error: {}", task.title(), res.summary)
                        };
                        self.last_maintenance_result = Some(res);
                        self.maintenance_error = None;
                        self.notice = StatusNotice { tone, message: msg };
                    }
                    Err(err) => {
                        self.maintenance_error = Some(err.clone());
                        self.notice = StatusNotice {
                            tone: Tone::Warn,
                            message: format!("{}: {err}", task.title()),
                        };
                    }
                }
                None
            }

            WorkerEvent::AutounattendXmlSaved { path, result } => {
                let notice = match result {
                    Ok(()) => StatusNotice {
                        tone: Tone::Ok,
                        message: format!("Saved autounattend.xml to '{}'.", path.display()),
                    },
                    Err(err) => StatusNotice {
                        tone: Tone::Error,
                        message: format!("Failed to save autounattend.xml: {err}"),
                    },
                };
                self.unattend.last_save_notice = Some(notice.clone());
                self.notice = notice;
                None
            }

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
        };

        let log_tone = self.notice.tone;
        let log_msg = format!("{} {}", log_tone.prefix(), self.notice.message);
        self.push_console_log(log_tone, log_msg);
        if let Some(cmd) = &follow_up {
            self.log_worker_cmd(cmd);
        }
        follow_up
    }

    fn store_probes(&mut self, probes: Vec<(String, InstallProbe)>) {
        self.app_probes.clear();
        for (id, probe) in probes {
            self.app_probes.insert(id, probe);
        }
    }

    fn store_live_state(&mut self, result: Result<LiveStateSnapshot, String>) {
        match result {
            Ok(snapshot) => {
                if !snapshot.app_probes.is_empty() {
                    self.app_probes = snapshot.app_probes.clone();
                }
                self.catalog_trust = snapshot.catalog_trust.clone();
                self.live_state = Some(snapshot);
                self.live_state_error = None;
            }
            Err(err) => {
                self.live_state_error = Some(err);
            }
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

    fn store_drift_guard(&mut self, result: Result<DriftGuardStatus, String>) {
        match result {
            Ok(status) => {
                if status.enabled {
                    self.drift_guard_auto_fix = status.auto_fix;
                }
                self.drift_guard_status = Some(status);
                self.drift_guard_error = None;
            }
            Err(err) => {
                self.drift_guard_error = Some(err);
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
