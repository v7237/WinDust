use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use windust_catalog::AppEntry;

use crate::policies::{OptimizationAction, all_optimizations};
use crate::providers::github::{
    GITHUB_PROVIDER_NAME, PortableAppMeta, read_portable_meta, write_portable_meta,
};
use crate::providers::winget::WINGET_PROVIDER_NAME;
use crate::real_windows::{
    ensure_quoted_run_command, stream_and_verify, validate_download_url, validate_interface_name,
    validate_ipv4_address, validate_power_scheme_guid,
};
use crate::traits::{
    AppxOps, AppxPackageState, AutostartOps, DnsConfig, DnsOps, DnsPreset, DownloadedFile,
    Downloader, FileBackupOps, FileBackupOutcome, InstallProbe, InstalledArtifact,
    MAX_DOWNLOAD_BYTES, MaintenanceLogEvent, MaintenanceResult, MaintenanceRunner,
    MaintenanceTaskId, OptionalFeatureOps, OptionalFeatureOutcome, OptionalFeatureState,
    POWER_SCHEME_BALANCED_GUID, PackageProvider, PendingRebootStatus, PowerOps, RegHive, RegValue,
    RegistryKeySpec, RegistryOps, RestorePointOutcome, ScheduledTaskSpec, ServiceOps,
    ServiceStartType, ServiceState, SystemBackend, SystemInspector, TaskSchedulerOps, TaskState,
    UpgradeOutcome, WinOpsError, WindowsEdition, is_windust_owned_task,
};

/// Case-insensitive normalized key for virtual Registry storage and deterministic snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormalizedRegKey {
    pub hive: RegHive,
    pub path: String,
    pub name: String,
}

impl NormalizedRegKey {
    #[must_use]
    pub fn from_spec(spec: &RegistryKeySpec) -> Self {
        Self {
            hive: spec.hive,
            path: spec.path.to_ascii_lowercase(),
            name: spec.name.to_ascii_lowercase(),
        }
    }

    const fn hive_ord(hive: RegHive) -> u8 {
        match hive {
            RegHive::Hklm => 0,
            RegHive::Hkcu => 1,
        }
    }
}

impl Ord for NormalizedRegKey {
    fn cmp(&self, other: &Self) -> Ordering {
        Self::hive_ord(self.hive)
            .cmp(&Self::hive_ord(other.hive))
            .then_with(|| self.path.cmp(&other.path))
            .then_with(|| self.name.cmp(&other.name))
    }
}

impl PartialOrd for NormalizedRegKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Configurable download behavior for `MockSystemBackend`.
#[derive(Debug, Clone)]
pub enum MockDownloadBehavior {
    /// Serve exact bytes directly (SHA-256 and `max_bytes` are still strictly enforced).
    Bytes(Vec<u8>),
    /// Simulate an HTTP redirect hop to `target_url` before serving `bytes`
    /// (validates `target_url` against `is_allowed_download_url`).
    Redirect { target_url: String, bytes: Vec<u8> },
    /// Fail with a network/HTTP error before writing `dest`.
    NetworkError(String),
}

/// Deterministic fault injection rule for testing auto-rollback and error paths.
#[derive(Debug, Clone)]
pub enum MockFaultRule {
    /// Fail on the N-th (1-based) mutating operation across registry, services, autostart, or installs.
    FailOnMutationCount {
        target_count: usize,
        message: String,
    },
    /// Fail when writing a specific registry key.
    FailRegistryWrite {
        key: NormalizedRegKey,
        message: String,
    },
    /// Fail on a specific service mutation (`set_start_type`, `stop_service`, or `start_service`).
    FailServiceOp {
        service_name: String,
        message: String,
    },
    /// Fail when installing a specific application ID.
    FailPackageInstall { app_id: String, message: String },
    /// Fail when writing a specific autostart Run entry.
    FailAutostartWrite { value_name: String, message: String },
    /// Fail when toggling a specific scheduled task.
    FailTaskOp { task_path: String, message: String },
    /// Fail when removing a specific Appx package.
    FailAppxOp {
        package_name: String,
        message: String,
    },
    /// Fail when toggling a specific Windows Optional Feature.
    FailOptionalFeatureOp {
        feature_name: String,
        message: String,
    },
    /// Fail when upgrading a specific application ID.
    FailUpgrade { app_id: String, message: String },
    /// Fail when changing the active Windows power scheme.
    FailPowerOp { message: String },
    /// Fail when changing or restoring DNS configuration.
    FailDnsOp { message: String },
    /// Fail when backing up, writing, or restoring a preset config file.
    FailFileBackupOp { path: String, message: String },
}

#[derive(Debug, Clone)]
struct ArmedFault {
    rule: MockFaultRule,
    one_shot: bool,
    triggered: bool,
}

/// Complete comparable snapshot of the mock system's mutable state for round-trip assertions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockStateSnapshot {
    pub registry: BTreeMap<NormalizedRegKey, RegValue>,
    pub services: BTreeMap<String, ServiceState>,
    pub autostart: BTreeMap<String, String>,
    pub tasks: BTreeMap<String, TaskState>,
    pub appx_packages: BTreeMap<String, AppxPackageState>,
    pub optional_features: BTreeMap<String, OptionalFeatureState>,
    pub active_power_scheme: String,
    pub active_dns: DnsConfig,
    pub virtual_files: BTreeMap<String, Vec<u8>>,
    pub managed_apps: BTreeMap<String, InstalledArtifact>,
    pub preexisting_apps: BTreeSet<String>,
}

#[derive(Debug)]
struct MockState {
    registry: BTreeMap<NormalizedRegKey, RegValue>,
    services: BTreeMap<String, ServiceState>,
    autostart: BTreeMap<String, String>,
    downloads: BTreeMap<String, MockDownloadBehavior>,
    preexisting_apps: BTreeSet<String>,
    winget_already_present_apps: BTreeSet<String>,
    winget_up_to_date_apps: BTreeSet<String>,
    upgrade_file_locks: BTreeSet<String>,
    managed_apps: BTreeMap<String, InstalledArtifact>,
    /// Apps installed by WinDust whose managed binary was externally deleted (for `doctor` drift tests).
    missing_managed_binaries: BTreeSet<String>,
    /// Explicitly seeded virtual paths treated as existing by `SystemInspector::path_exists`.
    existing_paths: BTreeSet<String>,
    /// Explicitly removed virtual paths forced to report `false` by `SystemInspector::path_exists`.
    removed_paths: BTreeSet<String>,
    windows_build: u32,
    windows_display_version: String,
    windows_edition: WindowsEdition,
    is_elevated: bool,
    tasks: BTreeMap<String, TaskState>,
    windust_tasks: BTreeMap<String, ScheduledTaskSpec>,
    appx_packages: BTreeMap<String, AppxPackageState>,
    appx_store_to_pkg: BTreeMap<String, String>,
    appx_restore_calls: Vec<String>,
    appx_offline: bool,
    optional_features: BTreeMap<String, OptionalFeatureState>,
    maintenance_lines: HashMap<MaintenanceTaskId, Vec<String>>,
    active_power_scheme: String,
    power_scheme_duplicate_guid: Option<String>,
    is_on_battery_device: bool,
    active_dns: DnsConfig,
    virtual_files: BTreeMap<String, Vec<u8>>,
    free_disk_bytes: u64,
    pending_reboot: PendingRebootStatus,
    winget_available: bool,
    restore_point_outcome: Option<RestorePointOutcome>,
    restore_point_calls: Vec<String>,
    default_apps_opened_count: usize,
    install_calls: Vec<(String, String)>,
    uninstall_calls: Vec<String>,
    mutation_count: usize,
    faults: Vec<ArmedFault>,
}

fn normalize_virtual_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

impl Default for MockState {
    fn default() -> Self {
        let mut services = BTreeMap::new();
        services.insert(
            "wsearch".to_owned(),
            ServiceState {
                start_type: ServiceStartType::Automatic,
                running: true,
            },
        );
        services.insert(
            "diagtrack".to_owned(),
            ServiceState {
                start_type: ServiceStartType::Automatic,
                running: true,
            },
        );
        services.insert(
            "wersvc".to_owned(),
            ServiceState {
                start_type: ServiceStartType::Manual,
                running: false,
            },
        );
        services.insert(
            "mapsbroker".to_owned(),
            ServiceState {
                start_type: ServiceStartType::Automatic,
                running: false,
            },
        );
        services.insert(
            "sysmain".to_owned(),
            ServiceState {
                start_type: ServiceStartType::Automatic,
                running: true,
            },
        );
        services.insert(
            "fax".to_owned(),
            ServiceState {
                start_type: ServiceStartType::Manual,
                running: false,
            },
        );
        services.insert(
            "remoteregistry".to_owned(),
            ServiceState {
                start_type: ServiceStartType::Manual,
                running: false,
            },
        );

        let mut tasks = BTreeMap::new();
        let mut appx_packages = BTreeMap::new();
        let mut appx_store_to_pkg = BTreeMap::new();
        let mut optional_features = BTreeMap::new();

        for item in all_optimizations() {
            match &item.action {
                OptimizationAction::ScheduledTask { task_path, .. } => {
                    tasks.insert(
                        task_path.to_ascii_lowercase(),
                        TaskState {
                            exists: true,
                            enabled: true,
                        },
                    );
                }
                OptimizationAction::AppxDebloat {
                    package_name,
                    store_id,
                    ..
                } => {
                    let pkg_key = package_name.to_ascii_lowercase();
                    appx_packages.insert(
                        pkg_key.clone(),
                        AppxPackageState {
                            installed_for_user: true,
                            provisioned: true,
                            package_full_name: Some(format!("{package_name}_1.0.0.0_x64")),
                        },
                    );
                    appx_store_to_pkg.insert(store_id.to_ascii_lowercase(), pkg_key);
                }
                OptimizationAction::OptionalFeature { feature_names, .. } => {
                    for feature_name in *feature_names {
                        optional_features.insert(
                            feature_name.to_ascii_lowercase(),
                            OptionalFeatureState::Disabled,
                        );
                    }
                }
                OptimizationAction::Registry(_)
                | OptimizationAction::Service { .. }
                | OptimizationAction::WufbSecurityOnly { .. } => {}
            }
        }

        Self {
            registry: BTreeMap::new(),
            services,
            autostart: BTreeMap::new(),
            downloads: BTreeMap::new(),
            preexisting_apps: BTreeSet::new(),
            winget_already_present_apps: BTreeSet::new(),
            winget_up_to_date_apps: BTreeSet::new(),
            upgrade_file_locks: BTreeSet::new(),
            managed_apps: BTreeMap::new(),
            missing_managed_binaries: BTreeSet::new(),
            existing_paths: BTreeSet::new(),
            removed_paths: BTreeSet::new(),
            windows_build: 22631,
            windows_display_version: "25H2".to_owned(),
            windows_edition: WindowsEdition::Pro,
            is_elevated: true,
            tasks,
            windust_tasks: BTreeMap::new(),
            appx_packages,
            appx_store_to_pkg,
            appx_restore_calls: Vec::new(),
            appx_offline: false,
            optional_features,
            maintenance_lines: HashMap::new(),
            active_power_scheme: POWER_SCHEME_BALANCED_GUID.to_owned(),
            power_scheme_duplicate_guid: None,
            is_on_battery_device: false,
            active_dns: DnsConfig::dhcp("Ethernet"),
            virtual_files: BTreeMap::new(),
            free_disk_bytes: 50 * 1024 * 1024 * 1024,
            pending_reboot: PendingRebootStatus::none(),
            winget_available: true,
            restore_point_outcome: None,
            restore_point_calls: Vec::new(),
            default_apps_opened_count: 0,
            install_calls: Vec::new(),
            uninstall_calls: Vec::new(),
            mutation_count: 0,
            faults: Vec::new(),
        }
    }
}

