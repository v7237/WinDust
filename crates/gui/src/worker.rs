use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use windust_catalog::{
    Catalog, CatalogSyncConfig, CatalogTrustState, UserProfileFile, load_user_profile,
    save_user_profile, sync_catalog,
};
use windust_core::{
    ApplyOptions, ApplyReport, DoctorFixReport, DoctorReport, DriftGuardConfig, DriftGuardStatus,
    Engine, ExecutionPlan, LiveStateSnapshot, PlanOptions, PlanSource, PreflightOptions,
    PreflightReport, RollbackReport, RollbackTarget, StatusReport, UnattendConfig, UpgradeOptions,
    UpgradeReport, WinDustPaths, export_plan_to_powershell, write_autounattend_xml,
};
use windust_winops::{
    InstallProbe, MaintenanceResult, MaintenanceTaskId, SystemBackend, WindowsEdition,
};

/// Callback invoked ONCE per emitted `WorkerEvent` to wake the event-driven UI loop.
pub type RepaintNotifier = Arc<dyn Fn() + Send + Sync + 'static>;

/// Snapshot of read-only system metadata displayed in the left navigation rail and Home-edition notices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSnapshot {
    pub windows_build: Option<u32>,
    pub windows_display_version: Option<String>,
    pub windows_edition: Option<WindowsEdition>,
    pub elevated: Option<bool>,
    pub winget_available: bool,
    pub is_battery_device: Option<bool>,
}

/// Commands dispatched from the UI thread to the background worker thread.
#[derive(Debug, Clone)]
pub enum WorkerCmd {
    RefreshAll {
        source: PlanSource,
        plan_opts: PlanOptions,
        force_pending_reboot: bool,
    },
    RefreshLiveState,
    ProbeAll,
    RefreshPlan {
        source: PlanSource,
        plan_opts: PlanOptions,
        force_pending_reboot: bool,
    },
    Apply {
        plan: ExecutionPlan,
        opts: ApplyOptions,
    },
    RefreshDoctor,
    DoctorFix {
        dry_run: bool,
    },
    RefreshStatus,
    Rollback {
        target: RollbackTarget,
        dry_run: bool,
    },
    ExportProfile {
        path: PathBuf,
        profile: UserProfileFile,
    },
    ImportProfile {
        path: PathBuf,
    },
    ExportPlanPs1 {
        path: PathBuf,
        plan: ExecutionPlan,
    },
    SyncCatalog,
    UpgradeApps {
        dry_run: bool,
    },
    RefreshDriftGuard,
    EnableDriftGuard {
        config: DriftGuardConfig,
    },
    DisableDriftGuard,
    RunMaintenance {
        task: MaintenanceTaskId,
        dry_run: bool,
        cancel: Arc<AtomicBool>,
    },
    SaveAutounattendXml {
        path: PathBuf,
        config: UnattendConfig,
    },
    OpenDefaultApps,
    Shutdown,
}

/// Typed responses sent back from the worker thread to the UI thread.
#[derive(Debug)]
pub enum WorkerEvent {
    AllRefreshed {
        system: SystemSnapshot,
        probes: Vec<(String, InstallProbe)>,
        live_state: Result<LiveStateSnapshot, String>,
        plan: Result<ExecutionPlan, String>,
        preflight: PreflightReport,
        doctor: Result<DoctorReport, String>,
        drift_guard: Result<DriftGuardStatus, String>,
        status: Result<StatusReport, String>,
    },
    LiveStateRefreshed {
        result: Result<LiveStateSnapshot, String>,
    },
    ProbesRefreshed {
        probes: Vec<(String, InstallProbe)>,
    },
    PlanRefreshed {
        system: SystemSnapshot,
        plan: Result<ExecutionPlan, String>,
        preflight: PreflightReport,
    },
    ApplyFinished {
        result: Result<ApplyReport, String>,
        probes: Vec<(String, InstallProbe)>,
        live_state: Result<LiveStateSnapshot, String>,
        doctor: Result<DoctorReport, String>,
        status: Result<StatusReport, String>,
    },
    DoctorRefreshed {
        result: Result<DoctorReport, String>,
        live_state: Result<LiveStateSnapshot, String>,
    },
    DoctorFixFinished {
        result: Result<DoctorFixReport, String>,
        live_state: Result<LiveStateSnapshot, String>,
        doctor: Result<DoctorReport, String>,
        status: Result<StatusReport, String>,
    },
    StatusRefreshed {
        system: SystemSnapshot,
        result: Result<StatusReport, String>,
    },
    RollbackFinished {
        result: Result<RollbackReport, String>,
        probes: Vec<(String, InstallProbe)>,
        live_state: Result<LiveStateSnapshot, String>,
        doctor: Result<DoctorReport, String>,
        status: Result<StatusReport, String>,
    },
    ProfileExported {
        path: PathBuf,
        result: Result<(), String>,
    },
    ProfileImported {
        path: PathBuf,
        result: Result<UserProfileFile, String>,
    },
    PlanPs1Exported {
        path: PathBuf,
        result: Result<(), String>,
    },
    CatalogSynced {
        result: Result<(Arc<Catalog>, CatalogTrustState), String>,
    },
    UpgradeAppsFinished {
        result: Result<UpgradeReport, String>,
        probes: Vec<(String, InstallProbe)>,
    },
    DriftGuardRefreshed {
        result: Result<DriftGuardStatus, String>,
    },
    DriftGuardUpdated {
        enabled_action: bool,
        result: Result<DriftGuardStatus, String>,
    },
    MaintenanceLogLine {
        task: MaintenanceTaskId,
        line: String,
        is_stderr: bool,
    },
    MaintenanceFinished {
        task: MaintenanceTaskId,
        result: Result<MaintenanceResult, String>,
    },
    AutounattendXmlSaved {
        path: PathBuf,
        result: Result<(), String>,
    },
    DefaultAppsOpened {
        result: Result<(), String>,
    },
}

