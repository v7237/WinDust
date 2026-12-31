use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use windust_catalog::{Catalog, CatalogTrustState};
use windust_winops::{
    InstallProbe, OptimizationAction, OptionalFeatureState, RegHive, RegValue, RegistryPolicyEntry,
    ServiceStartType, SystemBackend, WinOpsError, all_optimizations, wufb_security_only_entries,
};

use crate::doctor::{DesiredState, policy_map_key, reconstruct_desired_state};
use crate::error::CoreError;
use crate::journal::{JournalSession, JournalStore};
use crate::paths::WinDustPaths;
use crate::planner::probe_app_across_providers;
use crate::{SessionKind, SessionStatus};

/// Read-only live classification of an individual optimization on the current Windows host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveItemState {
    /// Matches stock Windows default (unmodified and not applied by WinDust).
    WindowsDefault,
    /// Matches the desired state applied by an active WinDust journal session.
    WinDustApplied,
    /// Matches desired or custom non-default state configured outside WinDust's journal.
    UserCustom,
    /// Applied by an active WinDust journal session, but live OS state has diverged.
    Drifted,
}

impl LiveItemState {
    /// Canonical lowercase label for CLI/JSON/GUI presentation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WindowsDefault => "windows_default",
            Self::WinDustApplied => "windust_applied",
            Self::UserCustom => "user_custom",
            Self::Drifted => "drifted",
        }
    }
}

/// Read-only live status record for a single granular optimization item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveOptimizationStatus {
    pub optimization_id: String,
    pub state: LiveItemState,
    pub detail: String,
}

/// 100% read-only snapshot of live Windows optimization states, application probes,
/// and active catalog trust provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveStateSnapshot {
    pub captured_at: DateTime<Utc>,
    pub catalog_trust: CatalogTrustState,
    pub active_apply_session_id: Option<String>,
    pub optimizations: BTreeMap<String, LiveOptimizationStatus>,
    pub app_probes: BTreeMap<String, InstallProbe>,
}

impl LiveStateSnapshot {
    /// Looks up the live classification for a given optimization ID.
    #[must_use]
    pub fn optimization_state(&self, optimization_id: &str) -> Option<LiveItemState> {
        self.optimizations
            .get(optimization_id)
            .map(|entry| entry.state)
    }

    /// Counts how many optimizations currently have the given [`LiveItemState`].
    #[must_use]
    pub fn count_by_state(&self, state: LiveItemState) -> usize {
        self.optimizations
            .values()
            .filter(|entry| entry.state == state)
            .count()
    }

    /// Looks up the latest read-only [`InstallProbe`] for an application ID.
    #[must_use]
    pub fn app_probe(&self, app_id: &str) -> Option<&InstallProbe> {
        self.app_probes.get(app_id)
    }
}

/// Inspects live OS state for all granular optimizations and catalog applications
/// against active WinDust journal sessions (100% read-only: zero OS or journal mutations).
pub fn inspect_live_state(
    backend: &dyn SystemBackend,
    catalog: &Catalog,
    paths: &WinDustPaths,
    journal: &JournalStore,
    catalog_trust: CatalogTrustState,
) -> Result<LiveStateSnapshot, CoreError> {
    inspect_live_state_with_probes(backend, catalog, paths, journal, catalog_trust, true)
}