impl MockState {
    fn check_mutation_fault<F>(&mut self, matcher: F) -> Result<(), WinOpsError>
    where
        F: Fn(&MockFaultRule, usize) -> Option<String>,
    {
        self.mutation_count += 1;
        let current = self.mutation_count;

        for armed in &mut self.faults {
            if armed.one_shot && armed.triggered {
                continue;
            }
            if let Some(msg) = matcher(&armed.rule, current) {
                armed.triggered = true;
                return Err(WinOpsError::Other(msg));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct MockRegistry {
    state: Arc<Mutex<MockState>>,
}

impl RegistryOps for MockRegistry {
    fn read_value(&self, key: &RegistryKeySpec) -> Result<Option<RegValue>, WinOpsError> {
        let guard = self.state.lock().expect("mock state poisoned");
        Ok(guard
            .registry
            .get(&NormalizedRegKey::from_spec(key))
            .cloned())
    }

    fn write_value(&self, key: &RegistryKeySpec, value: &RegValue) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        let norm = NormalizedRegKey::from_spec(key);
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailRegistryWrite {
                key: fault_key,
                message,
            } if *fault_key == norm => Some(message.clone()),
            _ => None,
        })?;
        guard.registry.insert(norm, value.clone());
        Ok(())
    }

    fn delete_value(&self, key: &RegistryKeySpec) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.registry.remove(&NormalizedRegKey::from_spec(key));
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct MockServices {
    state: Arc<Mutex<MockState>>,
}

impl ServiceOps for MockServices {
    fn query_service(&self, service_name: &str) -> Result<ServiceState, WinOpsError> {
        let guard = self.state.lock().expect("mock state poisoned");
        guard
            .services
            .get(&service_name.to_ascii_lowercase())
            .copied()
            .ok_or_else(|| WinOpsError::ServiceNotFound(service_name.to_owned()))
    }

    fn set_start_type(
        &self,
        service_name: &str,
        start_type: ServiceStartType,
    ) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        let key = service_name.to_ascii_lowercase();
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailServiceOp {
                service_name: target,
                message,
            } if target.eq_ignore_ascii_case(service_name) => Some(message.clone()),
            _ => None,
        })?;
        let svc = guard
            .services
            .get_mut(&key)
            .ok_or_else(|| WinOpsError::ServiceNotFound(service_name.to_owned()))?;
        svc.start_type = start_type;
        Ok(())
    }

    fn stop_service(&self, service_name: &str) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        let key = service_name.to_ascii_lowercase();
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailServiceOp {
                service_name: target,
                message,
            } if target.eq_ignore_ascii_case(service_name) => Some(message.clone()),
            _ => None,
        })?;
        let svc = guard
            .services
            .get_mut(&key)
            .ok_or_else(|| WinOpsError::ServiceNotFound(service_name.to_owned()))?;
        svc.running = false;
        Ok(())
    }

    fn start_service(&self, service_name: &str) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        let key = service_name.to_ascii_lowercase();
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailServiceOp {
                service_name: target,
                message,
            } if target.eq_ignore_ascii_case(service_name) => Some(message.clone()),
            _ => None,
        })?;
        let svc = guard
            .services
            .get_mut(&key)
            .ok_or_else(|| WinOpsError::ServiceNotFound(service_name.to_owned()))?;
        svc.running = true;
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct MockAutostart {
    state: Arc<Mutex<MockState>>,
}

impl AutostartOps for MockAutostart {
    fn read_run_entry(&self, value_name: &str) -> Result<Option<String>, WinOpsError> {
        let guard = self.state.lock().expect("mock state poisoned");
        Ok(guard
            .autostart
            .get(&value_name.to_ascii_lowercase())
            .cloned())
    }

    fn write_run_entry(&self, value_name: &str, command_line: &str) -> Result<(), WinOpsError> {
        let quoted = ensure_quoted_run_command(command_line)?;
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailAutostartWrite {
                value_name: target,
                message,
            } if target.eq_ignore_ascii_case(value_name) => Some(message.clone()),
            _ => None,
        })?;
        guard
            .autostart
            .insert(value_name.to_ascii_lowercase(), quoted);
        Ok(())
    }

    fn write_raw_run_entry(
        &self,
        value_name: &str,
        raw_command_line: &str,
    ) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard
            .autostart
            .insert(value_name.to_ascii_lowercase(), raw_command_line.to_owned());
        Ok(())
    }

    fn delete_run_entry(&self, value_name: &str) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.autostart.remove(&value_name.to_ascii_lowercase());
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct MockDownloader {
    state: Arc<Mutex<MockState>>,
}

impl Downloader for MockDownloader {
    fn download_and_verify(
        &self,
        url: &str,
        dest: &Path,
        expected_sha256: &str,
        max_bytes: u64,
    ) -> Result<DownloadedFile, WinOpsError> {
        validate_download_url(url)?;

        let behavior = {
            let guard = self.state.lock().expect("mock state poisoned");
            guard.downloads.get(url).cloned()
        };

        let bytes = match behavior {
            Some(MockDownloadBehavior::Bytes(b)) => b,
            Some(MockDownloadBehavior::Redirect { target_url, bytes }) => {
                validate_download_url(&target_url)?;
                bytes
            }
            Some(MockDownloadBehavior::NetworkError(msg)) => {
                return Err(WinOpsError::DownloadRejected {
                    url: url.to_owned(),
                    reason: msg,
                });
            }
            None => {
                return Err(WinOpsError::DownloadRejected {
                    url: url.to_owned(),
                    reason: "URL not registered in MockSystemBackend".to_owned(),
                });
            }
        };

        stream_and_verify(
            Cursor::new(bytes),
            url,
            dest,
            expected_sha256,
            max_bytes.min(MAX_DOWNLOAD_BYTES),
        )
    }
}

#[derive(Debug, Clone)]
struct MockInspector {
    state: Arc<Mutex<MockState>>,
}

impl SystemInspector for MockInspector {
    fn windows_build(&self) -> Result<u32, WinOpsError> {
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .windows_build)
    }

    fn windows_display_version(&self) -> Result<String, WinOpsError> {
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .windows_display_version
            .clone())
    }

    fn windows_edition(&self) -> Result<WindowsEdition, WinOpsError> {
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .windows_edition
            .clone())
    }

    fn is_elevated(&self) -> Result<bool, WinOpsError> {
        Ok(self.state.lock().expect("mock state poisoned").is_elevated)
    }

    fn free_disk_bytes(&self, _path: &Path) -> Result<u64, WinOpsError> {
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .free_disk_bytes)
    }

    fn has_pending_reboot(&self) -> Result<PendingRebootStatus, WinOpsError> {
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .pending_reboot
            .clone())
    }

    fn winget_available(&self) -> bool {
        self.state
            .lock()
            .expect("mock state poisoned")
            .winget_available
    }

    fn path_exists(&self, path: &Path) -> bool {
        let norm = normalize_virtual_path(path);
        let guard = self.state.lock().expect("mock state poisoned");
        if guard.removed_paths.contains(&norm) {
            return false;
        }
        if guard.existing_paths.contains(&norm) {
            return true;
        }
        for (app_id, artifact) in &guard.managed_apps {
            if guard.missing_managed_binaries.contains(app_id) {
                continue;
            }
            if artifact
                .executable_path
                .as_ref()
                .is_some_and(|p| normalize_virtual_path(p) == norm)
            {
                return true;
            }
            if artifact
                .install_dir
                .as_ref()
                .is_some_and(|p| normalize_virtual_path(p) == norm)
            {
                return true;
            }
        }
        drop(guard);
        path.exists()
    }

    fn create_restore_point(&self, description: &str) -> RestorePointOutcome {
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.restore_point_calls.push(description.to_owned());
        guard
            .restore_point_outcome
            .clone()
            .unwrap_or_else(|| RestorePointOutcome::Created {
                description: description.to_owned(),
            })
    }

    fn open_default_apps_settings(&self) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.default_apps_opened_count += 1;
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct MockWinGetProvider {
    state: Arc<Mutex<MockState>>,
}

