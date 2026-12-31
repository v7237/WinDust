use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windust_catalog::Catalog;
use windust_winops::{
    DnsConfig, DnsPreset, InstallProbe, OptimizationAction, OptionalFeatureState, RegHive,
    RegValue, RegistryKeySpec, ServiceStartType, SystemBackend, WinOpsError, find_optimization,
    ifeo::ifeo_debugger_key,
};

use crate::engine::revert_single_entry;
use crate::error::CoreError;
use crate::journal::{JournalEntry, JournalSession, JournalStore};
use crate::paths::WinDustPaths;
use crate::prefetch::prefetch_apps;
use crate::preflight::uac_blocking_report;
use crate::presets::{apply_app_preset, preset_spec};
use crate::v04_contracts::AppPresetId;
use crate::{SessionKind, SessionStatus};

/// Individual configuration drift detected by comparing effective active journal state
/// against live Windows state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DriftItem {
    RegistryPolicy {
        key: RegistryKeySpec,
        expected: Option<RegValue>,
        actual: Option<RegValue>,
        description: String,
        requires_admin: bool,
    },
    Service {
        service: String,
        expected_start_type: ServiceStartType,
        expected_running: bool,
        actual_start_type: ServiceStartType,
        actual_running: bool,
        requires_admin: bool,
    },
    Ifeo {
        target_exe: String,
        expected_debugger: String,
        actual_debugger: Option<String>,
        requires_admin: bool,
    },
    Autostart {
        name: String,
        expected_command: String,
        actual_command: Option<String>,
        requires_admin: bool,
    },
    ManagedAppMissing {
        app_id: String,
        provider: String,
        requires_admin: bool,
    },
    ScheduledTask {
        task_path: String,
        expected_enabled: bool,
        actual_enabled: bool,
        optimization_id: String,
        requires_admin: bool,
    },
    AppxPackage {
        package_name: String,
        package_family_name: String,
        store_id: String,
        optimization_id: String,
        remove_provisioned: bool,
        requires_admin: bool,
    },
    OptionalFeature {
        feature_name: String,
        expected_enabled: bool,
        actual_enabled: bool,
        optimization_id: String,
        requires_admin: bool,
    },
    PowerScheme {
        expected_guid: String,
        actual_guid: String,
        optimization_id: String,
        requires_admin: bool,
    },
    Dns {
        interface_name: String,
        expected_preset: DnsPreset,
        actual: DnsConfig,
        optimization_id: String,
        requires_admin: bool,
    },
    AppPreset {
        app_id: String,
        config_path: PathBuf,
        missing: bool,
        requires_admin: bool,
    },
}

impl DriftItem {
    #[must_use]
    pub const fn requires_admin(&self) -> bool {
        match self {
            Self::RegistryPolicy { requires_admin, .. }
            | Self::Service { requires_admin, .. }
            | Self::Ifeo { requires_admin, .. }
            | Self::Autostart { requires_admin, .. }
            | Self::ManagedAppMissing { requires_admin, .. }
            | Self::ScheduledTask { requires_admin, .. }
            | Self::AppxPackage { requires_admin, .. }
            | Self::OptionalFeature { requires_admin, .. }
            | Self::PowerScheme { requires_admin, .. }
            | Self::Dns { requires_admin, .. }
            | Self::AppPreset { requires_admin, .. } => *requires_admin,
        }
    }

    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::RegistryPolicy { key, .. } => {
                format!("policy:{:?}\\{}\\{}", key.hive, key.path, key.name)
            }
            Self::Service { service, .. } => format!("service:{service}"),
            Self::Ifeo { target_exe, .. } => format!("ifeo:{target_exe}"),
            Self::Autostart { name, .. } => format!("autostart:{name}"),
            Self::ManagedAppMissing { app_id, .. } => format!("app:{app_id}"),
            Self::ScheduledTask { task_path, .. } => format!("task:{task_path}"),
            Self::AppxPackage { package_name, .. } => format!("appx:{package_name}"),
            Self::OptionalFeature { feature_name, .. } => format!("feature:{feature_name}"),
            Self::PowerScheme { expected_guid, .. } => format!("power:{expected_guid}"),
            Self::Dns {
                interface_name,
                expected_preset,
                ..
            } => format!("dns:{interface_name}({})", expected_preset.as_str()),
            Self::AppPreset { app_id, .. } => format!("preset:{app_id}"),
        }
    }
}