/// Inspects live OS state for all granular optimizations, optionally populating
/// `app_probes` across providers (`include_app_probes = false` enables fast optimization-only scans).
///
/// Strictly read-only: performs zero registry, service, filesystem, or journal mutations.
pub fn inspect_live_state_with_probes(
    backend: &dyn SystemBackend,
    catalog: &Catalog,
    paths: &WinDustPaths,
    journal: &JournalStore,
    catalog_trust: CatalogTrustState,
    include_app_probes: bool,
) -> Result<LiveStateSnapshot, CoreError> {
    let active_sessions: Vec<JournalSession> = journal
        .active_sessions()?
        .into_iter()
        .filter(|s| s.status == SessionStatus::Applied)
        .collect();

    let active_apply_session_id = active_sessions
        .iter()
        .rev()
        .find(|s| s.session_kind == SessionKind::Apply)
        .map(|s| s.id.clone());

    let desired = reconstruct_desired_state(&active_sessions);

    let mut optimizations = BTreeMap::new();
    for item in all_optimizations() {
        let (state, detail) = match &item.action {
            OptimizationAction::Registry(entries) => {
                inspect_registry_optimization(backend, entries, &desired)
            }
            OptimizationAction::Service {
                service_name,
                desired_start_type,
                desired_running,
                ..
            } => inspect_service_optimization(
                backend,
                service_name,
                *desired_start_type,
                *desired_running,
                &desired,
            ),
            OptimizationAction::ScheduledTask {
                task_path,
                desired_enabled,
            } => {
                inspect_scheduled_task_optimization(backend, task_path, *desired_enabled, &desired)
            }
            OptimizationAction::WufbSecurityOnly {
                defer_feature_days,
                defer_quality_days,
            } => inspect_wufb_optimization(
                backend,
                *defer_feature_days,
                *defer_quality_days,
                &desired,
            ),
            OptimizationAction::AppxDebloat { package_name, .. } => {
                inspect_appx_optimization(backend, package_name, &desired)
            }
            OptimizationAction::OptionalFeature {
                feature_names,
                desired_enabled,
            } => inspect_optional_feature_optimization(
                backend,
                feature_names,
                *desired_enabled,
                &desired,
            ),
        };

        optimizations.insert(
            item.id.to_owned(),
            LiveOptimizationStatus {
                optimization_id: item.id.to_owned(),
                state,
                detail,
            },
        );
    }

    let mut app_probes = BTreeMap::new();
    if include_app_probes {
        for app in &catalog.apps {
            let probe = probe_app_across_providers(app, backend, paths);
            app_probes.insert(app.id.clone(), probe);
        }
    }

    Ok(LiveStateSnapshot {
        captured_at: Utc::now(),
        catalog_trust,
        active_apply_session_id,
        optimizations,
        app_probes,
    })
}