impl PackageProvider for MockWinGetProvider {
    fn name(&self) -> &'static str {
        WINGET_PROVIDER_NAME
    }

    fn supports_app(&self, app: &AppEntry) -> bool {
        app.winget.is_some()
    }

    fn is_available(&self) -> bool {
        self.state
            .lock()
            .expect("mock state poisoned")
            .winget_available
    }

    fn probe(&self, app: &AppEntry, _apps_root: &Path) -> Result<InstallProbe, WinOpsError> {
        let guard = self.state.lock().expect("mock state poisoned");
        if guard.preexisting_apps.contains(&app.id) {
            return Ok(InstallProbe::Preexisting {
                executable_path: None,
            });
        }
        if let Some(artifact) = guard.managed_apps.get(&app.id)
            && artifact.provider == WINGET_PROVIDER_NAME
        {
            return Ok(InstallProbe::Preexisting {
                executable_path: artifact.executable_path.clone(),
            });
        }
        Ok(InstallProbe::NotInstalled)
    }

    fn install(
        &self,
        app: &AppEntry,
        _apps_root: &Path,
        _staged_artifact: Option<&DownloadedFile>,
    ) -> Result<InstalledArtifact, WinOpsError> {
        let Some(winget) = app.winget.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' has no winget source",
                app.id
            )));
        };

        let mut guard = self.state.lock().expect("mock state poisoned");
        if !guard.winget_available {
            return Err(WinOpsError::ProviderUnavailable(
                WINGET_PROVIDER_NAME.to_owned(),
            ));
        }

        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailPackageInstall { app_id, message } if app_id == &app.id => {
                Some(message.clone())
            }
            _ => None,
        })?;

        guard
            .install_calls
            .push((WINGET_PROVIDER_NAME.to_owned(), app.id.clone()));

        let already_present = guard.winget_already_present_apps.contains(&app.id)
            || guard.preexisting_apps.contains(&app.id);

        let artifact = InstalledArtifact {
            provider: WINGET_PROVIDER_NAME.to_owned(),
            winget_id: Some(winget.id.clone()),
            install_dir: None,
            executable_path: None,
            already_present_at_install_time: already_present,
        };

        if !already_present {
            guard.managed_apps.insert(app.id.clone(), artifact.clone());
        }

        Ok(artifact)
    }

    fn uninstall(&self, app: &AppEntry, artifact: &InstalledArtifact) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.uninstall_calls.push(app.id.clone());
        if artifact.already_present_at_install_time || guard.preexisting_apps.contains(&app.id) {
            return Ok(());
        }
        guard.managed_apps.remove(&app.id);
        Ok(())
    }

    fn upgrade(
        &self,
        app: &AppEntry,
        _apps_root: &Path,
        _staged_artifact: Option<&DownloadedFile>,
    ) -> Result<UpgradeOutcome, WinOpsError> {
        let Some(winget) = app.winget.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' has no winget source",
                app.id
            )));
        };

        let mut guard = self.state.lock().expect("mock state poisoned");
        if !guard.winget_available {
            return Err(WinOpsError::ProviderUnavailable(
                WINGET_PROVIDER_NAME.to_owned(),
            ));
        }

        if guard.upgrade_file_locks.contains(&app.id) {
            return Err(WinOpsError::FileLocked(format!(
                "cannot upgrade '{}': application is currently running; please close the running application and retry",
                app.id
            )));
        }

        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailUpgrade { app_id, message } if app_id == &app.id => {
                Some(message.clone())
            }
            _ => None,
        })?;

        if guard.winget_up_to_date_apps.contains(&app.id) {
            return Ok(UpgradeOutcome::AlreadyUpToDate);
        }

        let artifact = InstalledArtifact {
            provider: WINGET_PROVIDER_NAME.to_owned(),
            winget_id: Some(winget.id.clone()),
            install_dir: None,
            executable_path: None,
            already_present_at_install_time: false,
        };
        guard.managed_apps.insert(app.id.clone(), artifact.clone());

        Ok(UpgradeOutcome::Upgraded {
            previous_version: None,
            new_version: None,
            artifact,
        })
    }
}

#[derive(Debug, Clone)]
struct MockGitHubProvider {
    state: Arc<Mutex<MockState>>,
}

impl PackageProvider for MockGitHubProvider {
    fn name(&self) -> &'static str {
        GITHUB_PROVIDER_NAME
    }

    fn supports_app(&self, app: &AppEntry) -> bool {
        app.github_release.is_some()
    }

    fn is_available(&self) -> bool {
        true
    }

    fn probe(&self, app: &AppEntry, _apps_root: &Path) -> Result<InstallProbe, WinOpsError> {
        let guard = self.state.lock().expect("mock state poisoned");
        if guard.preexisting_apps.contains(&app.id) {
            return Ok(InstallProbe::Preexisting {
                executable_path: None,
            });
        }
        if guard.missing_managed_binaries.contains(&app.id) {
            return Ok(InstallProbe::NotInstalled);
        }
        if let Some(artifact) = guard.managed_apps.get(&app.id)
            && artifact.provider == GITHUB_PROVIDER_NAME
            && let (Some(install_dir), Some(executable_path)) =
                (&artifact.install_dir, &artifact.executable_path)
        {
            return Ok(InstallProbe::ManagedByWinDust {
                install_dir: install_dir.clone(),
                executable_path: executable_path.clone(),
            });
        }
        Ok(InstallProbe::NotInstalled)
    }

    fn install(
        &self,
        app: &AppEntry,
        apps_root: &Path,
        staged_artifact: Option<&DownloadedFile>,
    ) -> Result<InstalledArtifact, WinOpsError> {
        let Some(gh) = app.github_release.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' has no github_release source",
                app.id
            )));
        };

        let staged = staged_artifact.ok_or_else(|| {
            WinOpsError::Other(format!(
                "missing staged artifact for github_release app '{}'",
                app.id
            ))
        })?;

        if !staged.sha256.eq_ignore_ascii_case(&gh.sha256) {
            return Err(WinOpsError::Sha256Mismatch {
                expected: gh.sha256.to_ascii_lowercase(),
                actual: staged.sha256.to_ascii_lowercase(),
            });
        }

        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailPackageInstall { app_id, message } if app_id == &app.id => {
                Some(message.clone())
            }
            _ => None,
        })?;

        guard
            .install_calls
            .push((GITHUB_PROVIDER_NAME.to_owned(), app.id.clone()));

        let install_dir = apps_root.join(&app.id);
        let executable_path = install_dir.join(&gh.executable);

        // Best-effort create a stub file and `.windust-meta.json` in temp `apps_root`.
        if let Some(parent) = executable_path.parent() {
            let _ = fs::create_dir_all(parent);
            let _ = fs::write(&executable_path, b"mock-portable-binary");
            let _ = write_portable_meta(
                &install_dir,
                &PortableAppMeta {
                    app_id: app.id.clone(),
                    tag: gh.tag.clone(),
                    sha256: gh.sha256.to_ascii_lowercase(),
                },
            );
        }

        let norm_exe = normalize_virtual_path(&executable_path);
        let artifact = InstalledArtifact {
            provider: GITHUB_PROVIDER_NAME.to_owned(),
            winget_id: None,
            install_dir: Some(install_dir),
            executable_path: Some(executable_path),
            already_present_at_install_time: false,
        };

        guard.removed_paths.remove(&norm_exe);
        guard.missing_managed_binaries.remove(&app.id);
        guard.managed_apps.insert(app.id.clone(), artifact.clone());
        Ok(artifact)
    }

    fn uninstall(&self, app: &AppEntry, artifact: &InstalledArtifact) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.uninstall_calls.push(app.id.clone());
        if artifact.already_present_at_install_time || guard.preexisting_apps.contains(&app.id) {
            return Ok(());
        }
        if let Some(dir) = &artifact.install_dir
            && dir.exists()
        {
            let _ = fs::remove_dir_all(dir);
        }
        guard.managed_apps.remove(&app.id);
        guard.missing_managed_binaries.remove(&app.id);
        Ok(())
    }

    fn upgrade(
        &self,
        app: &AppEntry,
        apps_root: &Path,
        staged_artifact: Option<&DownloadedFile>,
    ) -> Result<UpgradeOutcome, WinOpsError> {
        let Some(gh) = app.github_release.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' has no github_release source",
                app.id
            )));
        };

        let staged = staged_artifact.ok_or_else(|| {
            WinOpsError::Other(format!(
                "missing staged artifact for github_release upgrade '{}'",
                app.id
            ))
        })?;

        let expected_sha = gh.sha256.to_ascii_lowercase();
        if !staged.sha256.eq_ignore_ascii_case(&expected_sha) {
            return Err(WinOpsError::Sha256Mismatch {
                expected: expected_sha,
                actual: staged.sha256.to_ascii_lowercase(),
            });
        }

        let mut guard = self.state.lock().expect("mock state poisoned");
        if guard.upgrade_file_locks.contains(&app.id) {
            return Err(WinOpsError::FileLocked(format!(
                "cannot replace '{}': executable is currently in use; please close the running application and retry",
                app.id
            )));
        }

        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailUpgrade { app_id, message } if app_id == &app.id => {
                Some(message.clone())
            }
            _ => None,
        })?;

        let install_dir = apps_root.join(&app.id);
        let executable_path = install_dir.join(&gh.executable);
        let existing_meta = read_portable_meta(&install_dir).ok().flatten();
        if let Some(meta) = existing_meta.as_ref()
            && meta.sha256.eq_ignore_ascii_case(&expected_sha)
            && meta.tag == gh.tag
        {
            return Ok(UpgradeOutcome::AlreadyUpToDate);
        }
        let previous_version = existing_meta.map(|m| m.tag);

        if let Some(parent) = executable_path.parent() {
            let _ = fs::create_dir_all(parent);
            let _ = fs::write(&executable_path, format!("mock-portable-{}", gh.tag));
            let _ = write_portable_meta(
                &install_dir,
                &PortableAppMeta {
                    app_id: app.id.clone(),
                    tag: gh.tag.clone(),
                    sha256: expected_sha,
                },
            );
        }

        let norm_exe = normalize_virtual_path(&executable_path);
        let artifact = InstalledArtifact {
            provider: GITHUB_PROVIDER_NAME.to_owned(),
            winget_id: None,
            install_dir: Some(install_dir),
            executable_path: Some(executable_path),
            already_present_at_install_time: false,
        };

        guard.removed_paths.remove(&norm_exe);
        guard.missing_managed_binaries.remove(&app.id);
        guard.managed_apps.insert(app.id.clone(), artifact.clone());

        Ok(UpgradeOutcome::Upgraded {
            previous_version,
            new_version: Some(gh.tag.clone()),
            artifact,
        })
    }
}

#[derive(Debug, Clone)]
struct MockTasks {
    state: Arc<Mutex<MockState>>,
}

impl TaskSchedulerOps for MockTasks {
    fn query_task(&self, task_path: &str) -> Result<TaskState, WinOpsError> {
        let key = task_path.to_ascii_lowercase();
        let guard = self.state.lock().expect("mock state poisoned");
        Ok(guard
            .tasks
            .get(&key)
            .copied()
            .unwrap_or_else(TaskState::not_present))
    }