/// Handle to the dedicated background worker thread executing `windust_core::Engine`.
pub struct WorkerHandle {
    tx: Sender<WorkerCmd>,
    rx: Receiver<WorkerEvent>,
    join: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    /// Spawns the background worker thread using the default [`CatalogSyncConfig`].
    /// All blocking Engine and catalog sync calls execute strictly off the UI thread.
    #[must_use]
    pub fn spawn(
        backend: Arc<dyn SystemBackend>,
        catalog: Arc<Catalog>,
        catalog_trust: CatalogTrustState,
        paths: WinDustPaths,
        notifier: RepaintNotifier,
    ) -> Self {
        Self::spawn_with_sync_config(
            backend,
            catalog,
            catalog_trust,
            CatalogSyncConfig::default(),
            paths,
            notifier,
        )
    }

    /// Spawns the background worker thread with an explicit [`CatalogSyncConfig`].
    #[must_use]
    pub fn spawn_with_sync_config(
        backend: Arc<dyn SystemBackend>,
        catalog: Arc<Catalog>,
        catalog_trust: CatalogTrustState,
        sync_config: CatalogSyncConfig,
        paths: WinDustPaths,
        notifier: RepaintNotifier,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (evt_tx, evt_rx) = mpsc::channel::<WorkerEvent>();

        let join = thread::Builder::new()
            .name("windust-gui-worker".to_owned())
            .spawn(move || {
                worker_loop(
                    backend,
                    catalog,
                    catalog_trust,
                    sync_config,
                    paths,
                    cmd_rx,
                    evt_tx,
                    notifier,
                );
            })
            .expect("failed to spawn windust-gui worker thread");

        Self {
            tx: cmd_tx,
            rx: evt_rx,
            join: Some(join),
        }
    }

    /// Sends a command to the background worker thread (non-blocking).
    pub fn send(&self, cmd: WorkerCmd) -> bool {
        self.tx.send(cmd).is_ok()
    }

    /// Non-blocking poll for any completed worker events.
    pub fn try_recv(&self) -> Option<WorkerEvent> {
        self.rx.try_recv().ok()
    }

    /// Blocking receive intended strictly for headless integration tests.
    #[cfg(test)]
    pub fn recv_blocking(&self) -> Option<WorkerEvent> {
        self.rx.recv().ok()
    }

    /// Requests graceful shutdown and joins the worker thread.
    pub fn shutdown(&mut self) {
        let _ = self.tx.send(WorkerCmd::Shutdown);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn collect_system_snapshot(backend: &dyn SystemBackend) -> SystemSnapshot {
    let inspector = backend.inspector();
    SystemSnapshot {
        windows_build: inspector.windows_build().ok(),
        windows_display_version: inspector.windows_display_version().ok(),
        windows_edition: inspector.windows_edition().ok(),
        elevated: inspector.is_elevated().ok(),
        winget_available: inspector.winget_available(),
        is_battery_device: backend.power().is_on_battery_device().ok(),
    }
}

fn resolve_windust_cli_exe() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        return dir.join("windust.exe");
    }
    PathBuf::from("windust.exe")
}