/// Read-only diagnostic report returned by `doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    pub checked_sessions: usize,
    pub latest_apply_session_id: Option<String>,
    pub items: Vec<DriftItem>,
    pub requires_admin_to_fix: bool,
}

impl DoctorReport {
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.items.is_empty()
    }

    #[must_use]
    pub fn drift_count(&self) -> usize {
        self.items.len()
    }
}

/// Result of `doctor --fix`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorFixReport {
    pub dry_run: bool,
    pub session_id: Option<String>,
    pub parent_apply_session_id: Option<String>,
    pub report: DoctorReport,
    pub repaired_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct DesiredPolicy {
    pub(crate) key: RegistryKeySpec,
    pub(crate) expected: Option<RegValue>,
    pub(crate) description: String,
}

#[derive(Debug)]
pub(crate) struct DesiredAppxRemoval {
    pub(crate) package_name: String,
    pub(crate) package_family_name: String,
    pub(crate) store_id: String,
    pub(crate) optimization_id: String,
    pub(crate) remove_provisioned: bool,
}

#[derive(Debug, Default)]
pub(crate) struct DesiredState {
    pub(crate) policies: BTreeMap<(u8, String, String), DesiredPolicy>,
    pub(crate) services: BTreeMap<String, (String, ServiceStartType, bool)>,
    pub(crate) ifeo: BTreeMap<String, (String, String)>,
    pub(crate) autostart: BTreeMap<String, (String, String)>,
    pub(crate) managed_apps: BTreeMap<String, String>,
    pub(crate) tasks: BTreeMap<String, (String, bool, String)>,
    pub(crate) appx_removals: BTreeMap<String, DesiredAppxRemoval>,
    pub(crate) optional_features: BTreeMap<String, (String, bool, String)>,
    pub(crate) power_scheme: Option<(String, String)>,
    pub(crate) dns: BTreeMap<String, (String, DnsPreset, String)>,
    pub(crate) app_presets: BTreeMap<String, (String, PathBuf)>,
}

pub(crate) fn hive_rank(hive: RegHive) -> u8 {
    match hive {
        RegHive::Hklm => 0,
        RegHive::Hkcu => 1,
    }
}

pub(crate) fn policy_map_key(key: &RegistryKeySpec) -> (u8, String, String) {
    (
        hive_rank(key.hive),
        key.path.to_ascii_lowercase(),
        key.name.to_ascii_lowercase(),
    )
}

