use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use windust_catalog::{Catalog, CatalogTrustState};
use windust_winops::{
    InstallProbe, OptimizationAction, OptionalFeatureState, RegValue, RegistryPolicyEntry,
    ServiceStartType, SystemBackend, all_optimizations, wufb_security_only_entries,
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
    let mut matched_count = 0usize;
    let mut first_matched: Option<String> = None;
    let mut first_custom_policy: Option<String> = None;
    let mut first_default_present: Option<String> = None;

    for entry in entries {
        let name = display_value_name(&entry.key.name);
        if let Ok(Some(actual)) = backend.registry().read_value(&entry.key) {
            if actual == entry.desired {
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

    if matched_count == entries.len() {
        let detail = if entries.len() == 1 {
            format!(
                "Already configured outside WinDust: {}",
                first_matched.unwrap_or_default()
            )
        } else {
            format!(
                "Already configured outside WinDust ({matched_count}/{} values match, e.g. {})",
                entries.len(),
                first_matched.unwrap_or_default()
            )
        };
        (LiveItemState::UserCustom, detail)
    } else if matched_count > 0 {
        (
            LiveItemState::UserCustom,
            format!(
                "Partially configured outside WinDust ({matched_count}/{} values match, e.g. {})",
                entries.len(),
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
                (
                    LiveItemState::UserCustom,
                    format!("Appx '{package_name}' not installed (removed outside WinDust)"),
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
            Err(_) => {}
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
}
