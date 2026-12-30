use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windust_catalog::{AppEntry, Catalog, TweakId, UserProfileFile};
use windust_winops::{
    DnsPreset, InstallProbe, OptimizationAction, OptimizationCategory, OptimizationItem,
    OptimizationTier, PowerSchemePreset, RegHive, RegistryPolicyEntry, ServiceStartType,
    SystemBackend, all_optimizations, find_optimization, is_allowed_ifeo_target,
    optimization_ids_for_tweak, wufb_security_only_entries,
};

use crate::error::CoreError;
use crate::paths::WinDustPaths;
use crate::presets::resolve_preset_path;
use crate::v04_contracts::AppPresetId;

/// Input selection used to build a deterministic `ExecutionPlan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum PlanSource {
    BuiltinProfile(String),
    UserProfile(UserProfileFile),
    Custom {
        name: String,
        apps: Vec<String>,
        tweaks: Vec<TweakId>,
        #[serde(default)]
        optimizations: Vec<String>,
        #[serde(default)]
        ifeo_taskmgr_app: Option<String>,
    },
}

/// Optional flags influencing plan generation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlanOptions {
    #[serde(default)]
    pub skip_restore_point: bool,
    /// Explicit opt-in required to include Tier 1 optimizations (Appx removal / Optional Features).
    /// Always `false` by default to keep Tier 0 presets strictly offline-reversible.
    #[serde(default)]
    pub allow_tier1: bool,
    /// Optional Windows power scheme preset to activate reversibly (v0.4).
    #[serde(default)]
    pub power_scheme: Option<PowerSchemePreset>,
    /// Optional DNS preset to apply reversibly on the primary active network interface (v0.4).
    #[serde(default)]
    pub dns_preset: Option<DnsPreset>,
    /// Optional reversible application cohesion presets applied with mandatory backups (v0.4).
    #[serde(default)]
    pub app_presets: Vec<AppPresetId>,
}

/// Concrete package provider chosen by the planner for an `InstallApp` step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolvedProvider {
    WinGet,
    GitHubRelease,
}

impl ResolvedProvider {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WinGet => "winget",
            Self::GitHubRelease => "github_release",
        }
    }
}

/// Ordered transactional step inside an `ExecutionPlan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanStep {
    CreateRestorePoint {
        description: String,
    },
    InstallApp {
        app_id: String,
        app_name: String,
        provider: ResolvedProvider,
        fallback_from_winget: bool,
        winget_only_unavailable: bool,
    },
    ApplyIfeo {
        app_id: String,
        target_exe: String,
        launcher_relative_path: String,
    },
    ConfigureService {
        optimization_id: String,
        title: String,
        service_name: String,
        desired_start_type: ServiceStartType,
        desired_running: bool,
        #[serde(default)]
        requires_app: Option<String>,
    },
    ApplyOptimization {
        optimization_id: String,
        title: String,
        category: OptimizationCategory,
        entries: Vec<RegistryPolicyEntry>,
    },
    ConfigureScheduledTask {
        optimization_id: String,
        title: String,
        task_path: String,
        desired_enabled: bool,
    },
    RemoveAppxPackage {
        optimization_id: String,
        title: String,
        package_name: String,
        package_family_name: String,
        store_id: String,
        remove_provisioned: bool,
    },
    ConfigureOptionalFeature {
        optimization_id: String,
        title: String,
        feature_names: Vec<String>,
        desired_enabled: bool,
    },
    ConfigureAutostart {
        app_id: String,
        run_value_name: String,
        relative_executable: String,
        args: Vec<String>,
    },
    SetPowerScheme {
        preset: PowerSchemePreset,
    },
    SetDns {
        preset: DnsPreset,
    },
    ApplyAppPreset {
        preset: AppPresetId,
        config_path: PathBuf,
    },
}

