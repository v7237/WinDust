use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use windust_catalog::AppEntry;

use crate::providers::github::GITHUB_PROVIDER_NAME;
use crate::providers::winget::WINGET_PROVIDER_NAME;
use crate::real_windows::{ensure_quoted_run_command, stream_and_verify, validate_download_url};
use crate::traits::{
    AutostartOps, DownloadedFile, Downloader, InstallProbe, InstalledArtifact, MAX_DOWNLOAD_BYTES,
    PackageProvider, PendingRebootStatus, RegHive, RegValue, RegistryKeySpec, RegistryOps,
    RestorePointOutcome, ServiceOps, ServiceStartType, ServiceState, SystemBackend,
    SystemInspector, WinOpsError,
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
    managed_apps: BTreeMap<String, InstalledArtifact>,
    /// Apps installed by WinDust whose managed binary was externally deleted (for `doctor` drift tests).
    missing_managed_binaries: BTreeSet<String>,
    /// Explicitly seeded virtual paths treated as existing by `SystemInspector::path_exists`.
    existing_paths: BTreeSet<String>,
    /// Explicitly removed virtual paths forced to report `false` by `SystemInspector::path_exists`.
    removed_paths: BTreeSet<String>,
    windows_build: u32,
    is_elevated: bool,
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

        Self {
            registry: BTreeMap::new(),
            services,
            autostart: BTreeMap::new(),
            downloads: BTreeMap::new(),
            preexisting_apps: BTreeSet::new(),
            winget_already_present_apps: BTreeSet::new(),
            managed_apps: BTreeMap::new(),
            missing_managed_binaries: BTreeSet::new(),
            existing_paths: BTreeSet::new(),
            removed_paths: BTreeSet::new(),
            windows_build: 22631,
            is_elevated: true,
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
            .ok_or_else(|| WinOpsError::Service(format!("mock service '{service_name}' not found")))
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
        let svc = guard.services.get_mut(&key).ok_or_else(|| {
            WinOpsError::Service(format!("mock service '{service_name}' not found"))
        })?;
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
        let svc = guard.services.get_mut(&key).ok_or_else(|| {
            WinOpsError::Service(format!("mock service '{service_name}' not found"))
        })?;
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
        let svc = guard.services.get_mut(&key).ok_or_else(|| {
            WinOpsError::Service(format!("mock service '{service_name}' not found"))
        })?;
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

        // Best-effort create a stub file in temp `apps_root` so filesystem checks succeed if used.
        if let Some(parent) = executable_path.parent() {
            let _ = fs::create_dir_all(parent);
            let _ = fs::write(&executable_path, b"mock-portable-binary");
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

    pub fn seed_autostart(&self, value_name: &str, command_line: &str) {
        self.state
            .lock()
            .expect("mock state poisoned")
            .autostart
            .insert(value_name.to_ascii_lowercase(), command_line.to_owned());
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
}