pub(crate) fn reconstruct_desired_state(active_sessions: &[JournalSession]) -> DesiredState {
    let mut desired = DesiredState::default();

    // Replay chronologically so newer Applied/Repair sessions take precedence.
    for session in active_sessions {
        if session.status != SessionStatus::Applied {
            continue;
        }
        for entry in &session.entries {
            match entry {
                JournalEntry::RegistryChange {
                    key,
                    applied,
                    description,
                    ..
                } => {
                    let map_key = policy_map_key(key);
                    desired.policies.insert(
                        map_key,
                        DesiredPolicy {
                            key: key.clone(),
                            expected: applied.clone(),
                            description: description.clone(),
                        },
                    );
                }
                JournalEntry::ServiceChange {
                    service,
                    applied_start_type,
                    applied_running,
                    ..
                } => {
                    desired.services.insert(
                        service.to_ascii_lowercase(),
                        (service.clone(), *applied_start_type, *applied_running),
                    );
                }
                JournalEntry::IfeoChange {
                    target_exe,
                    applied_debugger,
                    ..
                } => {
                    desired.ifeo.insert(
                        target_exe.to_ascii_lowercase(),
                        (target_exe.clone(), applied_debugger.clone()),
                    );
                }
                JournalEntry::AutostartChange {
                    name,
                    applied_command,
                    ..
                } => {
                    desired.autostart.insert(
                        name.to_ascii_lowercase(),
                        (name.clone(), applied_command.clone()),
                    );
                }
                JournalEntry::PackageInstall {
                    app_id,
                    provider,
                    preexisting,
                    installed_artifact,
                } => {
                    let protected = *preexisting
                        || installed_artifact
                            .as_ref()
                            .is_some_and(|a| a.already_present_at_install_time);
                    if !protected && installed_artifact.is_some() {
                        desired
                            .managed_apps
                            .insert(app_id.clone(), provider.clone());
                    }
                }
                JournalEntry::RestorePoint { .. } => {}
                JournalEntry::ScheduledTaskChange {
                    task_path,
                    applied_enabled,
                    optimization_id,
                    ..
                } => {
                    desired.tasks.insert(
                        task_path.to_ascii_lowercase(),
                        (task_path.clone(), *applied_enabled, optimization_id.clone()),
                    );
                }
                JournalEntry::AppxRemoval {
                    optimization_id,
                    package_name,
                    package_family_name,
                    store_id,
                    prior_provisioned,
                    ..
                } => {
                    let remove_provisioned = find_optimization(optimization_id)
                        .and_then(|item| match item.action {
                            OptimizationAction::AppxDebloat {
                                remove_provisioned, ..
                            } => Some(remove_provisioned),
                            _ => None,
                        })
                        .unwrap_or(*prior_provisioned);
                    desired.appx_removals.insert(
                        package_name.to_ascii_lowercase(),
                        DesiredAppxRemoval {
                            package_name: package_name.clone(),
                            package_family_name: package_family_name.clone(),
                            store_id: store_id.clone(),
                            optimization_id: optimization_id.clone(),
                            remove_provisioned,
                        },
                    );
                }
                JournalEntry::OptionalFeatureChange {
                    optimization_id,
                    feature_name,
                    applied_enabled,
                    ..
                } => {
                    desired.optional_features.insert(
                        feature_name.to_ascii_lowercase(),
                        (
                            feature_name.clone(),
                            *applied_enabled,
                            optimization_id.clone(),
                        ),
                    );
                }
                JournalEntry::PowerSchemeChange {
                    applied_guid,
                    optimization_id,
                    ..
                } => {
                    desired.power_scheme = Some((applied_guid.clone(), optimization_id.clone()));
                }
                JournalEntry::DnsChange {
                    prior,
                    applied_preset,
                    optimization_id,
                } => {
                    desired.dns.insert(
                        prior.interface_name.to_ascii_lowercase(),
                        (
                            prior.interface_name.clone(),
                            *applied_preset,
                            optimization_id.clone(),
                        ),
                    );
                }
                JournalEntry::AppPresetChange {
                    app_id,
                    config_path,
                    ..
                } => {
                    desired.app_presets.insert(
                        app_id.to_ascii_lowercase(),
                        (app_id.clone(), config_path.clone()),
                    );
                }
            }
        }
    }

    desired
}