fn inspect_registry_optimization(
    backend: &dyn SystemBackend,
    entries: &[RegistryPolicyEntry],
    desired: &DesiredState,
) -> (LiveItemState, String) {
    if entries.is_empty() {
        return (
            LiveItemState::WindowsDefault,
            "No registry entries defined".to_owned(),
        );
    }

    let managed_by_windust = entries
        .iter()
        .any(|entry| desired.policies.contains_key(&policy_map_key(&entry.key)));

    if managed_by_windust {
        let mut mismatches = Vec::new();
        let mut matched_summary: Option<String> = None;

        for entry in entries {
            let map_key = policy_map_key(&entry.key);
            let expected = desired
                .policies
                .get(&map_key)
                .map_or_else(|| Some(entry.desired.clone()), |p| p.expected.clone());
            let name = display_value_name(&entry.key.name);

            match backend.registry().read_value(&entry.key) {
                Ok(actual) => {
                    if actual != expected {
                        mismatches.push(format!(
                            "{name} expected {}, live {}",
                            format_opt_reg_value(expected.as_ref()),
                            format_opt_reg_value(actual.as_ref())
                        ));
                    } else if matched_summary.is_none() {
                        matched_summary = Some(format!(
                            "{name} = {}",
                            format_opt_reg_value(actual.as_ref())
                        ));
                    }
                }
                Err(err) => {
                    mismatches.push(format!("{name} unreadable: {err}"));
                }
            }
        }

        if mismatches.is_empty() {
            let detail = if entries.len() == 1 {
                matched_summary.unwrap_or_else(|| "Matches active WinDust session".to_owned())
            } else {
                format!(
                    "{}/{} registry values match active WinDust session",
                    entries.len(),
                    entries.len()
                )
            };
            return (LiveItemState::WinDustApplied, detail);
        }

        let detail = if entries.len() == 1 {
            format!("Drifted: {}", mismatches[0])
        } else {
            format!(
                "Drifted ({}/{}): {}",
                mismatches.len(),
                entries.len(),
                mismatches.join("; ")
            )
        };
        return (LiveItemState::Drifted, detail);
    }

    // Not managed by an active WinDust journal session: compare live registry against desired values.
    // Separate entries whose desired value already matches Windows 11's out-of-the-box stock default
    // (such as ClearType preservation keys or Win11 default Game Mode / HAGS / Taskbar Chat off)
    // so untouched Windows 11 hosts never get falsely flagged as `UserCustom`.
    let significant_total = entries
        .iter()
        .filter(|entry| !is_stock_win11_default_entry(entry))
        .count();

    if significant_total == 0 {
        // Every entry in this optimization already matches stock Windows 11's default when set
        // (e.g. AutoGameModeEnabled=1, HwSchMode=2, TaskbarMn=0, DisallowShaking=1).
        // Only a present value that DIFFERS from the stock Windows 11 default is `UserCustom`.
        let mut first_divergent: Option<String> = None;
        let mut first_default_present: Option<String> = None;
        for entry in entries {
            let name = display_value_name(&entry.key.name);
            if let Ok(Some(actual)) = backend.registry().read_value(&entry.key) {
                if actual == entry.desired {
                    if first_default_present.is_none() {
                        first_default_present =
                            Some(format!("{name} = {}", format_reg_value(&actual)));
                    }
                } else if first_divergent.is_none() {
                    first_divergent = Some(format!("{name} = {}", format_reg_value(&actual)));
                }
            }
        }
        return if let Some(divergent) = first_divergent {
            (
                LiveItemState::UserCustom,
                format!("Configured outside Windows 11 default: {divergent}"),
            )
        } else if let Some(present) = first_default_present {
            (
                LiveItemState::WindowsDefault,
                format!("Windows 11 default ({present})"),
            )
        } else {
            (
                LiveItemState::WindowsDefault,
                "Windows default (value absent)".to_owned(),
            )
        };
    }

    let mut matched_count = 0usize;
    let mut first_matched: Option<String> = None;
    let mut first_custom_policy: Option<String> = None;
    let mut first_default_present: Option<String> = None;

    for entry in entries {
        let name = display_value_name(&entry.key.name);
        let is_stock_default = is_stock_win11_default_entry(entry);
        if let Ok(Some(actual)) = backend.registry().read_value(&entry.key) {
            if is_stock_default {
                if actual == entry.desired && first_default_present.is_none() {
                    first_default_present = Some(format!("{name} = {}", format_reg_value(&actual)));
                }
            } else if actual == entry.desired {
                matched_count += 1;
                if first_matched.is_none() {
                    first_matched = Some(format!("{name} = {}", format_reg_value(&actual)));
                }
            } else if is_policy_registry_path(&entry.key.path) {
                if first_custom_policy.is_none() {
                    first_custom_policy = Some(format!("{name} = {}", format_reg_value(&actual)));
                }
            } else if first_default_present.is_none() {
                first_default_present = Some(format!("{name} = {}", format_reg_value(&actual)));
            }
        }
    }

    if matched_count == significant_total {
        let detail = if significant_total == 1 {
            format!(
                "Already configured outside WinDust: {}",
                first_matched.unwrap_or_default()
            )
        } else {
            format!(
                "Already configured outside WinDust ({matched_count}/{significant_total} values match, e.g. {})",
                first_matched.unwrap_or_default()
            )
        };
        (LiveItemState::UserCustom, detail)
    } else if matched_count > 0 {
        (
            LiveItemState::UserCustom,
            format!(
                "Partially configured outside WinDust ({matched_count}/{significant_total} values match, e.g. {})",
                first_matched.unwrap_or_default()
            ),
        )
    } else if let Some(custom_policy) = first_custom_policy {
        (
            LiveItemState::UserCustom,
            format!("Policy key already set outside WinDust: {custom_policy}"),
        )
    } else if let Some(present) = first_default_present {
        (
            LiveItemState::WindowsDefault,
            format!("Windows default ({present})"),
        )
    } else {
        (
            LiveItemState::WindowsDefault,
            "Windows default (value absent)".to_owned(),
        )
    }
}