impl PlanStep {
    /// Human-readable short step label for logs, progress UI, and error messages.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::CreateRestorePoint { .. } => "create_restore_point".to_owned(),
            Self::InstallApp {
                app_id, provider, ..
            } => format!("install_app:{app_id}({})", provider.as_str()),
            Self::ApplyIfeo {
                app_id, target_exe, ..
            } => format!("apply_ifeo:{target_exe}->{app_id}"),
            Self::ConfigureService {
                service_name,
                optimization_id,
                ..
            } => format!("configure_service:{service_name}({optimization_id})"),
            Self::ApplyOptimization {
                optimization_id, ..
            } => format!("apply_optimization:{optimization_id}"),
            Self::ConfigureScheduledTask {
                optimization_id,
                task_path,
                ..
            } => format!("configure_scheduled_task:{optimization_id}({task_path})"),
            Self::RemoveAppxPackage {
                optimization_id,
                package_name,
                ..
            } => format!("remove_appx:{optimization_id}({package_name})"),
            Self::ConfigureOptionalFeature {
                optimization_id,
                feature_names,
                ..
            } => format!(
                "configure_optional_feature:{optimization_id}({})",
                feature_names.join(",")
            ),
            Self::ConfigureAutostart {
                app_id,
                run_value_name,
                ..
            } => format!("configure_autostart:{app_id}({run_value_name})"),
            Self::SetPowerScheme { preset } => format!("set_power_scheme:{}", preset.as_str()),
            Self::SetDns { preset } => format!("set_dns:{}", preset.as_str()),
            Self::ApplyAppPreset { preset, .. } => format!("apply_app_preset:{}", preset.as_str()),
        }
    }

    /// Returns true if executing this step requires Administrator (UAC) privileges.
    #[must_use]
    pub fn requires_admin(&self) -> bool {
        match self {
            Self::CreateRestorePoint { .. }
            | Self::ApplyIfeo { .. }
            | Self::ConfigureService { .. }
            | Self::ConfigureScheduledTask { .. }
            | Self::ConfigureOptionalFeature { .. }
            | Self::SetDns { .. } => true,
            Self::ApplyOptimization { entries, .. } => {
                entries.iter().any(|entry| entry.key.hive == RegHive::Hklm)
            }
            Self::RemoveAppxPackage {
                remove_provisioned, ..
            } => *remove_provisioned,
            Self::InstallApp { .. }
            | Self::ConfigureAutostart { .. }
            | Self::SetPowerScheme { .. }
            | Self::ApplyAppPreset { .. } => false,
        }
    }

    /// Returns true if this step belongs to explicit opt-in Tier 1 operations.
    #[must_use]
    pub const fn is_tier1(&self) -> bool {
        matches!(
            self,
            Self::RemoveAppxPackage { .. } | Self::ConfigureOptionalFeature { .. }
        )
    }
}

/// Deterministic, fully resolved execution plan ready for inspection, pre-flight, and `apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionPlan {
    pub profile_name: String,
    pub apps: Vec<String>,
    pub tweaks: Vec<TweakId>,
    #[serde(default)]
    pub optimizations: Vec<String>,
    pub steps: Vec<PlanStep>,
    pub requires_admin: bool,
    #[serde(default)]
    pub has_tier1_steps: bool,
    pub suggests_default_apps: bool,
    pub warnings: Vec<String>,
}