/// Inspects live OS state against effective desired state from active sessions (zero mutations).
pub fn run_doctor(
    backend: &dyn SystemBackend,
    catalog: &Catalog,
    paths: &WinDustPaths,
    journal: &JournalStore,
) -> Result<DoctorReport, CoreError> {
    let active_sessions: Vec<JournalSession> = journal
        .active_sessions()?
        .into_iter()
        .filter(|s| s.status == SessionStatus::Applied)
        .collect();

    let latest_apply_session_id = active_sessions
        .iter()
        .rev()
        .find(|s| s.session_kind == SessionKind::Apply)
        .map(|s| s.id.clone());

    let desired = reconstruct_desired_state(&active_sessions);
    let mut items = Vec::new();

    // 1. Registry policies (win11_debloat & Just the Browser)
    for DesiredPolicy {
        key,
        expected,
        description,
    } in desired.policies.values()
    {
        let actual = backend.registry().read_value(key)?;
        if &actual != expected {
            items.push(DriftItem::RegistryPolicy {
                key: key.clone(),
                expected: expected.clone(),
                actual,
                description: description.clone(),
                requires_admin: key.hive == RegHive::Hklm,
            });
        }
    }

    // 2. Services (e.g. WSearch; absent services are skipped cleanly)
    for (service, expected_start_type, expected_running) in desired.services.values() {
        let actual = match backend.services().query_service(service) {
            Ok(state) => state,
            Err(WinOpsError::ServiceNotFound(_)) => continue,
            Err(err) => return Err(err.into()),
        };
        if actual.start_type != *expected_start_type || actual.running != *expected_running {
            items.push(DriftItem::Service {
                service: service.clone(),
                expected_start_type: *expected_start_type,
                expected_running: *expected_running,
                actual_start_type: actual.start_type,
                actual_running: actual.running,
                requires_admin: true,
            });
        }
    }

    // 3. IFEO redirections
    for (target_exe, expected_debugger) in desired.ifeo.values() {
        let key = ifeo_debugger_key(target_exe)?;
        let actual_debugger = match backend.registry().read_value(&key)? {
            Some(RegValue::String(s) | RegValue::ExpandString(s)) => Some(s),
            Some(RegValue::Dword(v)) => Some(v.to_string()),
            None => None,
        };
        if actual_debugger.as_deref() != Some(expected_debugger.as_str()) {
            items.push(DriftItem::Ifeo {
                target_exe: target_exe.clone(),
                expected_debugger: expected_debugger.clone(),
                actual_debugger,
                requires_admin: true,
            });
        }
    }

    // 4. Autostart entries
    for (name, expected_command) in desired.autostart.values() {
        let actual_command = backend.autostart().read_run_entry(name)?;
        if actual_command.as_deref() != Some(expected_command.as_str()) {
            items.push(DriftItem::Autostart {
                name: name.clone(),
                expected_command: expected_command.clone(),
                actual_command,
                requires_admin: false,
            });
        }
    }

    // 5. Managed apps installed by WinDust
    for (app_id, provider) in &desired.managed_apps {
        let Some(app) = catalog.find_app(app_id) else {
            continue;
        };
        let Some(prov) = backend.provider(provider) else {
            continue;
        };
        if matches!(prov.probe(app, &paths.apps)?, InstallProbe::NotInstalled) {
            items.push(DriftItem::ManagedAppMissing {
                app_id: app_id.clone(),
                provider: provider.clone(),
                requires_admin: false,
            });
        }
    }

    // 6. Scheduled telemetry tasks (NotPresent is never treated as drift)
    for (task_path, expected_enabled, optimization_id) in desired.tasks.values() {
        let actual = backend.tasks().query_task(task_path)?;
        if actual.exists && actual.enabled != *expected_enabled {
            items.push(DriftItem::ScheduledTask {
                task_path: task_path.clone(),
                expected_enabled: *expected_enabled,
                actual_enabled: actual.enabled,
                optimization_id: optimization_id.clone(),
                requires_admin: true,
            });
        }
    }

    // 7. Tier 1 removed Appx packages (detect if reinstalled by a Windows feature update)
    for appx in desired.appx_removals.values() {
        let actual = backend.appx().query_appx(&appx.package_name)?;
        if actual.is_present() {
            items.push(DriftItem::AppxPackage {
                package_name: appx.package_name.clone(),
                package_family_name: appx.package_family_name.clone(),
                store_id: appx.store_id.clone(),
                optimization_id: appx.optimization_id.clone(),
                remove_provisioned: appx.remove_provisioned,
                requires_admin: appx.remove_provisioned,
            });
        }
    }

    // 8. Tier 1 Windows Optional Features
    for (feature_name, expected_enabled, optimization_id) in desired.optional_features.values() {
        let actual = backend.optional_features().query_feature(feature_name)?;
        if actual != OptionalFeatureState::NotAvailable
            && actual.is_enabled_or_pending() != *expected_enabled
        {
            items.push(DriftItem::OptionalFeature {
                feature_name: feature_name.clone(),
                expected_enabled: *expected_enabled,
                actual_enabled: actual.is_enabled_or_pending(),
                optimization_id: optimization_id.clone(),
                requires_admin: true,
            });
        }
    }

    // 9. Power scheme (v0.4)
    if let Some((expected_guid, optimization_id)) = &desired.power_scheme {
        let actual_guid = backend.power().active_power_scheme()?;
        if !actual_guid.eq_ignore_ascii_case(expected_guid) {
            items.push(DriftItem::PowerScheme {
                expected_guid: expected_guid.clone(),
                actual_guid,
                optimization_id: optimization_id.clone(),
                requires_admin: false,
            });
        }
    }

    // 10. DNS configuration (v0.4)
    for (interface_name, expected_preset, optimization_id) in desired.dns.values() {
        let actual = backend.dns().query_active_dns()?;
        if actual.interface_name.eq_ignore_ascii_case(interface_name)
            && !dns_matches_preset(&actual, *expected_preset)
        {
            items.push(DriftItem::Dns {
                interface_name: interface_name.clone(),
                expected_preset: *expected_preset,
                actual,
                optimization_id: optimization_id.clone(),
                requires_admin: true,
            });
        }
    }

    // 11. Application cohesion presets (v0.4)
    for (app_id, config_path) in desired.app_presets.values() {
        let Ok(preset_id) = app_id.parse::<AppPresetId>() else {
            continue;
        };
        let expected_bytes = preset_spec(preset_id).contents.as_bytes();
        match backend.file_backup().read_file_bytes(config_path)? {
            None => {
                items.push(DriftItem::AppPreset {
                    app_id: app_id.clone(),
                    config_path: config_path.clone(),
                    missing: true,
                    requires_admin: false,
                });
            }
            Some(actual_bytes) if actual_bytes != expected_bytes => {
                items.push(DriftItem::AppPreset {
                    app_id: app_id.clone(),
                    config_path: config_path.clone(),
                    missing: false,
                    requires_admin: false,
                });
            }
            Some(_) => {}
        }
    }

    let requires_admin_to_fix = items.iter().any(DriftItem::requires_admin);

    Ok(DoctorReport {
        checked_sessions: active_sessions.len(),
        latest_apply_session_id,
        items,
        requires_admin_to_fix,
    })
}