fn inspect_service_optimization(
    backend: &dyn SystemBackend,
    service_name: &str,
    desired_start_type: ServiceStartType,
    desired_running: bool,
    desired: &DesiredState,
) -> (LiveItemState, String) {
    let managed = desired.services.get(&service_name.to_ascii_lowercase());

    match backend.services().query_service(service_name) {
        Ok(actual) => {
            if let Some((_, expected_start_type, expected_running)) = managed {
                if actual.start_type == *expected_start_type && actual.running == *expected_running
                {
                    (
                        LiveItemState::WinDustApplied,
                        format!(
                            "Service {service_name}: {:?} ({})",
                            actual.start_type,
                            running_label(actual.running)
                        ),
                    )
                } else {
                    (
                        LiveItemState::Drifted,
                        format!(
                            "Service {service_name} drifted: expected {:?} ({}), live {:?} ({})",
                            expected_start_type,
                            running_label(*expected_running),
                            actual.start_type,
                            running_label(actual.running)
                        ),
                    )
                }
            } else if is_stock_win11_disabled_service(service_name)
                && actual.start_type == ServiceStartType::Disabled
                && !actual.running
            {
                (
                    LiveItemState::WindowsDefault,
                    format!("Service {service_name}: Disabled (stopped, Windows 11 default)"),
                )
            } else if (actual.start_type == desired_start_type && actual.running == desired_running)
                || actual.start_type == ServiceStartType::Disabled
            {
                (
                    LiveItemState::UserCustom,
                    format!(
                        "Service {service_name} already {:?} ({}) outside WinDust",
                        actual.start_type,
                        running_label(actual.running)
                    ),
                )
            } else {
                (
                    LiveItemState::WindowsDefault,
                    format!(
                        "Service {service_name}: {:?} ({})",
                        actual.start_type,
                        running_label(actual.running)
                    ),
                )
            }
        }
        Err(WinOpsError::ServiceNotFound(_)) => {
            if managed.is_some() {
                (
                    LiveItemState::Drifted,
                    format!("Service {service_name} no longer present on this Windows build"),
                )
            } else {
                (
                    LiveItemState::WindowsDefault,
                    format!("Service {service_name} not present on this Windows build"),
                )
            }
        }
        Err(err) => {
            if managed.is_some() {
                (
                    LiveItemState::Drifted,
                    format!("Service {service_name} query failed: {err}"),
                )
            } else {
                (
                    LiveItemState::WindowsDefault,
                    format!("Service {service_name} unavailable: {err}"),
                )
            }
        }
    }
}

fn inspect_scheduled_task_optimization(
    backend: &dyn SystemBackend,
    task_path: &str,
    desired_enabled: bool,
    desired: &DesiredState,
) -> (LiveItemState, String) {
    let managed = desired.tasks.get(&task_path.to_ascii_lowercase());

    match backend.tasks().query_task(task_path) {
        Ok(state) if !state.exists => (
            LiveItemState::WindowsDefault,
            format!("Task '{task_path}' not present on this Windows build"),
        ),
        Ok(state) => {
            if let Some((_, expected_enabled, _)) = managed {
                if state.enabled == *expected_enabled {
                    (
                        LiveItemState::WinDustApplied,
                        format!("Task '{task_path}': {}", enabled_label(state.enabled)),
                    )
                } else {
                    (
                        LiveItemState::Drifted,
                        format!(
                            "Task '{task_path}' drifted: expected {}, live {}",
                            enabled_label(*expected_enabled),
                            enabled_label(state.enabled)
                        ),
                    )
                }
            } else if !state.enabled && is_stock_win11_disabled_task(task_path) {
                (
                    LiveItemState::WindowsDefault,
                    format!("Task '{task_path}': disabled (Windows 11 default)"),
                )
            } else if state.enabled == desired_enabled {
                (
                    LiveItemState::UserCustom,
                    format!(
                        "Task '{task_path}' already {} outside WinDust",
                        enabled_label(state.enabled)
                    ),
                )
            } else {
                (
                    LiveItemState::WindowsDefault,
                    format!(
                        "Task '{task_path}': {} (Windows default)",
                        enabled_label(state.enabled)
                    ),
                )
            }
        }
        Err(err) => {
            if managed.is_some() {
                (
                    LiveItemState::Drifted,
                    format!("Task '{task_path}' query failed: {err}"),
                )
            } else {
                (
                    LiveItemState::WindowsDefault,
                    format!("Task '{task_path}' unavailable: {err}"),
                )
            }
        }
    }
}

fn inspect_wufb_optimization(
    backend: &dyn SystemBackend,
    defer_feature_days: u32,
    defer_quality_days: u32,
    desired: &DesiredState,
) -> (LiveItemState, String) {
    let display_version = backend
        .inspector()
        .windows_display_version()
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "25H2".to_owned());
    let entries =
        wufb_security_only_entries(&display_version, defer_feature_days, defer_quality_days);
    inspect_registry_optimization(backend, &entries, desired)
}

