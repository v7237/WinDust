use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use windust_catalog::{Catalog, UserProfileFile, load_user_profile, save_user_profile};
use windust_core::{
    ApplyOptions, ApplyReport, DoctorFixReport, DoctorReport, Engine, ExecutionPlan, PlanOptions,
    PlanSource, PreflightOptions, PreflightReport, RollbackReport, RollbackTarget, StatusReport,
    WinDustPaths,
};
use windust_winops::{InstallProbe, SystemBackend};

/// Callback invoked ONCE per emitted `WorkerEvent` to wake the event-driven UI loop.
pub type RepaintNotifier = Arc<dyn Fn() + Send + Sync + 'static>;

/// Snapshot of read-only system metadata displayed in the left navigation rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSnapshot {
    pub windows_build: Option<u32>,
    pub elevated: Option<bool>,
    pub winget_available: bool,
}

/// Commands dispatched from the UI thread to the background worker thread.
#[derive(Debug, Clone)]
pub enum WorkerCmd {
    RefreshAll {
        source: PlanSource,
        plan_opts: PlanOptions,
        force_pending_reboot: bool,
    },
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
    OpenDefaultApps,
    Shutdown,
}

/// Typed responses sent back from the worker thread to the UI thread.
#[derive(Debug)]
pub enum WorkerEvent {
    AllRefreshed {
        system: SystemSnapshot,
        probes: Vec<(String, InstallProbe)>,
        plan: Result<ExecutionPlan, String>,
        preflight: PreflightReport,
        doctor: Result<DoctorReport, String>,
        status: Result<StatusReport, String>,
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
        doctor: Result<DoctorReport, String>,
        status: Result<StatusReport, String>,
    },
    DoctorRefreshed {
        result: Result<DoctorReport, String>,
    },
    DoctorFixFinished {
        result: Result<DoctorFixReport, String>,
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
    /// Spawns the background worker thread. All blocking Engine calls execute off the UI thread.
    #[must_use]
    pub fn spawn(
        backend: Arc<dyn SystemBackend>,
        catalog: Arc<Catalog>,
        paths: WinDustPaths,
        notifier: RepaintNotifier,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (evt_tx, evt_rx) = mpsc::channel::<WorkerEvent>();

        let join = thread::Builder::new()
            .name("windust-gui-worker".to_owned())
            .spawn(move || {
                worker_loop(backend, catalog, paths, cmd_rx, evt_tx, notifier);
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
        elevated: inspector.is_elevated().ok(),
        winget_available: inspector.winget_available(),
    }
}

fn probe_all_apps(engine: &Engine<'_>, catalog: &Catalog) -> Vec<(String, InstallProbe)> {
    catalog
        .apps
        .iter()
        .map(|app| (app.id.clone(), engine.probe_app(app)))
        .collect()
}

fn emit(tx: &Sender<WorkerEvent>, notifier: &RepaintNotifier, event: WorkerEvent) {
    if tx.send(event).is_ok() {
        // Wake the UI thread ONCE for this event (strict 0% idle CPU invariant).
        (notifier)();
    }
}

fn worker_loop(
    backend: Arc<dyn SystemBackend>,
    catalog: Arc<Catalog>,
    paths: WinDustPaths,
    cmd_rx: Receiver<WorkerCmd>,
    evt_tx: Sender<WorkerEvent>,
    notifier: RepaintNotifier,
) {
    let engine = Engine::new(backend.as_ref(), catalog.as_ref(), paths);

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            WorkerCmd::Shutdown => break,

            WorkerCmd::RefreshAll {
                source,
                plan_opts,
                force_pending_reboot,
            } => {
                let system = collect_system_snapshot(backend.as_ref());
                let probes = probe_all_apps(&engine, catalog.as_ref());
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
                let status = engine.status().map_err(|e| e.to_string());

                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::AllRefreshed {
                        system,
                        probes,
                        plan: plan_res.map_err(|e| e.to_string()),
                        preflight,
                        doctor,
                        status,
                    },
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
                let probes = probe_all_apps(&engine, catalog.as_ref());
                let doctor = engine.doctor().map_err(|e| e.to_string());
                let status = engine.status().map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::ApplyFinished {
                        result,
                        probes,
                        doctor,
                        status,
                    },
                );
            }

            WorkerCmd::RefreshDoctor => {
                let result = engine.doctor().map_err(|e| e.to_string());
                emit(&evt_tx, &notifier, WorkerEvent::DoctorRefreshed { result });
            }

            WorkerCmd::DoctorFix { dry_run } => {
                let result = engine.doctor_fix(dry_run).map_err(|e| e.to_string());
                let doctor = engine.doctor().map_err(|e| e.to_string());
                let status = engine.status().map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::DoctorFixFinished {
                        result,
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
                let probes = probe_all_apps(&engine, catalog.as_ref());
                let doctor = engine.doctor().map_err(|e| e.to_string());
                let status = engine.status().map_err(|e| e.to_string());
                emit(
                    &evt_tx,
                    &notifier,
                    WorkerEvent::RollbackFinished {
                        result,
                        probes,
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