    fn set_task_enabled(&self, task_path: &str, enabled: bool) -> Result<(), WinOpsError> {
        let key = task_path.to_ascii_lowercase();
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailTaskOp {
                task_path: target,
                message,
            } if target.eq_ignore_ascii_case(task_path) => Some(message.clone()),
            _ => None,
        })?;
        let entry = guard.tasks.get_mut(&key).ok_or_else(|| {
            WinOpsError::ScheduledTask(format!("scheduled task '{task_path}' not found"))
        })?;
        entry.enabled = enabled;
        Ok(())
    }

    fn create_or_update_windust_task(&self, spec: &ScheduledTaskSpec) -> Result<(), WinOpsError> {
        if !is_windust_owned_task(&spec.task_path) {
            return Err(WinOpsError::TaskNamespaceViolation(spec.task_path.clone()));
        }
        let key = spec.task_path.to_ascii_lowercase();
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.windust_tasks.insert(key.clone(), spec.clone());
        guard.tasks.insert(
            key,
            TaskState {
                exists: true,
                enabled: true,
            },
        );
        Ok(())
    }

    fn delete_windust_task(&self, task_path: &str) -> Result<(), WinOpsError> {
        if !is_windust_owned_task(task_path) {
            return Err(WinOpsError::TaskNamespaceViolation(task_path.to_owned()));
        }
        let key = task_path.to_ascii_lowercase();
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.windust_tasks.remove(&key);
        guard.tasks.remove(&key);
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct MockAppx {
    state: Arc<Mutex<MockState>>,
}

impl AppxOps for MockAppx {
    fn query_appx(&self, package_name: &str) -> Result<AppxPackageState, WinOpsError> {
        let key = package_name.to_ascii_lowercase();
        let guard = self.state.lock().expect("mock state poisoned");
        Ok(guard
            .appx_packages
            .get(&key)
            .cloned()
            .unwrap_or_else(AppxPackageState::absent))
    }

    fn remove_appx(&self, package_name: &str, remove_provisioned: bool) -> Result<(), WinOpsError> {
        let key = package_name.to_ascii_lowercase();
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailAppxOp {
                package_name: target,
                message,
            } if target.eq_ignore_ascii_case(package_name) => Some(message.clone()),
            _ => None,
        })?;
        if let Some(pkg) = guard.appx_packages.get_mut(&key) {
            pkg.installed_for_user = false;
            if remove_provisioned {
                pkg.provisioned = false;
            }
        }
        Ok(())
    }

    fn restore_appx_online(&self, store_id: &str) -> Result<(), WinOpsError> {
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.appx_restore_calls.push(store_id.to_owned());
        if guard.appx_offline {
            return Err(WinOpsError::Appx(format!(
                "cannot restore Microsoft Store package '{store_id}' while offline"
            )));
        }
        let store_key = store_id.to_ascii_lowercase();
        let pkg_key = guard
            .appx_store_to_pkg
            .get(&store_key)
            .cloned()
            .unwrap_or(store_key);
        guard.appx_packages.insert(
            pkg_key,
            AppxPackageState {
                installed_for_user: true,
                provisioned: false,
                package_full_name: Some(format!("restored:{store_id}")),
            },
        );
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct MockOptionalFeatures {
    state: Arc<Mutex<MockState>>,
}

impl OptionalFeatureOps for MockOptionalFeatures {
    fn query_feature(&self, feature_name: &str) -> Result<OptionalFeatureState, WinOpsError> {
        let key = feature_name.to_ascii_lowercase();
        let guard = self.state.lock().expect("mock state poisoned");
        Ok(guard
            .optional_features
            .get(&key)
            .copied()
            .unwrap_or(OptionalFeatureState::Disabled))
    }

    fn set_feature_enabled(
        &self,
        feature_name: &str,
        enabled: bool,
    ) -> Result<OptionalFeatureOutcome, WinOpsError> {
        let key = feature_name.to_ascii_lowercase();
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailOptionalFeatureOp {
                feature_name: target,
                message,
            } if target.eq_ignore_ascii_case(feature_name) => Some(message.clone()),
            _ => None,
        })?;
        let prev = guard
            .optional_features
            .get(&key)
            .copied()
            .unwrap_or(OptionalFeatureState::Disabled);
        let desired = if enabled {
            OptionalFeatureState::Enabled
        } else {
            OptionalFeatureState::Disabled
        };
        let changed = prev != desired;
        guard.optional_features.insert(key, desired);
        Ok(OptionalFeatureOutcome {
            changed,
            reboot_required: changed,
        })
    }
}

#[derive(Debug, Clone)]
struct MockMaintenance {
    state: Arc<Mutex<MockState>>,
}

impl MaintenanceRunner for MockMaintenance {
    fn run_maintenance(
        &self,
        task: MaintenanceTaskId,
        cancel: &AtomicBool,
        on_log: &mut dyn FnMut(MaintenanceLogEvent),
    ) -> Result<MaintenanceResult, WinOpsError> {
        let lines = {
            let guard = self.state.lock().expect("mock state poisoned");
            guard.maintenance_lines.get(&task).cloned()
        }
        .unwrap_or_else(|| {
            vec![
                format!("Starting {}", task.title()),
                format!("Completed {}", task.title()),
            ]
        });

        for line in lines {
            if cancel.load(AtomicOrdering::Relaxed) {
                return Err(WinOpsError::Maintenance(format!(
                    "{} cancelled",
                    task.title()
                )));
            }
            on_log(MaintenanceLogEvent {
                task,
                line,
                is_stderr: false,
            });
        }

        if cancel.load(AtomicOrdering::Relaxed) {
            return Err(WinOpsError::Maintenance(format!(
                "{} cancelled",
                task.title()
            )));
        }

        Ok(MaintenanceResult {
            task,
            succeeded: true,
            exit_code: Some(0),
            reboot_recommended: task.reboot_recommended(),
            summary: format!("{} completed successfully", task.title()),
        })
    }
}

#[derive(Debug, Clone)]
struct MockPower {
    state: Arc<Mutex<MockState>>,
}

impl PowerOps for MockPower {
    fn active_power_scheme(&self) -> Result<String, WinOpsError> {
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .active_power_scheme
            .clone())
    }

    fn set_power_scheme(&self, guid: &str) -> Result<(), WinOpsError> {
        let canonical = validate_power_scheme_guid(guid)?;
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailPowerOp { message } => Some(message.clone()),
            _ => None,
        })?;
        if canonical == crate::traits::POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID
            && let Some(dup) = guard.power_scheme_duplicate_guid.clone()
        {
            guard.active_power_scheme = dup;
        } else {
            guard.active_power_scheme = canonical;
        }
        Ok(())
    }

    fn is_on_battery_device(&self) -> Result<bool, WinOpsError> {
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .is_on_battery_device)
    }
}

#[derive(Debug, Clone)]
struct MockDns {
    state: Arc<Mutex<MockState>>,
}

impl DnsOps for MockDns {
    fn query_active_dns(&self) -> Result<DnsConfig, WinOpsError> {
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .active_dns
            .clone())
    }

    fn set_dns(&self, interface: &str, preset: DnsPreset) -> Result<(), WinOpsError> {
        let iface = validate_interface_name(interface)?;
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailDnsOp { message } => Some(message.clone()),
            _ => None,
        })?;
        guard.active_dns = match preset {
            DnsPreset::Dhcp => DnsConfig::dhcp(iface),
            other => DnsConfig::static_servers(
                iface,
                other
                    .ipv4_servers()
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            ),
        };
        Ok(())
    }

    fn restore_dns(&self, prior: &DnsConfig) -> Result<(), WinOpsError> {
        let iface = validate_interface_name(&prior.interface_name)?;
        let validated_servers = if prior.is_dhcp {
            Vec::new()
        } else {
            prior
                .servers
                .iter()
                .map(|s| validate_ipv4_address(s))
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailDnsOp { message } => Some(message.clone()),
            _ => None,
        })?;
        guard.active_dns = if prior.is_dhcp {
            DnsConfig::dhcp(iface)
        } else {
            DnsConfig::static_servers(iface, validated_servers)
        };
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct MockFileBackup {
    state: Arc<Mutex<MockState>>,
}

impl FileBackupOps for MockFileBackup {
    fn file_exists(&self, path: &Path) -> Result<bool, WinOpsError> {
        let key = normalize_virtual_path(path);
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .virtual_files
            .contains_key(&key))
    }

    fn read_file_bytes(&self, path: &Path) -> Result<Option<Vec<u8>>, WinOpsError> {
        let key = normalize_virtual_path(path);
        Ok(self
            .state
            .lock()
            .expect("mock state poisoned")
            .virtual_files
            .get(&key)
            .cloned())
    }

    fn backup_file(
        &self,
        target_path: &Path,
        backup_path: &Path,
    ) -> Result<FileBackupOutcome, WinOpsError> {
        let target_key = normalize_virtual_path(target_path);
        let backup_key = normalize_virtual_path(backup_path);
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailFileBackupOp { path, message }
                if normalize_virtual_path(Path::new(path)) == target_key
                    || normalize_virtual_path(Path::new(path)) == backup_key =>
            {
                Some(message.clone())
            }
            _ => None,
        })?;
        let existing = guard.virtual_files.get(&target_key).cloned();
        match existing {
            Some(bytes) => {
                guard.virtual_files.insert(backup_key, bytes);
                Ok(FileBackupOutcome {
                    existed_before: true,
                    backup_path: Some(backup_path.to_path_buf()),
                })
            }
            None => Ok(FileBackupOutcome {
                existed_before: false,
                backup_path: None,
            }),
        }
    }

    fn write_file_bytes(&self, target_path: &Path, contents: &[u8]) -> Result<(), WinOpsError> {
        let target_key = normalize_virtual_path(target_path);
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailFileBackupOp { path, message }
                if normalize_virtual_path(Path::new(path)) == target_key =>
            {
                Some(message.clone())
            }
            _ => None,
        })?;
        guard.virtual_files.insert(target_key, contents.to_vec());
        Ok(())
    }

    fn restore_file(
        &self,
        target_path: &Path,
        backup_path: Option<&Path>,
        existed_before: bool,
    ) -> Result<(), WinOpsError> {
        let target_key = normalize_virtual_path(target_path);
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.check_mutation_fault(|rule, count| match rule {
            MockFaultRule::FailOnMutationCount {
                target_count,
                message,
            } if *target_count == count => Some(message.clone()),
            MockFaultRule::FailFileBackupOp { path, message }
                if normalize_virtual_path(Path::new(path)) == target_key =>
            {
                Some(message.clone())
            }
            _ => None,
        })?;
        if existed_before {
            let src = backup_path.ok_or_else(|| {
                WinOpsError::FileBackup(format!(
                    "missing backup_path for preexisting file '{}'",
                    target_path.display()
                ))
            })?;
            let src_key = normalize_virtual_path(src);
            let bytes = guard.virtual_files.get(&src_key).cloned().ok_or_else(|| {
                WinOpsError::FileBackup(format!(
                    "backup file '{}' not found in mock store",
                    src.display()
                ))
            })?;
            guard.virtual_files.insert(target_key, bytes);
        } else {
            guard.virtual_files.remove(&target_key);
        }
        Ok(())
    }
}