/// Repairs only drifted items detected by `run_doctor`, recording a `SessionKind::Repair`
/// journal linked to the latest active `Apply` session via `parent_apply_session_id`.
pub fn fix_drift(
    backend: &dyn SystemBackend,
    catalog: &Catalog,
    paths: &WinDustPaths,
    journal: &JournalStore,
    dry_run: bool,
) -> Result<DoctorFixReport, CoreError> {
    let report = run_doctor(backend, catalog, paths, journal)?;

    if report.is_clean() || dry_run {
        return Ok(DoctorFixReport {
            dry_run,
            session_id: None,
            parent_apply_session_id: report.latest_apply_session_id.clone(),
            report,
            repaired_count: 0,
            warnings: Vec::new(),
        });
    }

    // Granular UAC check: require Admin only when at least one drifted item needs elevation.
    if report.requires_admin_to_fix && !backend.inspector().is_elevated()? {
        return Err(CoreError::PreflightBlocked(Box::new(uac_blocking_report(
            "doctor --fix",
        ))));
    }

    // Prefetch any missing github_release apps BEFORE any OS mutation.
    let gh_apps_to_prefetch: Vec<String> = report
        .items
        .iter()
        .filter_map(|item| match item {
            DriftItem::ManagedAppMissing {
                app_id, provider, ..
            } if provider == "github_release" => Some(app_id.clone()),
            _ => None,
        })
        .collect();
    let prefetched = prefetch_apps(&gh_apps_to_prefetch, catalog, backend, paths)?;

    paths.ensure_dirs()?;

    let parent_apply_session_id = report.latest_apply_session_id.clone();
    let mut session = JournalSession::new(
        "doctor-repair",
        SessionKind::Repair,
        parent_apply_session_id.clone(),
    );
    journal.save_atomic(&session)?;

    let mut repaired_count = 0usize;

    for item in &report.items {
        let repair_res = apply_single_drift_fix(
            item,
            backend,
            catalog,
            paths,
            journal,
            &mut session,
            &prefetched.artifacts,
        );
        match repair_res {
            Ok(()) => {
                repaired_count += 1;
            }
            Err(err) => {
                let label = item.label();
                let err_msg = err.to_string();
                let mut rollback_errors = Vec::new();
                let mut skipped = Vec::new();
                let mut actions = Vec::new();
                let mut uninstalled_apps = std::collections::HashSet::new();
                for entry in session.entries.iter().rev() {
                    revert_single_entry(
                        backend,
                        catalog,
                        &session.id,
                        entry,
                        &mut actions,
                        &mut skipped,
                        &mut uninstalled_apps,
                        &mut rollback_errors,
                    );
                }
                session.status = if rollback_errors.is_empty() {
                    SessionStatus::RolledBack
                } else {
                    SessionStatus::PartialFailed
                };
                session.warnings.push(format!(
                    "Repair failed at '{label}'; auto-rollback completed with {} error(s): {err_msg}",
                    rollback_errors.len()
                ));
                let _ = journal.save_atomic(&session);

                return Err(CoreError::ApplyFailed {
                    step: label,
                    error: err_msg,
                    auto_rolled_back: rollback_errors.is_empty(),
                    rollback_errors,
                    session_id: session.id,
                });
            }
        }
    }

    session.status = SessionStatus::Applied;
    journal.save_atomic(&session)?;

    Ok(DoctorFixReport {
        dry_run: false,
        session_id: Some(session.id),
        parent_apply_session_id,
        report,
        repaired_count,
        warnings: session.warnings,
    })
}