fn probe_all_apps(engine: &Engine<'_>, catalog: &Catalog) -> Vec<(String, InstallProbe)> {
    catalog
        .apps
        .iter()
        .map(|app| (app.id.clone(), engine.probe_app(app)))
        .collect()
}

fn probes_from_live_or_fallback(
    live_state: &Result<LiveStateSnapshot, String>,
    engine: &Engine<'_>,
    catalog: &Catalog,
) -> Vec<(String, InstallProbe)> {
    match live_state {
        Ok(snap) if !snap.app_probes.is_empty() => snap
            .app_probes
            .iter()
            .map(|(id, probe)| (id.clone(), probe.clone()))
            .collect(),
        _ => probe_all_apps(engine, catalog),
    }
}

fn write_ps1_script(path: &PathBuf, contents: &str) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create parent directory '{}': {e}",
                parent.display()
            )
        })?;
    }
    fs::write(path, contents).map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

fn emit(tx: &Sender<WorkerEvent>, notifier: &RepaintNotifier, event: WorkerEvent) {
    if tx.send(event).is_ok() {
        // Wake the UI thread ONCE for this event (strict 0% idle CPU invariant).
        (notifier)();
    }
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    backend: Arc<dyn SystemBackend>,
    mut catalog: Arc<Catalog>,
    mut catalog_trust: CatalogTrustState,
    sync_config: CatalogSyncConfig,
    paths: WinDustPaths,
    cmd_rx: Receiver<WorkerCmd>,
    evt_tx: Sender<WorkerEvent>,
    notifier: RepaintNotifier,
) {
    while let Ok(cmd) = cmd_rx.recv() {
        let engine = Engine::new(backend.as_ref(), catalog.as_ref(), paths.clone());

        match cmd {
            WorkerCmd::Shutdown => break,

            WorkerCmd::RefreshAll {
                source,
                plan_opts,
                force_pending_reboot,
            } => {
                let system = collect_system_snapshot(backend.as_ref());
                let live_state = engine
                    .inspect_live_state(catalog_trust.clone())
                    .map_err(|e| e.to_string());
                let probes = probes_from_live_or_fallback(&live_state, &engine, catalog.as_ref());
                let plan_res = engine.plan(&source, &plan_opts);
                let preflight = engine.preflight(
                    plan_res.as_ref().ok(),
                    PreflightOptions {
                        dry_run: false,
                        force_pending_reboot,
                        ..PreflightOptions::default()
                    },
                );
                let doctor = engine.doctor().map_err(|e| e.to_string());
                let drift_guard = engine.drift_guard_status().map_err(|e| e.to_string());
                let status = engine.status().map_err(|e| e.to_string());

                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::AllRefreshed {
                        system,
                        probes,
                        live_state,
                        plan: plan_res.map_err(|e| e.to_string()),
                        preflight,
                        doctor,
                        drift_guard,
                        status,
                    },
                );
            }

            WorkerCmd::RefreshLiveState => {
                let result = engine
                    .inspect_live_state(catalog_trust.clone())
                    .map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::LiveStateRefreshed { result },
                );
            }

            WorkerCmd::ProbeAll => {
                let probes = probe_all_apps(&engine, catalog.as_ref());
                emit(&evt_tx, &notifier, WorkerEvent::ProbesRefreshed { probes });
            }

            WorkerCmd::RefreshPlan {
                source,
                plan_opts,
                force_pending_reboot,
            } => {
                let system = collect_system_snapshot(backend.as_ref());
                let plan_res = engine.plan(&source, &plan_opts);
                let preflight = engine.preflight(
                    plan_res.as_ref().ok(),
                    PreflightOptions {
                        dry_run: false,
                        force_pending_reboot,
                        ..PreflightOptions::default()
                    },
                );
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::PlanRefreshed {
                        system,
                        plan: plan_res.map_err(|e| e.to_string()),
                        preflight,
                    },
                );
            }

            WorkerCmd::Apply { plan, opts } => {
                let result = engine.apply(&plan, &opts).map_err(|e| e.to_string());
                let live_state = engine
                    .inspect_live_state(catalog_trust.clone())
                    .map_err(|e| e.to_string());
                let probes = probes_from_live_or_fallback(&live_state, &engine, catalog.as_ref());
                let doctor = engine.doctor().map_err(|e| e.to_string());
                let status = engine.status().map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::ApplyFinished {
                        result,
                        probes,
                        live_state,
                        doctor,
                        status,
                    },
                );
            }

            WorkerCmd::RefreshDoctor => {
                let result = engine.doctor().map_err(|e| e.to_string());
                let live_state = engine
                    .inspect_live_state_with_probes(catalog_trust.clone(), false)
                    .map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::DoctorRefreshed { result, live_state },
                );
            }

            WorkerCmd::DoctorFix { dry_run } => {
                let result = engine.doctor_fix(dry_run).map_err(|e| e.to_string());
                let live_state = engine
                    .inspect_live_state_with_probes(catalog_trust.clone(), false)
                    .map_err(|e| e.to_string());
                let doctor = engine.doctor().map_err(|e| e.to_string());
                let status = engine.status().map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::DoctorFixFinished {
                        result,
                        live_state,
                        doctor,
                        status,
                    },
                );
            }

            WorkerCmd::RefreshStatus => {
                let system = collect_system_snapshot(backend.as_ref());
                let result = engine.status().map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::StatusRefreshed { system, result },
                );
            }

            WorkerCmd::Rollback { target, dry_run } => {
                let result = engine.rollback(target, dry_run).map_err(|e| e.to_string());
                let live_state = engine
                    .inspect_live_state(catalog_trust.clone())
                    .map_err(|e| e.to_string());
                let probes = probes_from_live_or_fallback(&live_state, &engine, catalog.as_ref());
                let doctor = engine.doctor().map_err(|e| e.to_string());
                let status = engine.status().map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::RollbackFinished {
                        result,
                        probes,
                        live_state,
                        doctor,
                        status,
                    },
                );
            }

            WorkerCmd::ExportProfile { path, profile } => {
                let result =
                    save_user_profile(&path, &profile, catalog.as_ref()).map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::ProfileExported { path, result },
                );
            }

            WorkerCmd::ImportProfile { path } => {
                let result = load_user_profile(&path, catalog.as_ref()).map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::ProfileImported { path, result },
                );
            }

            WorkerCmd::ExportPlanPs1 { path, plan } => {
                let script = export_plan_to_powershell(&plan, catalog.as_ref());
                let result = write_ps1_script(&path, &script);
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::PlanPs1Exported { path, result },
                );
            }

            WorkerCmd::SyncCatalog => {
                let result = match sync_catalog(&sync_config, &paths.cache) {
                    Ok(outcome) => {
                        let new_catalog = Arc::new(outcome.catalog);
                        let new_trust = outcome.trust;
                        catalog = Arc::clone(&new_catalog);
                        catalog_trust = new_trust.clone();
                        Ok((new_catalog, new_trust))
                    }
                    Err(err) => Err(err.to_string()),
                };
                emit(&evt_tx, &notifier, WorkerEvent::CatalogSynced { result });
            }

            WorkerCmd::UpgradeApps { dry_run } => {
                let opts = UpgradeOptions {
                    dry_run,
                    filter_app_id: None,
                };
                let result = engine
                    .upgrade_managed_apps(catalog_trust.clone(), &opts)
                    .map_err(|e| e.to_string());
                let probes = probe_all_apps(&engine, catalog.as_ref());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::UpgradeAppsFinished { result, probes },
                );
            }

            WorkerCmd::RefreshDriftGuard => {
                let result = engine.drift_guard_status().map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::DriftGuardRefreshed { result },
                );
            }

            WorkerCmd::EnableDriftGuard { config } => {
                let exe = resolve_windust_cli_exe();
                let result = engine
                    .enable_drift_guard(&exe, &config)
                    .map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::DriftGuardUpdated {
                        enabled_action: true,
                        result,
                    },
                );
            }

            WorkerCmd::DisableDriftGuard => {
                let result = engine.disable_drift_guard().map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::DriftGuardUpdated {
                        enabled_action: false,
                        result,
                    },
                );
            }

            WorkerCmd::RunMaintenance {
                task,
                dry_run,
                cancel,
            } => {
                let result = engine
                    .run_maintenance_task(task, dry_run, cancel.as_ref(), &mut |log_event| {
                        emit(
                            &evt_tx,
                            &notifier,
                            WorkerEvent::MaintenanceLogLine {
                                task: log_event.task,
                                line: log_event.line,
                                is_stderr: log_event.is_stderr,
                            },
                        );
                    })
                    .map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::MaintenanceFinished { task, result },
                );
            }

            WorkerCmd::SaveAutounattendXml { path, config } => {
                let result = write_autounattend_xml(&config, &path)
                    .map(|_| ())
                    .map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::AutounattendXmlSaved { path, result },
                );
            }

            WorkerCmd::OpenDefaultApps => {
                let result = backend
                    .inspector()
                    .open_default_apps_settings()
                    .map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::DefaultAppsOpened { result },
                );
            }
        }
    }
}