/// Complete thread-safe in-memory `SystemBackend` for deterministic unit and integration tests.
///
/// Guarantees zero mutations to the host Windows Registry, SCM, WinGet, or user profile.
#[derive(Debug, Clone)]
pub struct MockSystemBackend {
    state: Arc<Mutex<MockState>>,
    registry: MockRegistry,
    services: MockServices,
    autostart: MockAutostart,
    tasks: MockTasks,
    appx: MockAppx,
    optional_features: MockOptionalFeatures,
    maintenance: MockMaintenance,
    power: MockPower,
    dns: MockDns,
    file_backup: MockFileBackup,
    downloader: MockDownloader,
    inspector: MockInspector,
    winget: MockWinGetProvider,
    github: MockGitHubProvider,
}

impl Default for MockSystemBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MockSystemBackend {
    /// Creates a new `MockSystemBackend` initialized to a healthy elevated Windows 11 23H2 host
    /// with `WSearch` running (`Automatic`), WinGet available, 50 GiB free disk, and no pending reboot.
    #[must_use]
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(MockState::default()));
        Self {
            registry: MockRegistry {
                state: Arc::clone(&state),
            },
            services: MockServices {
                state: Arc::clone(&state),
            },
            autostart: MockAutostart {
                state: Arc::clone(&state),
            },
            tasks: MockTasks {
                state: Arc::clone(&state),
            },
            appx: MockAppx {
                state: Arc::clone(&state),
            },
            optional_features: MockOptionalFeatures {
                state: Arc::clone(&state),
            },
            maintenance: MockMaintenance {
                state: Arc::clone(&state),
            },
            power: MockPower {
                state: Arc::clone(&state),
            },
            dns: MockDns {
                state: Arc::clone(&state),
            },
            file_backup: MockFileBackup {
                state: Arc::clone(&state),
            },
            downloader: MockDownloader {
                state: Arc::clone(&state),
            },
            inspector: MockInspector {
                state: Arc::clone(&state),
            },
            winget: MockWinGetProvider {
                state: Arc::clone(&state),
            },
            github: MockGitHubProvider {
                state: Arc::clone(&state),
            },
            state,
        }
    }

    // ---- Inspector configuration ----

    pub fn set_windows_build(&self, build: u32) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .windows_build = build;
    }

    pub fn set_windows_display_version(&self, version: impl Into<String>) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .windows_display_version = version.into();
    }

    pub fn set_windows_edition(&self, edition: WindowsEdition) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .windows_edition = edition;
    }

    pub fn set_elevated(&self, elevated: bool) {
        self.state.lock().expect("mock state poisoned").is_elevated = elevated;
    }

    pub fn set_free_disk_bytes(&self, bytes: u64) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .free_disk_bytes = bytes;
    }

    pub fn set_pending_reboot(&self, pending: bool, reasons: Vec<String>) {
        let blocking = if pending {
            if reasons.is_empty() {
                vec!["Pending Windows Update reboot".to_owned()]
            } else {
                reasons
            }
        } else {
            Vec::new()
        };
        self.state
            .lock()
            .expect("mock state poisoned")
            .pending_reboot = PendingRebootStatus::from_split(blocking, Vec::new());
    }

    /// Configures blocking (CBS / Windows Update) and warning-only (`PendingFileRenameOperations`)
    /// pending-reboot indicators independently.
    pub fn set_pending_reboot_split(
        &self,
        blocking_reasons: Vec<String>,
        warning_reasons: Vec<String>,
    ) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .pending_reboot = PendingRebootStatus::from_split(blocking_reasons, warning_reasons);
    }

    /// Configures `PendingFileRenameOperations` warning-only reasons while preserving any
    /// existing blocking CBS / Windows Update reboot reasons.
    pub fn set_pending_file_rename_operations(&self, warning_reasons: Vec<String>) {
        let mut guard = self.state.lock().expect("mock state poisoned");
        let blocking = guard.pending_reboot.blocking_reasons.clone();
        guard.pending_reboot = PendingRebootStatus::from_split(blocking, warning_reasons);
    }

    /// Marks a virtual path as existing for `SystemInspector::path_exists`.
    pub fn seed_existing_path(&self, path: &Path) {
        let norm = normalize_virtual_path(path);
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.removed_paths.remove(&norm);
        guard.existing_paths.insert(norm);
    }

    /// Marks a path as missing for `SystemInspector::path_exists` (overriding any disk file).
    pub fn remove_existing_path(&self, path: &Path) {
        let norm = normalize_virtual_path(path);
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.existing_paths.remove(&norm);
        guard.removed_paths.insert(norm);
    }

    pub fn set_winget_available(&self, available: bool) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .winget_available = available;
    }

    pub fn set_restore_point_outcome(&self, outcome: RestorePointOutcome) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .restore_point_outcome = Some(outcome);
    }

    // ---- State seeding & drift simulation helpers ----

    pub fn seed_registry(&self, key: &RegistryKeySpec, value: RegValue) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .registry
            .insert(NormalizedRegKey::from_spec(key), value);
    }

    pub fn remove_registry_directly(&self, key: &RegistryKeySpec) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .registry
            .remove(&NormalizedRegKey::from_spec(key));
    }

    pub fn set_service_state(&self, service_name: &str, state: ServiceState) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .services
            .insert(service_name.to_ascii_lowercase(), state);
    }

    /// Removes a service from the mock SCM so `query_service` returns `WinOpsError::ServiceNotFound`.
    pub fn remove_service(&self, service_name: &str) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .services
            .remove(&service_name.to_ascii_lowercase());
    }

    pub fn seed_autostart(&self, value_name: &str, command_line: &str) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .autostart
            .insert(value_name.to_ascii_lowercase(), command_line.to_owned());
    }

    pub fn seed_task(&self, task_path: &str, enabled: bool) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .tasks
            .insert(
                task_path.to_ascii_lowercase(),
                TaskState {
                    exists: true,
                    enabled,
                },
            );
    }

    pub fn remove_task(&self, task_path: &str) {
        let key = task_path.to_ascii_lowercase();
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.tasks.remove(&key);
        guard.windust_tasks.remove(&key);
    }

    pub fn seed_appx(&self, package_name: &str, state: AppxPackageState) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .appx_packages
            .insert(package_name.to_ascii_lowercase(), state);
    }

    pub fn set_appx_offline(&self, offline: bool) {
        self.state.lock().expect("mock state poisoned").appx_offline = offline;
    }

    #[must_use]
    pub fn appx_restore_calls(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("mock state poisoned")
            .appx_restore_calls
            .clone()
    }

    pub fn set_optional_feature(&self, feature_name: &str, state: OptionalFeatureState) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .optional_features
            .insert(feature_name.to_ascii_lowercase(), state);
    }

    pub fn simulate_upgrade_file_lock(&self, app_id: &str) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .upgrade_file_locks
            .insert(app_id.to_owned());
    }

    pub fn clear_upgrade_file_lock(&self, app_id: &str) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .upgrade_file_locks
            .remove(app_id);
    }

    pub fn mark_winget_up_to_date(&self, app_id: &str) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .winget_up_to_date_apps
            .insert(app_id.to_owned());
    }

    pub fn set_maintenance_lines(&self, task: MaintenanceTaskId, lines: Vec<String>) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .maintenance_lines
            .insert(task, lines);
    }

    pub fn set_active_power_scheme(&self, guid: impl Into<String>) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .active_power_scheme = guid.into().to_ascii_lowercase();
    }

    /// Simulates Windows `powercfg /duplicatescheme` activating a newly created GUID whenever
    /// `POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID` is requested.
    pub fn set_power_scheme_duplicate_guid(&self, guid: Option<String>) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .power_scheme_duplicate_guid = guid.map(|g| g.to_ascii_lowercase());
    }

    pub fn set_on_battery_device(&self, on_battery: bool) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .is_on_battery_device = on_battery;
    }

    pub fn set_active_dns(&self, config: DnsConfig) {
        self.state.lock().expect("mock state poisoned").active_dns = config;
    }

    pub fn seed_virtual_file(&self, path: &Path, contents: Vec<u8>) {
        let key = normalize_virtual_path(path);
        self.state
            .lock()
            .expect("mock state poisoned")
            .virtual_files
            .insert(key, contents);
    }

    #[must_use]
    pub fn virtual_file_bytes(&self, path: &Path) -> Option<Vec<u8>> {
        let key = normalize_virtual_path(path);
        self.state
            .lock()
            .expect("mock state poisoned")
            .virtual_files
            .get(&key)
            .cloned()
    }

    #[must_use]
    pub fn windust_tasks(&self) -> Vec<ScheduledTaskSpec> {
        self.state
            .lock()
            .expect("mock state poisoned")
            .windust_tasks
            .values()
            .cloned()
            .collect()
    }

    pub fn mark_app_preexisting(&self, app_id: &str) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .preexisting_apps
            .insert(app_id.to_owned());
    }

    /// Simulates a package that appears absent on `probe` but causes WinGet to return `0x8A15002B`.
    pub fn mark_winget_already_present_at_install(&self, app_id: &str) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .winget_already_present_apps
            .insert(app_id.to_owned());
    }

    /// Simulates an external deletion of a WinDust-managed portable binary (for `doctor` drift tests).
    pub fn simulate_missing_managed_binary(&self, app_id: &str) {
        let mut guard = self.state.lock().expect("mock state poisoned");
        if let Some(artifact) = guard.managed_apps.get(app_id)
            && let Some(exe) = &artifact.executable_path
            && exe.exists()
        {
            let _ = fs::remove_file(exe);
        }
        guard.missing_managed_binaries.insert(app_id.to_owned());
    }

    /// Registers a downloadable payload for `url` and returns its real lowercase SHA-256 hex digest.
    pub fn register_download_bytes(&self, url: &str, bytes: Vec<u8>) -> String {
        let sha = hex::encode(Sha256::digest(&bytes));
        self.state
            .lock()
            .expect("mock state poisoned")
            .downloads
            .insert(url.to_owned(), MockDownloadBehavior::Bytes(bytes));
        sha
    }

    /// Registers a custom `MockDownloadBehavior` (bytes, redirect, or network error) for `url`.
    pub fn register_download_behavior(&self, url: &str, behavior: MockDownloadBehavior) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .downloads
            .insert(url.to_owned(), behavior);
    }

    // ---- Deterministic fault injection ----

    /// Injects a fault rule. When `one_shot` is `true`, the rule fires once so subsequent
    /// auto-rollback operations can succeed cleanly.
    pub fn inject_fault(&self, rule: MockFaultRule, one_shot: bool) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .faults
            .push(ArmedFault {
                rule,
                one_shot,
                triggered: false,
            });
    }

    pub fn clear_faults(&self) {
        let mut guard = self.state.lock().expect("mock state poisoned");
        guard.faults.clear();
        guard.mutation_count = 0;
    }

    pub fn reset_mutation_counter(&self) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .mutation_count = 0;
    }

    // ---- Inspection & snapshot helpers for assertions ----

    #[must_use]
    pub fn snapshot(&self) -> MockStateSnapshot {
        let guard = self.state.lock().expect("mock state poisoned");
        MockStateSnapshot {
            registry: guard.registry.clone(),
            services: guard.services.clone(),
            autostart: guard.autostart.clone(),
            tasks: guard.tasks.clone(),
            appx_packages: guard.appx_packages.clone(),
            optional_features: guard.optional_features.clone(),
            active_power_scheme: guard.active_power_scheme.clone(),
            active_dns: guard.active_dns.clone(),
            virtual_files: guard.virtual_files.clone(),
            managed_apps: guard.managed_apps.clone(),
            preexisting_apps: guard.preexisting_apps.clone(),
        }
    }

    #[must_use]
    pub fn install_calls(&self) -> Vec<(String, String)> {
        self.state
            .lock()
            .expect("mock state poisoned")
            .install_calls
            .clone()
    }

    #[must_use]
    pub fn uninstall_calls(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("mock state poisoned")
            .uninstall_calls
            .clone()
    }

    #[must_use]
    pub fn restore_point_calls(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("mock state poisoned")
            .restore_point_calls
            .clone()
    }

    #[must_use]
    pub fn default_apps_opened_count(&self) -> usize {
        self.state
            .lock()
            .expect("mock state poisoned")
            .default_apps_opened_count
    }

    #[must_use]
    pub fn managed_app_path(&self, app_id: &str) -> Option<PathBuf> {
        self.state
            .lock()
            .expect("mock state poisoned")
            .managed_apps
            .get(app_id)
            .and_then(|a| a.executable_path.clone())
    }
}