/// Builds a deterministic `ExecutionPlan` enforcing strict step order and safety guards:
/// 1. `CreateRestorePoint` (unless `options.skip_restore_point`)
/// 2. `InstallApp` (WinGet preferred when available; automatic fallback to `github_release`)
/// 3. `ApplyIfeo` (opt-in only when app declares valid `IfeoCapability` with `supports_argv1_passthrough == true`)
/// 4. `ConfigureService` (enforcing `requires_app` guard — e.g. `WSearch` blocked unless `everything` is present or planned)
/// 5. `ApplyOptimization` (granular registry policies in deterministic canonical order)
/// 6. `ConfigureAutostart`
pub fn build_plan(
    source: &PlanSource,
    options: &PlanOptions,
    catalog: &Catalog,
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
) -> Result<ExecutionPlan, CoreError> {
    let ResolvedPlanInput {
        profile_name,
        apps: raw_apps,
        tweaks: raw_tweaks,
        optimizations: raw_optimizations,
        ifeo_taskmgr_app,
    } = resolve_source(source, catalog)?;

    // Deduplicate while preserving deterministic selection order.
    let apps = dedup_strings(raw_apps);
    let tweaks = dedup_tweaks(raw_tweaks);

    // Combine explicit granular optimization IDs with expanded legacy tweaks, deduplicated.
    let mut combined_opt_ids = raw_optimizations;
    for &tweak in &tweaks {
        for opt_id in optimization_ids_for_tweak(tweak) {
            combined_opt_ids.push(opt_id.to_owned());
        }
    }
    let unique_opt_ids = dedup_strings(combined_opt_ids);

    // Validate every optimization ID exists and order canonically according to `all_optimizations()`.
    let mut selected_opt_set: HashSet<String> = HashSet::with_capacity(unique_opt_ids.len());
    for opt_id in &unique_opt_ids {
        if find_optimization(opt_id).is_none() {
            return Err(CoreError::InvalidPlan(format!(
                "optimization '{opt_id}' does not exist in policy catalog"
            )));
        }
        selected_opt_set.insert(opt_id.clone());
    }

    let resolved_optimizations: Vec<&OptimizationItem> = all_optimizations()
        .iter()
        .filter(|item| selected_opt_set.contains(item.id))
        .collect();

    // Strict Tier 1 Gate: NEVER allow Tier 1 optimizations unless explicitly opted in.
    let tier1_ids: Vec<&str> = resolved_optimizations
        .iter()
        .filter(|item| item.tier() == OptimizationTier::Tier1)
        .map(|item| item.id)
        .collect();
    if !tier1_ids.is_empty() && !options.allow_tier1 {
        return Err(CoreError::Tier1NotAllowed(tier1_ids.join(", ")));
    }

    let optimizations: Vec<String> = resolved_optimizations
        .iter()
        .map(|item| item.id.to_owned())
        .collect();

    // Validate all requested apps exist in the catalog.
    let mut resolved_apps: Vec<&AppEntry> = Vec::with_capacity(apps.len());
    for app_id in &apps {
        let entry = catalog.find_app(app_id).ok_or_else(|| {
            CoreError::InvalidPlan(format!("application '{app_id}' does not exist in catalog"))
        })?;
        resolved_apps.push(entry);
    }

    let winget_available = backend.inspector().winget_available();
    let mut steps = Vec::new();
    let mut warnings = Vec::new();

    // Build body steps first so we know whether any mutating steps exist before adding RestorePoint.
    let mut body_steps = Vec::new();

    // Step 2: InstallApp
    for app in &resolved_apps {
        let (provider, fallback_from_winget, winget_only_unavailable) =
            resolve_app_provider(app, winget_available)?;
        if fallback_from_winget {
            warnings.push(format!(
                "WinGet unavailable: '{}' will fall back to verified github_release",
                app.id
            ));
        }
        body_steps.push(PlanStep::InstallApp {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider,
            fallback_from_winget,
            winget_only_unavailable,
        });
    }

    // Step 3: ApplyIfeo (opt-in only if app declares compatible IfeoCapability)
    if tweaks.contains(&TweakId::IfeoTaskmgr) {
        let ifeo_app_id = ifeo_taskmgr_app.as_deref().ok_or_else(|| {
            CoreError::InvalidPlan(
                "tweak 'ifeo_taskmgr' requires 'ifeo_taskmgr_app' to specify an IFEO-capable app"
                    .to_owned(),
            )
        })?;
        let app = catalog.find_app(ifeo_app_id).ok_or_else(|| {
            CoreError::InvalidPlan(format!(
                "ifeo_taskmgr_app '{ifeo_app_id}' does not exist in catalog"
            ))
        })?;
        let cap = app.ifeo.as_ref().ok_or_else(|| {
            CoreError::InvalidPlan(format!(
                "app '{}' does not declare an IFEO launcher capability",
                app.id
            ))
        })?;
        if !cap.supports_argv1_passthrough {
            return Err(CoreError::InvalidPlan(format!(
                "app '{}' IFEO capability does not declare supports_argv1_passthrough = true",
                app.id
            )));
        }
        if !is_allowed_ifeo_target(&cap.target_exe) {
            return Err(CoreError::InvalidPlan(format!(
                "IFEO target '{}' is not permitted (only taskmgr.exe is allowed)",
                cap.target_exe
            )));
        }
        let planned_or_present =
            apps.iter().any(|id| id == &app.id) || is_app_already_present(app, backend, paths);
        if !planned_or_present {
            return Err(CoreError::InvalidPlan(format!(
                "ifeo_taskmgr requires app '{}' to be installed or included in the plan",
                app.id
            )));
        }
        body_steps.push(PlanStep::ApplyIfeo {
            app_id: app.id.clone(),
            target_exe: cap.target_exe.clone(),
            launcher_relative_path: cap.launcher_executable.clone(),
        });
    }

    // Step 4: ConfigureService (enforcing `requires_app` guard — e.g. WSearch requires `everything`)
    for opt in &resolved_optimizations {
        if let OptimizationAction::Service {
            service_name,
            desired_start_type,
            desired_running,
            requires_app,
        } = &opt.action
        {
            if let Some(req_app_id) = requires_app {
                let in_plan = apps.iter().any(|id| id == req_app_id);
                let already_present = catalog
                    .find_app(req_app_id)
                    .is_some_and(|app| is_app_already_present(app, backend, paths));
                if !in_plan && !already_present {
                    return Err(CoreError::InvalidPlan(format!(
                        "optimization '{}' ({service_name}) is blocked unless '{req_app_id}' is already installed/preexisting or included in the plan",
                        opt.id
                    )));
                }
            }

            body_steps.push(PlanStep::ConfigureService {
                optimization_id: opt.id.to_owned(),
                title: opt.title.to_owned(),
                service_name: (*service_name).to_owned(),
                desired_start_type: *desired_start_type,
                desired_running: *desired_running,
                requires_app: requires_app.map(str::to_owned),
            });
        }
    }

    // Step 5: ApplyOptimization (registry-based & dynamic WUfB optimizations in canonical order)
    for opt in &resolved_optimizations {
        match &opt.action {
            OptimizationAction::Registry(entries) => {
                if !entries.is_empty() {
                    body_steps.push(PlanStep::ApplyOptimization {
                        optimization_id: opt.id.to_owned(),
                        title: opt.title.to_owned(),
                        category: opt.category,
                        entries: entries.clone(),
                    });
                }
            }
            OptimizationAction::WufbSecurityOnly {
                defer_feature_days,
                defer_quality_days,
            } => {
                let display_version = backend.inspector().windows_display_version()?;
                let trimmed = display_version.trim();
                if trimmed.is_empty() {
                    return Err(CoreError::InvalidPlan(format!(
                        "cannot resolve WUfB policy '{}': detected empty Windows DisplayVersion",
                        opt.id
                    )));
                }
                let entries =
                    wufb_security_only_entries(trimmed, *defer_feature_days, *defer_quality_days);
                body_steps.push(PlanStep::ApplyOptimization {
                    optimization_id: opt.id.to_owned(),
                    title: opt.title.to_owned(),
                    category: opt.category,
                    entries,
                });
            }
            _ => {}
        }
    }

    // Step 5B: ConfigureScheduledTask (Tier 0 reversible telemetry tasks, never deleted)
    for opt in &resolved_optimizations {
        if let OptimizationAction::ScheduledTask {
            task_path,
            desired_enabled,
        } = &opt.action
        {
            body_steps.push(PlanStep::ConfigureScheduledTask {
                optimization_id: opt.id.to_owned(),
                title: opt.title.to_owned(),
                task_path: (*task_path).to_owned(),
                desired_enabled: *desired_enabled,
            });
        }
    }

    // Step 5C: Tier 1 Appx Debloat (explicit opt-in; rollback requires online Store/WinGet)
    let mut has_appx_steps = false;
    for opt in &resolved_optimizations {
        if let OptimizationAction::AppxDebloat {
            package_name,
            package_family_name,
            store_id,
            remove_provisioned,
        } = &opt.action
        {
            has_appx_steps = true;
            body_steps.push(PlanStep::RemoveAppxPackage {
                optimization_id: opt.id.to_owned(),
                title: opt.title.to_owned(),
                package_name: (*package_name).to_owned(),
                package_family_name: (*package_family_name).to_owned(),
                store_id: (*store_id).to_owned(),
                remove_provisioned: *remove_provisioned,
            });
        }
    }
    if has_appx_steps {
        warnings.push(
            "Tier 1 Appx removal selected: rolling back removed Appx packages requires an online connection to Microsoft Store / WinGet."
                .to_owned(),
        );
    }

    // Step 5D: Tier 1 Windows Optional Features (explicit opt-in; may require reboot)
    let mut has_optional_feature_steps = false;
    for opt in &resolved_optimizations {
        if let OptimizationAction::OptionalFeature {
            feature_names,
            desired_enabled,
        } = &opt.action
        {
            has_optional_feature_steps = true;
            body_steps.push(PlanStep::ConfigureOptionalFeature {
                optimization_id: opt.id.to_owned(),
                title: opt.title.to_owned(),
                feature_names: feature_names.iter().map(|s| (*s).to_owned()).collect(),
                desired_enabled: *desired_enabled,
            });
        }
    }
    if has_optional_feature_steps {
        warnings.push(
            "Tier 1 Windows Optional Features selected: enabling or disabling WSL2, Windows Sandbox, or Hyper-V may require a system reboot."
                .to_owned(),
        );
    }

    // Step 6: ConfigureAutostart
    for app in &resolved_apps {
        if let Some(autostart) = &app.autostart {
            body_steps.push(PlanStep::ConfigureAutostart {
                app_id: app.id.clone(),
                run_value_name: autostart.run_value_name.clone(),
                relative_executable: autostart.relative_executable.clone(),
                args: autostart.args.clone(),
            });
        }
    }

    // Step 7: SetPowerScheme (v0.4 reversible power plan)
    if let Some(preset) = options.power_scheme {
        body_steps.push(PlanStep::SetPowerScheme { preset });
    }

    // Step 8: SetDns (v0.4 reversible DNS preset; requires Admin)
    if let Some(preset) = options.dns_preset {
        body_steps.push(PlanStep::SetDns { preset });
    }

    // Step 9: ApplyAppPreset (v0.4 reversible cohesion presets with mandatory backups)
    let unique_presets = dedup_presets(&options.app_presets);
    for preset in unique_presets {
        let config_path = resolve_preset_path(preset, None)
            .or_else(|_| resolve_preset_path(preset, Some(&paths.home.join("appdata"))))?;
        body_steps.push(PlanStep::ApplyAppPreset {
            preset,
            config_path,
        });
    }

    // Step 1: CreateRestorePoint (unless skip_restore_point or plan is completely empty)
    if !options.skip_restore_point && !body_steps.is_empty() {
        steps.push(PlanStep::CreateRestorePoint {
            description: format!("WinDust before applying '{profile_name}'"),
        });
    }
    steps.extend(body_steps);

    let requires_admin = steps.iter().any(PlanStep::requires_admin);
    let has_tier1_steps = steps.iter().any(PlanStep::is_tier1);
    let suggests_default_apps = resolved_apps.iter().any(|app| app.suggests_default_apps);

    Ok(ExecutionPlan {
        profile_name,
        apps,
        tweaks,
        optimizations,
        steps,
        requires_admin,
        has_tier1_steps,
        suggests_default_apps,
        warnings,
    })
}