fn inspect_appx_optimization(
    backend: &dyn SystemBackend,
    package_name: &str,
    desired: &DesiredState,
) -> (LiveItemState, String) {
    let managed = desired
        .appx_removals
        .contains_key(&package_name.to_ascii_lowercase());

    match backend.appx().query_appx(package_name) {
        Ok(state) => {
            if managed {
                if !state.is_present() {
                    (
                        LiveItemState::WinDustApplied,
                        format!("Appx '{package_name}' removed by WinDust"),
                    )
                } else {
                    (
                        LiveItemState::Drifted,
                        format!(
                            "Appx '{package_name}' drifted: package is present again (installed={}, provisioned={})",
                            state.installed_for_user, state.provisioned
                        ),
                    )
                }
            } else if !state.is_present() {
                // On Windows 11 24H2/25H2 (especially Pro/Enterprise/clean images), many consumer
                // Appx packages (e.g. legacy MicrosoftTeams, Clipchamp, BingNews) are not preinstalled,
                // and non-elevated scans cannot query provisioned packages. Treat absent unmanaged
                // Appx packages consistently with NotPresent tasks / NotAvailable optional features.
                (
                    LiveItemState::WindowsDefault,
                    format!("Appx '{package_name}' not present on this Windows build/profile"),
                )
            } else {
                (
                    LiveItemState::WindowsDefault,
                    format!(
                        "Appx '{package_name}' installed (user={}, provisioned={})",
                        state.installed_for_user, state.provisioned
                    ),
                )
            }
        }
        Err(err) => {
            if managed {
                (
                    LiveItemState::Drifted,
                    format!("Appx '{package_name}' query failed: {err}"),
                )
            } else {
                (
                    LiveItemState::WindowsDefault,
                    format!("Appx '{package_name}' unavailable: {err}"),
                )
            }
        }
    }
}

fn inspect_optional_feature_optimization(
    backend: &dyn SystemBackend,
    feature_names: &[&str],
    desired_enabled: bool,
    desired: &DesiredState,
) -> (LiveItemState, String) {
    if feature_names.is_empty() {
        return (
            LiveItemState::WindowsDefault,
            "No optional features defined".to_owned(),
        );
    }

    let managed = feature_names.iter().any(|name| {
        desired
            .optional_features
            .contains_key(&name.to_ascii_lowercase())
    });

    if managed {
        let mut mismatches = Vec::new();
        for &name in feature_names {
            let expected = desired
                .optional_features
                .get(&name.to_ascii_lowercase())
                .map_or(desired_enabled, |(_, exp, _)| *exp);
            match backend.optional_features().query_feature(name) {
                Ok(OptionalFeatureState::NotAvailable) => {
                    mismatches.push(format!("{name} not available"));
                }
                Ok(state) => {
                    if state.is_enabled_or_pending() != expected {
                        mismatches.push(format!(
                            "{name} expected {}, live {:?}",
                            enabled_label(expected),
                            state
                        ));
                    }
                }
                Err(err) => mismatches.push(format!("{name} query failed: {err}")),
            }
        }

        if mismatches.is_empty() {
            return (
                LiveItemState::WinDustApplied,
                format!(
                    "{}/{} optional feature(s) match active WinDust session",
                    feature_names.len(),
                    feature_names.len()
                ),
            );
        }

        return (
            LiveItemState::Drifted,
            format!("Optional feature drifted: {}", mismatches.join("; ")),
        );
    }

    let mut matched = 0usize;
    let mut not_available = 0usize;
    let mut access_denied = 0usize;
    let mut query_errors = 0usize;
    for &name in feature_names {
        match backend.optional_features().query_feature(name) {
            Ok(OptionalFeatureState::NotAvailable) => {
                not_available += 1;
            }
            Ok(state) => {
                if state.is_enabled_or_pending() == desired_enabled {
                    matched += 1;
                }
            }
            Err(WinOpsError::AccessDenied(_)) => {
                access_denied += 1;
                query_errors += 1;
            }
            Err(_) => {
                query_errors += 1;
            }
        }
    }

    if not_available == feature_names.len() {
        (
            LiveItemState::WindowsDefault,
            format!(
                "Optional feature(s) {} not available on this Windows edition",
                feature_names.join(", ")
            ),
        )
    } else if query_errors == feature_names.len() {
        let reason = if access_denied > 0 {
            "require Administrator privileges to inspect live DISM state"
        } else {
            "could not be queried via DISM"
        };
        (
            LiveItemState::WindowsDefault,
            format!("Optional feature(s) {} {reason}", feature_names.join(", ")),
        )
    } else if matched == feature_names.len() {
        (
            LiveItemState::UserCustom,
            format!(
                "Optional feature(s) {} already {} outside WinDust",
                feature_names.join(", "),
                enabled_label(desired_enabled)
            ),
        )
    } else if matched > 0 {
        (
            LiveItemState::UserCustom,
            format!(
                "Optional feature(s) partially configured outside WinDust ({matched}/{})",
                feature_names.len()
            ),
        )
    } else {
        (
            LiveItemState::WindowsDefault,
            format!(
                "Optional feature(s) {}: {} (Windows default)",
                feature_names.join(", "),
                enabled_label(!desired_enabled)
            ),
        )
    }
}