impl SystemBackend for MockSystemBackend {
    fn registry(&self) -> &dyn RegistryOps {
        &self.registry
    }

    fn services(&self) -> &dyn ServiceOps {
        &self.services
    }

    fn autostart(&self) -> &dyn AutostartOps {
        &self.autostart
    }

    fn tasks(&self) -> &dyn TaskSchedulerOps {
        &self.tasks
    }

    fn appx(&self) -> &dyn AppxOps {
        &self.appx
    }

    fn optional_features(&self) -> &dyn OptionalFeatureOps {
        &self.optional_features
    }

    fn maintenance(&self) -> &dyn MaintenanceRunner {
        &self.maintenance
    }

    fn power(&self) -> &dyn PowerOps {
        &self.power
    }

    fn dns(&self) -> &dyn DnsOps {
        &self.dns
    }

    fn file_backup(&self) -> &dyn FileBackupOps {
        &self.file_backup
    }

    fn downloader(&self) -> &dyn Downloader {
        &self.downloader
    }

    fn inspector(&self) -> &dyn SystemInspector {
        &self.inspector
    }

    fn provider(&self, name: &str) -> Option<&dyn PackageProvider> {
        match name {
            WINGET_PROVIDER_NAME => Some(&self.winget),
            GITHUB_PROVIDER_NAME => Some(&self.github),
            _ => None,
        }
    }