fn apply_single_drift_fix(
    item: &DriftItem,
    backend: &dyn SystemBackend,
    catalog: &Catalog,
    paths: &WinDustPaths,
    journal: &JournalStore,
    session: &mut JournalSession,
    prefetched: &BTreeMap<String, windust_winops::DownloadedFile>,
) -> Result<(), CoreError> {
    match item {
        DriftItem::RegistryPolicy {
            key,
            expected,
            actual,
            description,
            ..
        } => {
            session.entries.push(JournalEntry::RegistryChange {
                key: key.clone(),
                prior: actual.clone(),
                applied: expected.clone(),
                description: description.clone(),
            });
            journal.save_atomic(session)?;
            match expected {
                Some(val) => backend.registry().write_value(key, val)?,
                None => backend.registry().delete_value(key)?,
            }
            Ok(())
        }

        DriftItem::Service {
            service,
            expected_start_type,
            expected_running,
            actual_start_type,
            actual_running,
            ..
        } => {
            session.entries.push(JournalEntry::ServiceChange {
                service: service.clone(),
                prior_start_type: *actual_start_type,
                prior_running: *actual_running,
                applied_start_type: *expected_start_type,
                applied_running: *expected_running,
            });
            journal.save_atomic(session)?;

            backend
                .services()
                .set_start_type(service, *expected_start_type)?;
            if *expected_running {
                if !*actual_running {
                    backend.services().start_service(service)?;
                }
            } else if *actual_running {
                backend.services().stop_service(service)?;
            }
            Ok(())
        }

        DriftItem::Ifeo {
            target_exe,
            expected_debugger,
            actual_debugger,
            ..
        } => {
            let key = ifeo_debugger_key(target_exe)?;
            session.entries.push(JournalEntry::IfeoChange {
                target_exe: target_exe.clone(),
                prior_debugger: actual_debugger.clone(),
                applied_debugger: expected_debugger.clone(),
            });
            journal.save_atomic(session)?;

            backend
                .registry()
                .write_value(&key, &RegValue::String(expected_debugger.clone()))?;
            Ok(())
        }

        DriftItem::Autostart {
            name,
            expected_command,
            actual_command,
            ..
        } => {
            session.entries.push(JournalEntry::AutostartChange {
                name: name.clone(),
                prior_command: actual_command.clone(),
                applied_command: expected_command.clone(),
            });
            journal.save_atomic(session)?;

            backend
                .autostart()
                .write_run_entry(name, expected_command)?;
            Ok(())
        }

        DriftItem::ManagedAppMissing {
            app_id, provider, ..
        } => {
            let app = catalog.find_app(app_id).ok_or_else(|| {
                CoreError::InvalidPlan(format!("app '{app_id}' not found in catalog"))
            })?;
            let prov = backend.provider(provider).ok_or_else(|| {
                CoreError::WinOps(windust_winops::WinOpsError::ProviderUnavailable(
                    provider.clone(),
                ))
            })?;

            session.entries.push(JournalEntry::PackageInstall {
                app_id: app.id.clone(),
                provider: provider.clone(),
                preexisting: false,
                installed_artifact: None,
            });
            journal.save_atomic(session)?;

            let staged = prefetched.get(&app.id);
            let artifact = prov.install(app, &paths.apps, staged)?;
            if let Some(JournalEntry::PackageInstall {
                preexisting,
                installed_artifact,
                ..
            }) = session.entries.last_mut()
            {
                if artifact.already_present_at_install_time {
                    *preexisting = true;
                }
                *installed_artifact = Some(artifact);
            }
            journal.save_atomic(session)?;
            Ok(())
        }

        DriftItem::ScheduledTask {
            task_path,
            expected_enabled,
            actual_enabled,
            optimization_id,
            ..
        } => {
            session.entries.push(JournalEntry::ScheduledTaskChange {
                task_path: task_path.clone(),
                prior_enabled: *actual_enabled,
                applied_enabled: *expected_enabled,
                optimization_id: optimization_id.clone(),
            });
            journal.save_atomic(session)?;

            backend
                .tasks()
                .set_task_enabled(task_path, *expected_enabled)?;
            Ok(())
        }

        DriftItem::AppxPackage {
            package_name,
            package_family_name,
            store_id,
            optimization_id,
            remove_provisioned,
            ..
        } => {
            let state = backend.appx().query_appx(package_name)?;
            session.entries.push(JournalEntry::AppxRemoval {
                optimization_id: optimization_id.clone(),
                package_name: package_name.clone(),
                package_family_name: package_family_name.clone(),
                store_id: store_id.clone(),
                prior_installed: state.installed_for_user,
                prior_provisioned: state.provisioned,
            });
            journal.save_atomic(session)?;

            if state.is_present() {
                backend
                    .appx()
                    .remove_appx(package_name, *remove_provisioned)?;
            }
            Ok(())
        }

        DriftItem::OptionalFeature {
            feature_name,
            expected_enabled,
            actual_enabled,
            optimization_id,
            ..
        } => {
            session.entries.push(JournalEntry::OptionalFeatureChange {
                optimization_id: optimization_id.clone(),
                feature_name: feature_name.clone(),
                prior_enabled: *actual_enabled,
                applied_enabled: *expected_enabled,
                reboot_required: false,
            });
            journal.save_atomic(session)?;

            let outcome = backend
                .optional_features()
                .set_feature_enabled(feature_name, *expected_enabled)?;
            if let Some(JournalEntry::OptionalFeatureChange {
                reboot_required, ..
            }) = session.entries.last_mut()
            {
                *reboot_required = outcome.reboot_required;
            }
            if outcome.reboot_required {
                session.warnings.push(format!(
                    "Optional feature '{feature_name}' requires a system reboot to complete repair"
                ));
            }
            journal.save_atomic(session)?;
            Ok(())
        }

        DriftItem::PowerScheme {
            expected_guid,
            actual_guid,
            optimization_id,
            ..
        } => {
            session.entries.push(JournalEntry::PowerSchemeChange {
                prior_guid: actual_guid.clone(),
                applied_guid: expected_guid.clone(),
                optimization_id: optimization_id.clone(),
            });
            journal.save_atomic(session)?;

            backend.power().set_power_scheme(expected_guid)?;
            if let Ok(actual_guid) = backend.power().active_power_scheme()
                && !actual_guid.eq_ignore_ascii_case(expected_guid)
                && let Some(JournalEntry::PowerSchemeChange { applied_guid, .. }) =
                    session.entries.last_mut()
            {
                *applied_guid = actual_guid;
                journal.save_atomic(session)?;
            }
            Ok(())
        }

        DriftItem::Dns {
            interface_name,
            expected_preset,
            actual,
            optimization_id,
            ..
        } => {
            session.entries.push(JournalEntry::DnsChange {
                prior: actual.clone(),
                applied_preset: *expected_preset,
                optimization_id: optimization_id.clone(),
            });
            journal.save_atomic(session)?;

            backend.dns().set_dns(interface_name, *expected_preset)?;
            Ok(())
        }

        DriftItem::AppPreset {
            app_id,
            config_path,
            ..
        } => {
            let preset_id: AppPresetId = app_id.parse().map_err(CoreError::InvalidPlan)?;
            apply_app_preset(preset_id, config_path, session, backend, paths, journal)?;
            Ok(())
        }
    }
}

fn dns_matches_preset(actual: &DnsConfig, expected: DnsPreset) -> bool {
    match expected {
        DnsPreset::Dhcp => actual.is_dhcp && actual.servers.is_empty(),
        preset => {
            !actual.is_dhcp
                && actual.servers.len() == preset.ipv4_servers().len()
                && actual
                    .servers
                    .iter()
                    .zip(preset.ipv4_servers())
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
        }
    }
}