fn enabled_label(enabled: bool) -> &'static str {
    if enabled { "enabled" } else { "disabled" }
}

fn is_policy_registry_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with(r"software\policies\") || lower.starts_with(r"software\wow6432node\policies\")
}

/// Returns `true` when `entry.desired` matches Windows 11's out-of-the-box stock default
/// (such as ClearType preservation keys in `perf_visual_effects_snappy` or Windows 11 defaults
/// like Game Mode enabled, HAGS enabled on WDDM 2.7+, GameDVR background capture off,
/// Online Speech opt-in off, Taskbar Chat off on 23H2/24H2/25H2, and Aero Shake off).
fn is_stock_win11_default_entry(entry: &RegistryPolicyEntry) -> bool {
    let path = entry.key.path.as_str();
    let name = entry.key.name.as_str();
    match entry.key.hive {
        RegHive::Hkcu => {
            (path.eq_ignore_ascii_case(r"Control Panel\Desktop")
                && ((name.eq_ignore_ascii_case("FontSmoothing")
                    && entry.desired == RegValue::String("2".to_owned()))
                    || (name.eq_ignore_ascii_case("FontSmoothingType")
                        && entry.desired == RegValue::Dword(2))))
                || (path.eq_ignore_ascii_case(r"Software\Microsoft\GameBar")
                    && name.eq_ignore_ascii_case("AutoGameModeEnabled")
                    && entry.desired == RegValue::Dword(1))
                || (path.eq_ignore_ascii_case(r"Software\Microsoft\Windows\CurrentVersion\GameDVR")
                    && name.eq_ignore_ascii_case("AppCaptureEnabled")
                    && entry.desired == RegValue::Dword(0))
                || (path.eq_ignore_ascii_case(
                    r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy",
                ) && name.eq_ignore_ascii_case("HasAccepted")
                    && entry.desired == RegValue::Dword(0))
                || (path.eq_ignore_ascii_case(
                    r"Software\Microsoft\InputPersonalization\TrainedDataStore",
                ) && name.eq_ignore_ascii_case("HarvestContacts")
                    && entry.desired == RegValue::Dword(0))
                || (path.eq_ignore_ascii_case(r"Software\Microsoft\Windows\CurrentVersion\Search")
                    && name.eq_ignore_ascii_case("BackgroundAppGlobalToggle")
                    && entry.desired == RegValue::Dword(0))
                || (path.eq_ignore_ascii_case(
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                ) && ((name.eq_ignore_ascii_case("TaskbarMn")
                    && entry.desired == RegValue::Dword(0))
                    || (name.eq_ignore_ascii_case("DisallowShaking")
                        && entry.desired == RegValue::Dword(1))))
        }
        RegHive::Hklm => {
            path.eq_ignore_ascii_case(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers")
                && name.eq_ignore_ascii_case("HwSchMode")
                && entry.desired == RegValue::Dword(2)
        }
    }
}

/// Returns `true` for Windows 11 services that ship as `Disabled` out of the box.
fn is_stock_win11_disabled_service(service_name: &str) -> bool {
    service_name.eq_ignore_ascii_case("RemoteRegistry")
}

/// Returns `true` for Windows 11 scheduled tasks that ship disabled by default until opted in.
fn is_stock_win11_disabled_task(task_path: &str) -> bool {
    task_path.eq_ignore_ascii_case(r"\Microsoft\Windows\Maps\MapsUpdateTask")
}

fn display_value_name(name: &str) -> &str {
    if name.is_empty() { "(Default)" } else { name }
}

fn running_label(running: bool) -> &'static str {
    if running { "running" } else { "stopped" }
}

fn format_reg_value(val: &RegValue) -> String {
    match val {
        RegValue::Dword(v) => format!("DWORD({v})"),
        RegValue::String(s) => format!("\"{s}\""),
        RegValue::ExpandString(s) => format!("EXPAND(\"{s}\")"),
    }
}