/// Probes all supporting providers on `backend` to determine whether an app is already present.
pub(crate) fn probe_app_across_providers(
    app: &AppEntry,
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
) -> InstallProbe {
    for provider in backend.providers() {
        if !provider.supports_app(app) {
            continue;
        }
        if let Ok(probe) = provider.probe(app, &paths.apps) {
            if !matches!(probe, InstallProbe::NotInstalled) {
                return probe;
            }
        }
    }
    InstallProbe::NotInstalled
}

fn is_app_already_present(
    app: &AppEntry,
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
) -> bool {
    !matches!(
        probe_app_across_providers(app, backend, paths),
        InstallProbe::NotInstalled
    )
}

struct ResolvedPlanInput {
    profile_name: String,
    apps: Vec<String>,
    tweaks: Vec<TweakId>,
    optimizations: Vec<String>,
    ifeo_taskmgr_app: Option<String>,
}

fn resolve_source(source: &PlanSource, catalog: &Catalog) -> Result<ResolvedPlanInput, CoreError> {
    match source {
        PlanSource::BuiltinProfile(profile_id) => {
            let profile = catalog.find_profile(profile_id).ok_or_else(|| {
                CoreError::InvalidPlan(format!("profile '{profile_id}' does not exist in catalog"))
            })?;
            Ok(ResolvedPlanInput {
                profile_name: profile.id.clone(),
                apps: profile.apps.clone(),
                tweaks: profile.tweaks.clone(),
                optimizations: profile.optimizations.clone(),
                ifeo_taskmgr_app: profile.ifeo_taskmgr_app.clone(),
            })
        }
        PlanSource::UserProfile(user_profile) => Ok(ResolvedPlanInput {
            profile_name: user_profile.name.clone(),
            apps: user_profile.apps.clone(),
            tweaks: user_profile.tweaks.clone(),
            optimizations: user_profile.optimizations.clone(),
            ifeo_taskmgr_app: user_profile.ifeo_taskmgr_app.clone(),
        }),
        PlanSource::Custom {
            name,
            apps,
            tweaks,
            optimizations,
            ifeo_taskmgr_app,
        } => Ok(ResolvedPlanInput {
            profile_name: name.clone(),
            apps: apps.clone(),
            tweaks: tweaks.clone(),
            optimizations: optimizations.clone(),
            ifeo_taskmgr_app: ifeo_taskmgr_app.clone(),
        }),
    }
}

fn resolve_app_provider(
    app: &AppEntry,
    winget_available: bool,
) -> Result<(ResolvedProvider, bool, bool), CoreError> {
    match (&app.winget, &app.github_release) {
        (Some(_), Some(_)) => {
            if winget_available {
                Ok((ResolvedProvider::WinGet, false, false))
            } else {
                Ok((ResolvedProvider::GitHubRelease, true, false))
            }
        }
        (Some(_), None) => Ok((ResolvedProvider::WinGet, false, !winget_available)),
        (None, Some(_)) => Ok((ResolvedProvider::GitHubRelease, false, false)),
        (None, None) => Err(CoreError::InvalidPlan(format!(
            "application '{}' has neither a winget nor a github_release package source",
            app.id
        ))),
    }
}

fn dedup_strings(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

fn dedup_tweaks(items: Vec<TweakId>) -> Vec<TweakId> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item) {
            out.push(item);
        }
    }
    out
}

fn dedup_presets(items: &[AppPresetId]) -> Vec<AppPresetId> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for &item in items {
        if seen.insert(item) {
            out.push(item);
        }
    }
    out
}