    fn providers(&self) -> Vec<&dyn PackageProvider> {
        vec![&self.winget, &self.github]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use windust_catalog::{AppCategory, GitHubReleaseSource, InstallKind, Tier, WinGetSource};

    fn sample_winget_app(id: &str) -> AppEntry {
        AppEntry {
            id: id.to_owned(),
            name: id.to_owned(),
            description: "Test app".to_owned(),
            tier: Tier::Stable,
            category: AppCategory::SearchLauncher,
            homepage: "https://example.com".to_owned(),
            license: "MIT".to_owned(),
            author: "voidtools".to_owned(),
            github_repo: None,
            github_stars: None,
            stack: "C / Win32".to_owned(),
            rank: 1,
            impact_note: "Instant NTFS search".to_owned(),
            replaces: None,
            winget: Some(WinGetSource {
                id: "voidtools.Everything".to_owned(),
                notes: None,
            }),
            github_release: None,
            suggests_default_apps: false,
            autostart: None,
            ifeo: None,
        }
    }

    #[test]
    fn mock_state_round_trip_and_fault_injection() {
        let mock = MockSystemBackend::new();
        let before = mock.snapshot();

        let reg_key = RegistryKeySpec {
            hive: RegHive::Hklm,
            path: r"SOFTWARE\Policies\Google\Chrome".to_owned(),
            name: "ShoppingListEnabled".to_owned(),
        };

        // Write, verify case-insensitive lookup, then delete back to initial state.
        mock.registry()
            .write_value(&reg_key, &RegValue::Dword(0))
            .unwrap();
        let lower_key = RegistryKeySpec {
            hive: RegHive::Hklm,
            path: r"software\policies\google\chrome".to_owned(),
            name: "shoppinglistenabled".to_owned(),
        };
        assert_eq!(
            mock.registry().read_value(&lower_key).unwrap(),
            Some(RegValue::Dword(0))
        );

        // Service mutation + revert.
        mock.services()
            .set_start_type("WSearch", ServiceStartType::Disabled)
            .unwrap();
        mock.services().stop_service("WSearch").unwrap();
        assert_eq!(
            mock.services().query_service("wsearch").unwrap(),
            ServiceState {
                start_type: ServiceStartType::Disabled,
                running: false,
            }
        );

        // Autostart quotes unquoted path with spaces + revert.
        mock.autostart()
            .write_run_entry("WinDustApp", r"C:\Program Files\App\app.exe")
            .unwrap();
        assert_eq!(
            mock.autostart().read_run_entry("windustapp").unwrap(),
            Some(r#""C:\Program Files\App\app.exe""#.to_owned())
        );

        // Revert everything -> exact snapshot equality.
        mock.registry().delete_value(&reg_key).unwrap();
        mock.services()
            .set_start_type("WSearch", ServiceStartType::Automatic)
            .unwrap();
        mock.services().start_service("WSearch").unwrap();
        mock.autostart().delete_run_entry("WinDustApp").unwrap();
        assert_eq!(mock.snapshot(), before);

        // Deterministic one-shot fault injection.
        mock.reset_mutation_counter();
        mock.inject_fault(
            MockFaultRule::FailOnMutationCount {
                target_count: 2,
                message: "injected failure at step 2".to_owned(),
            },
            true,
        );
        mock.registry()
            .write_value(&reg_key, &RegValue::Dword(1))
            .unwrap();
        let err = mock
            .registry()
            .write_value(&reg_key, &RegValue::Dword(2))
            .unwrap_err();
        assert!(err.to_string().contains("injected failure at step 2"));
        // Next mutation succeeds because fault was one-shot.
        mock.registry()
            .write_value(&reg_key, &RegValue::Dword(3))
            .unwrap();
    }

    #[test]
    fn mock_winget_already_present_and_download_redirect_validation() {
        let mock = MockSystemBackend::new();
        let dir = tempdir().unwrap();

        // Simulate WinGet 0x8A15002B.
        let app = sample_winget_app("everything");
        mock.mark_winget_already_present_at_install("everything");
        let wg = mock.provider("winget").unwrap();
        assert_eq!(
            wg.probe(&app, dir.path()).unwrap(),
            InstallProbe::NotInstalled
        );
        let installed = wg.install(&app, dir.path(), None).unwrap();
        assert!(installed.already_present_at_install_time);

        // Download redirect to disallowed host must fail.
        let url = "https://github.com/org/repo/releases/download/v1/tool.exe";
        let payload = b"portable-bytes".to_vec();
        let sha = hex::encode(Sha256::digest(&payload));
        mock.register_download_behavior(
            url,
            MockDownloadBehavior::Redirect {
                target_url: "https://evil.example.com/tool.exe".to_owned(),
                bytes: payload.clone(),
            },
        );
        let dest = dir.path().join("tool.exe");
        assert!(matches!(
            mock.downloader()
                .download_and_verify(url, &dest, &sha, MAX_DOWNLOAD_BYTES),
            Err(WinOpsError::DownloadRejected { .. })
        ));

        // Redirect to *.githubusercontent.com succeeds and writes verified file.
        mock.register_download_behavior(
            url,
            MockDownloadBehavior::Redirect {
                target_url: "https://objects.githubusercontent.com/release/tool.exe".to_owned(),
                bytes: payload,
            },
        );
        let file = mock
            .downloader()
            .download_and_verify(url, &dest, &sha, MAX_DOWNLOAD_BYTES)
            .unwrap();
        assert_eq!(file.sha256, sha);

        // GitHub mock provider install & uninstall round-trip.
        let gh_app = AppEntry {
            id: "tool".to_owned(),
            name: "Tool".to_owned(),
            description: "Tool".to_owned(),
            tier: Tier::Experimental,
            category: AppCategory::HardwareUtility,
            homepage: "https://github.com/org/repo".to_owned(),
            license: "MIT".to_owned(),
            author: "org".to_owned(),
            github_repo: Some("org/repo".to_owned()),
            github_stars: Some(1234),
            stack: "Rust".to_owned(),
            rank: 1,
            impact_note: "Fast portable tool".to_owned(),
            replaces: None,
            winget: None,
            github_release: Some(GitHubReleaseSource {
                repo: "org/repo".to_owned(),
                tag: "v1".to_owned(),
                url: url.to_owned(),
                sha256: sha,
                install_kind: InstallKind::PortableExe,
                executable: "tool.exe".to_owned(),
            }),
            suggests_default_apps: false,
            autostart: None,
            ifeo: None,
        };
        let gh = mock.provider("github_release").unwrap();
        let artifact = gh.install(&gh_app, dir.path(), Some(&file)).unwrap();
        assert!(matches!(
            gh.probe(&gh_app, dir.path()).unwrap(),
            InstallProbe::ManagedByWinDust { .. }
        ));
        gh.uninstall(&gh_app, &artifact).unwrap();
        assert_eq!(
            gh.probe(&gh_app, dir.path()).unwrap(),
            InstallProbe::NotInstalled
        );
    }

    #[test]
    fn pending_reboot_split_separates_blocking_and_warning_reasons() {
        let mock = MockSystemBackend::new();
        let clean = mock.inspector().has_pending_reboot().unwrap();
        assert!(!clean.pending);
        assert!(!clean.has_blocking_reboot());
        assert!(clean.reasons.is_empty());

        // PendingFileRenameOperations alone -> warning only, NOT blocking.
        mock.set_pending_file_rename_operations(vec![
            "Session Manager PendingFileRenameOperations".to_owned(),
        ]);
        let warn_only = mock.inspector().has_pending_reboot().unwrap();
        assert!(warn_only.pending);
        assert!(!warn_only.has_blocking_reboot());
        assert!(warn_only.blocking_reasons.is_empty());
        assert_eq!(warn_only.warning_reasons.len(), 1);
        assert_eq!(warn_only.reasons.len(), 1);

        // CBS / Windows Update + PendingFileRenameOperations -> blocking AND warning.
        mock.set_pending_reboot_split(
            vec!["Windows Update RebootRequired".to_owned()],
            vec!["Session Manager PendingFileRenameOperations".to_owned()],
        );
        let both = mock.inspector().has_pending_reboot().unwrap();
        assert!(both.pending);
        assert!(both.has_blocking_reboot());
        assert_eq!(both.blocking_reasons, vec!["Windows Update RebootRequired"]);
        assert_eq!(
            both.warning_reasons,
            vec!["Session Manager PendingFileRenameOperations"]
        );
        assert_eq!(both.reasons.len(), 2);

        // Backward-compatible set_pending_reboot sets blocking_reasons.
        mock.set_pending_reboot(true, vec!["CBS RebootPending".to_owned()]);
        let legacy = mock.inspector().has_pending_reboot().unwrap();
        assert!(legacy.pending);
        assert!(legacy.has_blocking_reboot());
        assert_eq!(legacy.blocking_reasons, vec!["CBS RebootPending"]);
        assert!(legacy.warning_reasons.is_empty());
    }

    #[test]
    fn write_raw_run_entry_preserves_unquoted_command_with_args() {
        let mock = MockSystemBackend::new();
        let raw = r"C:\Program Files\LegacyApp\legacy.exe --tray --silent";

        mock.autostart()
            .write_raw_run_entry("LegacyApp", raw)
            .unwrap();
        assert_eq!(
            mock.autostart().read_run_entry("LegacyApp").unwrap(),
            Some(raw.to_owned())
        );

        // Meanwhile write_run_entry still strictly quotes unquoted paths.
        mock.autostart()
            .write_run_entry("NewApp", r"C:\Program Files\NewApp\new.exe")
            .unwrap();
        assert_eq!(
            mock.autostart().read_run_entry("NewApp").unwrap(),
            Some(r#""C:\Program Files\NewApp\new.exe""#.to_owned())
        );
    }

    #[test]
    fn mock_path_exists_supports_seeded_removed_and_disk_paths() {
        let mock = MockSystemBackend::new();
        let virtual_launcher =
            Path::new(r"C:\Users\Test\AppData\Local\WinDust\apps\argus\argus-taskmgr-launcher.exe");
        assert!(!mock.inspector().path_exists(virtual_launcher));

        mock.seed_existing_path(virtual_launcher);
        assert!(mock.inspector().path_exists(virtual_launcher));
        // Case-insensitive match.
        assert!(mock.inspector().path_exists(Path::new(
            r"c:\users\test\appdata\local\windust\apps\argus\ARGUS-TASKMGR-LAUNCHER.EXE"
        )));

        mock.remove_existing_path(virtual_launcher);
        assert!(!mock.inspector().path_exists(virtual_launcher));

        // Real tempdir file fallback can also be overridden by remove_existing_path.
        let dir = tempdir().unwrap();
        let real_file = dir.path().join("launcher.exe");
        fs::write(&real_file, b"stub").unwrap();
        assert!(mock.inspector().path_exists(&real_file));

        mock.remove_existing_path(&real_file);
        assert!(!mock.inspector().path_exists(&real_file));
    }

    #[test]
    fn mock_preseeds_all_safe_services() {
        let mock = MockSystemBackend::new();
        for svc in [
            "WSearch",
            "DiagTrack",
            "WerSvc",
            "MapsBroker",
            "SysMain",
            "Fax",
            "RemoteRegistry",
        ] {
            assert!(
                mock.services().query_service(svc).is_ok(),
                "expected mock service '{svc}' to be pre-seeded"
            );
        }
    }

    #[test]
    fn mock_preseeds_telemetry_tasks_appx_features_and_handles_not_present() {
        let mock = MockSystemBackend::new();

        // All 7 telemetry tasks pre-seeded as enabled=true.
        let task_paths: Vec<&str> = all_optimizations()
            .iter()
            .filter_map(|item| match item.action {
                OptimizationAction::ScheduledTask { task_path, .. } => Some(task_path),
                _ => None,
            })
            .collect();
        assert_eq!(task_paths.len(), 7);
        for path in &task_paths {
            assert_eq!(
                mock.tasks().query_task(path).unwrap(),
                TaskState {
                    exists: true,
                    enabled: true,
                }
            );
        }

        // Removing a task yields NotPresent (never an error).
        mock.remove_task(task_paths[0]);
        assert_eq!(
            mock.tasks().query_task(task_paths[0]).unwrap(),
            TaskState::not_present()
        );

        // WinDust task creation/deletion enforces \WinDust\ namespace and exposes windust_tasks().
        let drift_spec = ScheduledTaskSpec {
            task_path: r"\WinDust\DriftGuard".to_owned(),
            executable: PathBuf::from(r"C:\Tools\windust.exe"),
            args: vec!["doctor".to_owned(), "--json".to_owned()],
            trigger: crate::traits::DriftGuardTrigger::WindowsUpdate,
            run_elevated: false,
        };
        mock.tasks()
            .create_or_update_windust_task(&drift_spec)
            .unwrap();
        assert_eq!(mock.windust_tasks(), vec![drift_spec]);
        assert!(matches!(
            mock.tasks().delete_windust_task(task_paths[1]),
            Err(WinOpsError::TaskNamespaceViolation(_))
        ));
        mock.tasks()
            .delete_windust_task(r"\WinDust\DriftGuard")
            .unwrap();
        assert!(mock.windust_tasks().is_empty());

        // Pre-seeded Appx package remove + online restore by store_id.
        let clipchamp = mock.appx().query_appx("Clipchamp.Clipchamp").unwrap();
        assert!(clipchamp.installed_for_user && clipchamp.provisioned);
        mock.appx()
            .remove_appx("Clipchamp.Clipchamp", true)
            .unwrap();
        assert!(
            !mock
                .appx()
                .query_appx("Clipchamp.Clipchamp")
                .unwrap()
                .is_present()
        );
        mock.appx().restore_appx_online("9P1J8S7CCWWT").unwrap();
        assert!(
            mock.appx()
                .query_appx("Clipchamp.Clipchamp")
                .unwrap()
                .installed_for_user
        );
        assert_eq!(mock.appx_restore_calls(), vec!["9P1J8S7CCWWT".to_owned()]);

        // Pre-seeded Optional Features toggle cleanly.
        assert_eq!(
            mock.optional_features()
                .query_feature("Microsoft-Windows-Subsystem-Linux")
                .unwrap(),
            OptionalFeatureState::Disabled
        );
        let outcome = mock
            .optional_features()
            .set_feature_enabled("Microsoft-Windows-Subsystem-Linux", true)
            .unwrap();
        assert!(outcome.changed && outcome.reboot_required);
        assert_eq!(
            mock.optional_features()
                .query_feature("Microsoft-Windows-Subsystem-Linux")
                .unwrap(),
            OptionalFeatureState::Enabled
        );
    }

    #[test]
    fn mock_upgrade_file_lock_edition_and_maintenance_streaming_work() {
        let mock = MockSystemBackend::new();
        let dir = tempdir().unwrap();

        // EditionID Home vs Pro/Enterprise gating helpers.
        assert!(!WindowsEdition::from_edition_id("Core").supports_wufb());
        assert!(
            !WindowsEdition::from_edition_id("CoreSingleLanguage").supports_sandbox_and_hyperv()
        );
        assert!(WindowsEdition::from_edition_id("Core").supports_wsl2());
        assert!(WindowsEdition::from_edition_id("Professional").supports_wufb());
        assert!(WindowsEdition::from_edition_id("Enterprise").supports_sandbox_and_hyperv());

        mock.set_windows_edition(WindowsEdition::Home);
        assert_eq!(
            mock.inspector().windows_edition().unwrap(),
            WindowsEdition::Home
        );

        // Simulated upgrade file lock returns FileLocked without mutating existing install.
        let sha_v1 = "1".repeat(64);
        let sha_v2 = "2".repeat(64);
        let make_gh = |tag: &str, sha: &str| AppEntry {
            id: "tool".to_owned(),
            name: "Tool".to_owned(),
            description: "Tool".to_owned(),
            tier: Tier::Stable,
            category: AppCategory::HardwareUtility,
            homepage: "https://github.com/org/repo".to_owned(),
            license: "MIT".to_owned(),
            author: "org".to_owned(),
            github_repo: Some("org/repo".to_owned()),
            github_stars: Some(100),
            stack: "Rust".to_owned(),
            rank: 1,
            impact_note: "Fast".to_owned(),
            replaces: None,
            winget: None,
            github_release: Some(GitHubReleaseSource {
                repo: "org/repo".to_owned(),
                tag: tag.to_owned(),
                url: "https://github.com/org/repo/releases/download/v1/tool.exe".to_owned(),
                sha256: sha.to_owned(),
                install_kind: InstallKind::PortableExe,
                executable: "tool.exe".to_owned(),
            }),
            suggests_default_apps: false,
            autostart: None,
            ifeo: None,
        };

        let gh = mock.provider(GITHUB_PROVIDER_NAME).unwrap();
        let f1 = DownloadedFile {
            path: dir.path().join("v1.exe"),
            sha256: sha_v1.clone(),
            size_bytes: 10,
        };
        let f2 = DownloadedFile {
            path: dir.path().join("v2.exe"),
            sha256: sha_v2.clone(),
            size_bytes: 10,
        };
        gh.install(&make_gh("v1.0.0", &sha_v1), dir.path(), Some(&f1))
            .unwrap();

        mock.simulate_upgrade_file_lock("tool");
        let locked_err = gh
            .upgrade(&make_gh("v2.0.0", &sha_v2), dir.path(), Some(&f2))
            .unwrap_err();
        assert!(matches!(locked_err, WinOpsError::FileLocked(_)));

        mock.clear_upgrade_file_lock("tool");
        let upgraded = gh
            .upgrade(&make_gh("v2.0.0", &sha_v2), dir.path(), Some(&f2))
            .unwrap();
        assert!(matches!(
            upgraded,
            UpgradeOutcome::Upgraded {
                previous_version: Some(ref prev),
                new_version: Some(ref next),
                ..
            } if prev == "v1.0.0" && next == "v2.0.0"
        ));

        // Maintenance custom lines + cancellation.
        mock.set_maintenance_lines(
            MaintenanceTaskId::DismRestoreHealth,
            vec![
                "Step 1".to_owned(),
                "Step 2".to_owned(),
                "Step 3".to_owned(),
            ],
        );
        let cancel = AtomicBool::new(false);
        let mut received = Vec::new();
        let err = mock
            .maintenance()
            .run_maintenance(MaintenanceTaskId::DismRestoreHealth, &cancel, &mut |evt| {
                received.push(evt.line.clone());
                if evt.line == "Step 2" {
                    cancel.store(true, AtomicOrdering::Relaxed);
                }
            })
            .unwrap_err();
        assert!(matches!(err, WinOpsError::Maintenance(_)));
        assert_eq!(received, vec!["Step 1".to_owned(), "Step 2".to_owned()]);
    }

    #[test]
    fn mock_power_ops_round_trip_battery_simulation_and_fault_injection() {
        use crate::traits::{
            POWER_SCHEME_HIGH_PERFORMANCE_GUID, POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID,
            PowerSchemePreset,
        };

        let mock = MockSystemBackend::new();
        let initial_snapshot = mock.snapshot();

        // Default desktop state: Balanced, not on battery.
        assert_eq!(
            mock.power().active_power_scheme().unwrap(),
            POWER_SCHEME_BALANCED_GUID
        );
        assert!(!mock.power().is_on_battery_device().unwrap());

        // Laptop/battery simulation toggle.
        mock.set_on_battery_device(true);
        assert!(mock.power().is_on_battery_device().unwrap());

        // Switch scheme (uppercase normalized to lowercase) and revert.
        mock.power()
            .set_power_scheme(&POWER_SCHEME_HIGH_PERFORMANCE_GUID.to_ascii_uppercase())
            .unwrap();
        assert_eq!(
            mock.power().active_power_scheme().unwrap(),
            POWER_SCHEME_HIGH_PERFORMANCE_GUID
        );

        mock.power()
            .set_power_scheme(PowerSchemePreset::UltimatePerformance.guid())
            .unwrap();
        assert_eq!(
            mock.power().active_power_scheme().unwrap(),
            POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID
        );

        // Invalid GUID rejected without mutating state.
        assert!(matches!(
            mock.power().set_power_scheme("not-a-guid & calc"),
            Err(WinOpsError::Power(_))
        ));
        assert_eq!(
            mock.power().active_power_scheme().unwrap(),
            POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID
        );

        // Fault injection on power change (one-shot).
        mock.inject_fault(
            MockFaultRule::FailPowerOp {
                message: "simulated powercfg failure".to_owned(),
            },
            true,
        );
        let err = mock
            .power()
            .set_power_scheme(POWER_SCHEME_BALANCED_GUID)
            .unwrap_err();
        assert!(err.to_string().contains("simulated powercfg failure"));

        // Retry succeeds and restores exact initial snapshot.
        mock.power()
            .set_power_scheme(POWER_SCHEME_BALANCED_GUID)
            .unwrap();
        assert_eq!(mock.snapshot(), initial_snapshot);
    }

    #[test]
    fn mock_dns_ops_round_trip_dhcp_static_all_presets_and_fault_injection() {
        let mock = MockSystemBackend::new();
        let initial_snapshot = mock.snapshot();

        // Default is Ethernet DHCP.
        let prior_dhcp = mock.dns().query_active_dns().unwrap();
        assert_eq!(prior_dhcp, DnsConfig::dhcp("Ethernet"));

        // Apply every static preset and verify exact IPv4 servers.
        for preset in [
            DnsPreset::Cloudflare,
            DnsPreset::CloudflareSecurity,
            DnsPreset::Quad9,
            DnsPreset::Mullvad,
            DnsPreset::NextDns,
            DnsPreset::AdGuard,
            DnsPreset::Google,
        ] {
            mock.dns().set_dns("Wi-Fi", preset).unwrap();
            let active = mock.dns().query_active_dns().unwrap();
            assert!(!active.is_dhcp);
            assert_eq!(active.interface_name, "Wi-Fi");
            let expected: Vec<String> = preset
                .ipv4_servers()
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
            assert_eq!(active.servers, expected);
        }

        // Apply DHCP preset explicitly.
        mock.dns().set_dns("Wi-Fi", DnsPreset::Dhcp).unwrap();
        assert_eq!(
            mock.dns().query_active_dns().unwrap(),
            DnsConfig::dhcp("Wi-Fi")
        );

        // Restore custom static DNS prior config (single server).
        let custom_static = DnsConfig::static_servers("Ethernet", vec!["10.0.0.53".to_owned()]);
        mock.dns().restore_dns(&custom_static).unwrap();
        assert_eq!(mock.dns().query_active_dns().unwrap(), custom_static);

        // Reject invalid interface names and invalid static IPv4 during restore.
        assert!(matches!(
            mock.dns().set_dns("Ethernet;calc", DnsPreset::Cloudflare),
            Err(WinOpsError::Dns(_))
        ));
        assert!(matches!(
            mock.dns().restore_dns(&DnsConfig::static_servers(
                "Ethernet",
                vec!["not-an-ip".to_owned()]
            )),
            Err(WinOpsError::Dns(_))
        ));

        // Fault injection on DNS mutation (one-shot).
        mock.inject_fault(
            MockFaultRule::FailDnsOp {
                message: "simulated netsh access denied".to_owned(),
            },
            true,
        );
        let err = mock.dns().restore_dns(&prior_dhcp).unwrap_err();
        assert!(err.to_string().contains("simulated netsh access denied"));

        // Retry restores exact initial DHCP snapshot.
        mock.dns().restore_dns(&prior_dhcp).unwrap();
        assert_eq!(mock.snapshot(), initial_snapshot);
    }

    #[test]
    fn mock_file_backup_ops_round_trip_existing_missing_and_fault_injection() {
        let mock = MockSystemBackend::new();
        let target_existing = Path::new(r"C:\Users\Test\AppData\Roaming\App\settings.json");
        let backup_existing =
            Path::new(r"C:\Users\Test\AppData\Local\WinDust\journal\backups\settings.json.bak");
        let original_bytes = br#"{"user":true}"#.to_vec();
        let preset_bytes = br#"{"windust":true}"#.to_vec();

        // Seed existing file and verify backup -> overwrite -> restore round-trip.
        mock.seed_virtual_file(target_existing, original_bytes.clone());
        assert!(mock.file_backup().file_exists(target_existing).unwrap());
        assert_eq!(
            mock.file_backup().read_file_bytes(target_existing).unwrap(),
            Some(original_bytes.clone())
        );

        let outcome = mock
            .file_backup()
            .backup_file(target_existing, backup_existing)
            .unwrap();
        assert!(outcome.existed_before);
        assert_eq!(outcome.backup_path.as_deref(), Some(backup_existing));
        assert_eq!(
            mock.virtual_file_bytes(backup_existing),
            Some(original_bytes.clone())
        );

        mock.file_backup()
            .write_file_bytes(target_existing, &preset_bytes)
            .unwrap();
        assert_eq!(mock.virtual_file_bytes(target_existing), Some(preset_bytes));

        mock.file_backup()
            .restore_file(target_existing, Some(backup_existing), true)
            .unwrap();
        assert_eq!(
            mock.virtual_file_bytes(target_existing),
            Some(original_bytes)
        );

        // Non-existing target -> backup reports existed_before=false, write creates, restore removes.
        let target_new = Path::new(r"C:\Users\Test\AppData\Roaming\NewApp\config.toml");
        let backup_new =
            Path::new(r"C:\Users\Test\AppData\Local\WinDust\journal\backups\config.toml.bak");
        assert!(!mock.file_backup().file_exists(target_new).unwrap());

        let new_outcome = mock
            .file_backup()
            .backup_file(target_new, backup_new)
            .unwrap();
        assert!(!new_outcome.existed_before);
        assert!(new_outcome.backup_path.is_none());
        assert!(mock.virtual_file_bytes(backup_new).is_none());

        mock.file_backup()
            .write_file_bytes(target_new, b"theme = 'dark'\n")
            .unwrap();
        assert!(mock.file_backup().file_exists(target_new).unwrap());

        mock.file_backup()
            .restore_file(target_new, None, false)
            .unwrap();
        assert!(!mock.file_backup().file_exists(target_new).unwrap());

        // Fault injection covers backup, write, and restore.
        mock.inject_fault(
            MockFaultRule::FailFileBackupOp {
                path: target_existing.to_string_lossy().into_owned(),
                message: "simulated backup disk error".to_owned(),
            },
            true,
        );
        let backup_err = mock
            .file_backup()
            .backup_file(target_existing, backup_existing)
            .unwrap_err();
        assert!(
            backup_err
                .to_string()
                .contains("simulated backup disk error")
        );

        mock.inject_fault(
            MockFaultRule::FailFileBackupOp {
                path: target_new.to_string_lossy().into_owned(),
                message: "simulated write permission error".to_owned(),
            },
            true,
        );
        let write_err = mock
            .file_backup()
            .write_file_bytes(target_new, b"fail")
            .unwrap_err();
        assert!(
            write_err
                .to_string()
                .contains("simulated write permission error")
        );

        // Restoring preexisting file with missing backup_path errors cleanly.
        assert!(matches!(
            mock.file_backup().restore_file(target_existing, None, true),
            Err(WinOpsError::FileBackup(_))
        ));
    }
}