fn format_opt_reg_value(val: Option<&RegValue>) -> String {
    match val {
        Some(v) => format_reg_value(v),
        None => "absent".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_state_snapshot_helpers_and_json_roundtrip() {
        let mut optimizations = BTreeMap::new();
        optimizations.insert(
            "privacy_telemetry_basic".to_owned(),
            LiveOptimizationStatus {
                optimization_id: "privacy_telemetry_basic".to_owned(),
                state: LiveItemState::WinDustApplied,
                detail: "AllowTelemetry = 1".to_owned(),
            },
        );
        optimizations.insert(
            "ai_windows_copilot".to_owned(),
            LiveOptimizationStatus {
                optimization_id: "ai_windows_copilot".to_owned(),
                state: LiveItemState::Drifted,
                detail: "TurnOffWindowsCopilot reset by Windows Update".to_owned(),
            },
        );

        let mut app_probes = BTreeMap::new();
        app_probes.insert("everything".to_owned(), InstallProbe::NotInstalled);

        let snapshot = LiveStateSnapshot {
            captured_at: Utc::now(),
            catalog_trust: CatalogTrustState::Embedded,
            active_apply_session_id: Some("20261229T050000.000Z-abcd1234".to_owned()),
            optimizations,
            app_probes,
        };

        assert_eq!(
            snapshot.optimization_state("privacy_telemetry_basic"),
            Some(LiveItemState::WinDustApplied)
        );
        assert_eq!(snapshot.count_by_state(LiveItemState::Drifted), 1);
        assert_eq!(
            snapshot.app_probe("everything"),
            Some(&InstallProbe::NotInstalled)
        );

        let json = serde_json::to_string(&snapshot).expect("serialize live snapshot");
        let parsed: LiveStateSnapshot =
            serde_json::from_str(&json).expect("deserialize live snapshot");
        assert_eq!(parsed, snapshot);
    }

    #[test]
    fn untouched_windows11_25h2_defaults_classify_as_windows_default_not_user_custom() {
        use windust_catalog::Catalog;
        use windust_winops::{AppxPackageState, MockSystemBackend, RegistryKeySpec, ServiceState};

        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = WinDustPaths::from_home(tmp.path().join("WinDust"));
        let catalog = Catalog::load_embedded().expect("embedded catalog");
        let journal = JournalStore::new(paths.journal.clone());
        let backend = MockSystemBackend::new();

        // Seed realistic out-of-the-box Windows 11 Pro 25H2 registry defaults that previously
        // triggered false UserCustom hits.
        let stock_reg_values = [
            (
                RegHive::Hkcu,
                r"Control Panel\Desktop",
                "FontSmoothing",
                RegValue::String("2".to_owned()),
            ),
            (
                RegHive::Hkcu,
                r"Control Panel\Desktop",
                "FontSmoothingType",
                RegValue::Dword(2),
            ),
            (
                RegHive::Hkcu,
                r"Control Panel\Desktop",
                "MenuShowDelay",
                RegValue::String("400".to_owned()),
            ),
            (
                RegHive::Hkcu,
                r"Control Panel\Accessibility\StickyKeys",
                "Flags",
                RegValue::String("510".to_owned()),
            ),
            (
                RegHive::Hkcu,
                r"Software\Microsoft\GameBar",
                "AutoGameModeEnabled",
                RegValue::Dword(1),
            ),
            (
                RegHive::Hklm,
                r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers",
                "HwSchMode",
                RegValue::Dword(2),
            ),
            (
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\GameDVR",
                "AppCaptureEnabled",
                RegValue::Dword(0),
            ),
            (
                RegHive::Hkcu,
                r"System\GameConfigStore",
                "GameDVR_Enabled",
                RegValue::Dword(1),
            ),
            (
                RegHive::Hkcu,
                r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy",
                "HasAccepted",
                RegValue::Dword(0),
            ),
            (
                RegHive::Hkcu,
                r"Software\Microsoft\InputPersonalization\TrainedDataStore",
                "HarvestContacts",
                RegValue::Dword(0),
            ),
            (
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Search",
                "BackgroundAppGlobalToggle",
                RegValue::Dword(0),
            ),
            (
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "TaskbarMn",
                RegValue::Dword(0),
            ),
            (
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "DisallowShaking",
                RegValue::Dword(1),
            ),
            (
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "HideFileExt",
                RegValue::Dword(1),
            ),
            (
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "LaunchTo",
                RegValue::Dword(2),
            ),
            (
                RegHive::Hklm,
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile",
                "NetworkThrottlingIndex",
                RegValue::Dword(10),
            ),
            (
                RegHive::Hklm,
                r"SYSTEM\CurrentControlSet\Control\PriorityControl",
                "Win32PrioritySeparation",
                RegValue::Dword(2),
            ),
        ];
        for (hive, path, name, value) in stock_reg_values {
            backend.seed_registry(
                &RegistryKeySpec {
                    hive,
                    path: path.to_owned(),
                    name: name.to_owned(),
                },
                value,
            );
        }

        // Stock Windows 11 services: RemoteRegistry is Disabled by default, Fax is absent.
        backend.set_service_state(
            "RemoteRegistry",
            ServiceState {
                start_type: ServiceStartType::Disabled,
                running: false,
            },
        );
        backend.remove_service("Fax");

        // Stock Windows 11 MapsUpdateTask is disabled when offline maps are unused.
        backend.seed_task(r"\Microsoft\Windows\Maps\MapsUpdateTask", false);

        // Consumer Appx packages absent on a clean Windows 11 Pro 25H2 image.
        for item in all_optimizations() {
            if let OptimizationAction::AppxDebloat { package_name, .. } = item.action {
                backend.seed_appx(package_name, AppxPackageState::absent());
            }
        }

        let snap = inspect_live_state_with_probes(
            &backend,
            &catalog,
            &paths,
            &journal,
            CatalogTrustState::Embedded,
            false,
        )
        .expect("inspect stock Windows 11 25H2");

        let unexpected_custom: Vec<_> = snap
            .optimizations
            .values()
            .filter(|entry| entry.state != LiveItemState::WindowsDefault)
            .collect();
        assert!(
            unexpected_custom.is_empty(),
            "stock Windows 11 25H2 defaults must classify as WindowsDefault, got: {unexpected_custom:?}"
        );
        assert_eq!(
            snap.count_by_state(LiveItemState::WindowsDefault),
            all_optimizations().len()
        );
        assert_eq!(snap.count_by_state(LiveItemState::UserCustom), 0);
    }

    #[test]
    fn genuine_non_default_user_tweaks_still_classify_as_user_custom() {
        use windust_catalog::Catalog;
        use windust_winops::{MockSystemBackend, RegistryKeySpec, ServiceState};

        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = WinDustPaths::from_home(tmp.path().join("WinDust"));
        let catalog = Catalog::load_embedded().expect("embedded catalog");
        let journal = JournalStore::new(paths.journal.clone());
        let backend = MockSystemBackend::new();

        // 1. User disabled Game Mode (diverges from Win11 default 1) -> UserCustom.
        backend.seed_registry(
            &RegistryKeySpec {
                hive: RegHive::Hkcu,
                path: r"Software\Microsoft\GameBar".to_owned(),
                name: "AutoGameModeEnabled".to_owned(),
            },
            RegValue::Dword(0),
        );
        // 2. User disabled minimize animation in perf_visual_effects_snappy -> UserCustom.
        backend.seed_registry(
            &RegistryKeySpec {
                hive: RegHive::Hkcu,
                path: r"Control Panel\Desktop\WindowMetrics".to_owned(),
                name: "MinAnimate".to_owned(),
            },
            RegValue::String("0".to_owned()),
        );
        // 3. User set GameDVR_Enabled = 0 (non-default entry) -> UserCustom.
        backend.seed_registry(
            &RegistryKeySpec {
                hive: RegHive::Hkcu,
                path: r"System\GameConfigStore".to_owned(),
                name: "GameDVR_Enabled".to_owned(),
            },
            RegValue::Dword(0),
        );
        // 4. User disabled DiagTrack service -> UserCustom.
        backend.set_service_state(
            "DiagTrack",
            ServiceState {
                start_type: ServiceStartType::Disabled,
                running: false,
            },
        );
        // 5. User disabled CEIP Consolidator task -> UserCustom.
        backend.seed_task(
            r"\Microsoft\Windows\Customer Experience Improvement Program\Consolidator",
            false,
        );

        let snap = inspect_live_state_with_probes(
            &backend,
            &catalog,
            &paths,
            &journal,
            CatalogTrustState::Embedded,
            false,
        )
        .expect("inspect custom tweaks");

        for id in [
            "perf_enable_game_mode",
            "perf_visual_effects_snappy",
            "perf_disable_gamedvr",
            "svc_diagtrack_disable",
            "task_ceip_consolidator",
        ] {
            assert_eq!(
                snap.optimization_state(id),
                Some(LiveItemState::UserCustom),
                "expected genuine tweak '{id}' to classify as UserCustom"
            );
        }
    }
}
