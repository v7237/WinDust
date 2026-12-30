use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use windust_catalog::{AppCategory, AppEntry, Catalog, CatalogTrustState, Tier, WinGetSource};
use windust_winops::{
    InstallProbe, InstalledArtifact, RegValue, RestorePointOutcome, SystemBackend,
    format_command_line,
    ifeo::{format_ifeo_debugger_value, ifeo_debugger_key},
};

use crate::doctor::{DoctorFixReport, DoctorReport};
use crate::error::CoreError;
use crate::journal::{JournalEntry, JournalSession, JournalStore};
use crate::live_state::LiveStateSnapshot;
use crate::paths::WinDustPaths;
use crate::planner::{
    ExecutionPlan, PlanOptions, PlanSource, PlanStep, build_plan, probe_app_across_providers,
};
use crate::prefetch::prefetch_plan_artifacts;
use crate::preflight::{
    DEFAULT_MIN_FREE_DISK_BYTES, PreflightOptions, PreflightReport, run_preflight,
    uac_blocking_report,
};
use crate::{RollbackTarget, SessionKind, SessionStatus};

/// Options controlling `Engine::apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ApplyOptions {
    pub dry_run: bool,
    pub keep_partial: bool,
    pub force_pending_reboot: bool,
    pub min_free_disk_bytes: Option<u64>,
}

/// Summary returned by `Engine::apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyReport {
    pub dry_run: bool,
    pub session_id: Option<String>,
    pub status: SessionStatus,
    pub preflight: PreflightReport,
    pub steps_executed: usize,
    pub entries_recorded: usize,
    pub warnings: Vec<String>,
    pub suggests_default_apps: bool,
    pub prefetched_apps: Vec<String>,
    pub reused_cached_apps: Vec<String>,
    pub plan: ExecutionPlan,
}

/// Single planned or executed rollback action for human/JSON reporting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackActionSummary {
    pub session_id: String,
    pub kind: String,
    pub detail: String,
    pub skipped: bool,
}

/// Summary returned by `Engine::rollback`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackReport {
    pub dry_run: bool,
    pub reverted_sessions: Vec<String>,
    pub actions: Vec<RollbackActionSummary>,
    pub skipped_preexisting: Vec<String>,
    pub warnings: Vec<String>,
}

/// Compact summary of a journal session for `status` and TUI history views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub created_at: DateTime<Utc>,
    pub profile_name: String,
    pub session_kind: SessionKind,
    pub parent_apply_session_id: Option<String>,
    pub status: SessionStatus,
    pub entry_count: usize,
    pub warning_count: usize,
}

impl From<&JournalSession> for SessionSummary {
    fn from(session: &JournalSession) -> Self {
        Self {
            id: session.id.clone(),
            created_at: session.created_at,
            profile_name: session.profile_name.clone(),
            session_kind: session.session_kind,
            parent_apply_session_id: session.parent_apply_session_id.clone(),
            status: session.status,
            entry_count: session.entries.len(),
            warning_count: session.warnings.len(),
        }
    }
}

/// Live status of an application recorded in active WinDust sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedAppStatus {
    pub app_id: String,
    pub provider: String,
    pub preexisting: bool,
    pub probe: InstallProbe,
    pub session_id: String,
}

/// Read-only overview produced by `Engine::status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReport {
    pub paths: WinDustPaths,
    pub active_sessions: Vec<SessionSummary>,
    pub history: Vec<SessionSummary>,
    pub managed_apps: Vec<ManagedAppStatus>,
    pub preflight: PreflightReport,
}

/// Main transactional orchestrator for planning, pre-flight, prefetch, apply, rollback, status, and doctor.
pub struct Engine<'a> {
    backend: &'a dyn SystemBackend,
    catalog: &'a Catalog,
    paths: WinDustPaths,
    journal: JournalStore,
}

impl<'a> Engine<'a> {
    /// Creates a new `Engine` bound to a `SystemBackend`, `Catalog`, and `WinDustPaths`.
    #[must_use]
    pub fn new(backend: &'a dyn SystemBackend, catalog: &'a Catalog, paths: WinDustPaths) -> Self {
        let journal = JournalStore::new(paths.journal.clone());
        Self {
            backend,
            catalog,
            paths,
            journal,
        }
    }

    #[must_use]
    pub fn backend(&self) -> &'a dyn SystemBackend {
        self.backend
    }

    #[must_use]
    pub fn catalog(&self) -> &'a Catalog {
        self.catalog
    }

    #[must_use]
    pub fn paths(&self) -> &WinDustPaths {
        &self.paths
    }

    #[must_use]
    pub fn journal(&self) -> &JournalStore {
        &self.journal
    }

    /// Probes the current installation state of an app across all supporting providers (read-only).
    #[must_use]
    pub fn probe_app(&self, app: &AppEntry) -> InstallProbe {
        probe_app_across_providers(app, self.backend, &self.paths)
    }

    /// Builds a deterministic `ExecutionPlan` without mutating the OS.
    pub fn plan(
        &self,
        source: &PlanSource,
        options: &PlanOptions,
    ) -> Result<ExecutionPlan, CoreError> {
        build_plan(source, options, self.catalog, self.backend, &self.paths)
    }

    /// Runs read-only pre-flight checks for an optional plan.
    #[must_use]
    pub fn preflight(
        &self,
        plan: Option<&ExecutionPlan>,
        options: PreflightOptions,
    ) -> PreflightReport {
        run_preflight(plan, self.backend, &self.paths, options)
    }

    /// Executes an `ExecutionPlan` transactionally with pre-flight, prefetch + SHA-256,
    /// Write-Ahead atomic journal persistence, and automatic LIFO rollback on failure.
    pub fn apply(
        &self,
        plan: &ExecutionPlan,
        options: &ApplyOptions,
    ) -> Result<ApplyReport, CoreError> {
        let preflight = run_preflight(
            Some(plan),
            self.backend,
            &self.paths,
            PreflightOptions {
                dry_run: options.dry_run,
                force_pending_reboot: options.force_pending_reboot,
                min_free_disk_bytes: options
                    .min_free_disk_bytes
                    .unwrap_or(DEFAULT_MIN_FREE_DISK_BYTES),
            },
        );

        // In --dry-run mode: perform ZERO OS mutations, ZERO downloads, and create ZERO journal files.
        if options.dry_run {
            return Ok(ApplyReport {
                dry_run: true,
                session_id: None,
                status: SessionStatus::Applied,
                preflight,
                steps_executed: 0,
                entries_recorded: 0,
                warnings: plan.warnings.clone(),
                suggests_default_apps: plan.suggests_default_apps,
                prefetched_apps: Vec::new(),
                reused_cached_apps: Vec::new(),
                plan: plan.clone(),
            });
        }

        if preflight.has_blocking() {
            return Err(CoreError::PreflightBlocked(Box::new(preflight)));
        }

        // Prefetch and SHA-256 verify ALL github_release artifacts BEFORE any OS mutation.
        let prefetched = prefetch_plan_artifacts(plan, self.catalog, self.backend, &self.paths)?;

        self.paths.ensure_dirs()?;

        let mut session = JournalSession::new(&plan.profile_name, SessionKind::Apply, None);
        session.warnings.extend(plan.warnings.iter().cloned());
        self.journal.save_atomic(&session)?;

        let mut resolved_app_dirs: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut steps_executed = 0usize;

        for step in &plan.steps {
            let step_result = self.execute_step(
                step,
                &mut session,
                &prefetched.artifacts,
                &mut resolved_app_dirs,
            );
            match step_result {
                Ok(()) => {
                    steps_executed += 1;
                }
                Err(err) => {
                    let step_label = step.label();
                    let err_msg = err.to_string();
                    if options.keep_partial {
                        session.status = SessionStatus::PartialFailed;
                        session.warnings.push(format!(
                            "Step '{step_label}' failed (kept partial): {err_msg}"
                        ));
                        let _ = self.journal.save_atomic(&session);
                        return Err(CoreError::ApplyFailed {
                            step: step_label,
                            error: err_msg,
                            auto_rolled_back: false,
                            rollback_errors: Vec::new(),
                            session_id: session.id,
                        });
                    }

                    let mut rollback_errors = Vec::new();
                    let mut skipped = Vec::new();
                    let mut actions = Vec::new();
                    let mut uninstalled_apps = HashSet::new();
                    self.revert_session_entries(
                        &session,
                        &mut actions,
                        &mut skipped,
                        &mut uninstalled_apps,
                        &mut rollback_errors,
                    );

                    session.status = if rollback_errors.is_empty() {
                        SessionStatus::RolledBack
                    } else {
                        SessionStatus::PartialFailed
                    };
                    session.warnings.push(format!(
                        "Step '{step_label}' failed; auto-rollback completed with {} error(s): {err_msg}",
                        rollback_errors.len()
                    ));
                    let _ = self.journal.save_atomic(&session);

                    return Err(CoreError::ApplyFailed {
                        step: step_label,
                        error: err_msg,
                        auto_rolled_back: rollback_errors.is_empty(),
                        rollback_errors,
                        session_id: session.id,
                    });
                }
            }
        }

        session.status = SessionStatus::Applied;
        self.journal.save_atomic(&session)?;

        Ok(ApplyReport {
            dry_run: false,
            session_id: Some(session.id),
            status: session.status,
            preflight,
            steps_executed,
            entries_recorded: session.entries.len(),
            warnings: session.warnings,
            suggests_default_apps: plan.suggests_default_apps,
            prefetched_apps: prefetched.downloaded,
            reused_cached_apps: prefetched.reused_from_cache,
            plan: plan.clone(),
        })
    }

    /// Reverts active sessions according to `RollbackTarget` in strict LIFO order.
    ///
    /// - `RollbackTarget::Last` reverts the latest active `Apply` session PLUS any
    ///   subsequent dependent `Repair` sessions (`parent_apply_session_id`), always
    ///   restoring the original pre-Apply `prior` state.
    /// - `RollbackTarget::Session(id)` reverts that session (and dependent `Repair`
    ///   sessions if it is an `Apply` session).
    /// - `RollbackTarget::All` reverts every active session in strict LIFO order.
    /// - NEVER uninstalls packages with `preexisting == true` or `already_present_at_install_time == true`.
    pub fn rollback(
        &self,
        target: RollbackTarget,
        dry_run: bool,
    ) -> Result<RollbackReport, CoreError> {
        let all_sessions = self.journal.list_sessions()?;
        let selections = select_sessions_for_rollback(&all_sessions, &target)?;

        if selections.is_empty() {
            return Err(CoreError::NoActiveSessions);
        }

        // Granular UAC check: require Admin only when reverting HKLM/SCM/IFEO in non-dry-run mode.
        let requires_admin = selections
            .iter()
            .any(|sel| !sel.skip_entry_reversal && sel.session.rollback_requires_admin());
        if !dry_run && requires_admin {
            let elevated = self.backend.inspector().is_elevated()?;
            if !elevated {
                return Err(CoreError::PreflightBlocked(Box::new(uac_blocking_report(
                    "rollback",
                ))));
            }
        }

        let mut actions = Vec::new();
        let mut skipped_preexisting = Vec::new();
        let mut reverted_sessions = Vec::new();
        let mut warnings = Vec::new();

        if dry_run {
            for sel in &selections {
                reverted_sessions.push(sel.session.id.clone());
                if sel.skip_entry_reversal {
                    actions.push(RollbackActionSummary {
                        session_id: sel.session.id.clone(),
                        kind: "repair_session".to_owned(),
                        detail: "mark dependent repair session rolled back without re-writing degraded post-drift prior values".to_owned(),
                        skipped: true,
                    });
                    continue;
                }
                for entry in sel.session.entries.iter().rev() {
                    let (summary, was_preexisting) =
                        describe_rollback_entry(&sel.session.id, entry);
                    if let Some(app_id) = was_preexisting {
                        skipped_preexisting.push(app_id);
                    }
                    actions.push(summary);
                }
            }
            return Ok(RollbackReport {
                dry_run: true,
                reverted_sessions,
                actions,
                skipped_preexisting,
                warnings,
            });
        }

        let mut uninstalled_apps = HashSet::new();
        for mut sel in selections {
            if sel.skip_entry_reversal {
                // Dependent Repair session: mark RolledBack WITHOUT writing its degraded post-drift
                // `prior` values onto the system so the anchor Apply restores original pre-Apply state
                // directly without corrupting any earlier still-active Apply session.
                actions.push(RollbackActionSummary {
                    session_id: sel.session.id.clone(),
                    kind: "repair_session".to_owned(),
                    detail: "mark dependent repair session rolled back without re-writing degraded post-drift prior values".to_owned(),
                    skipped: true,
                });
                sel.session.status = SessionStatus::RolledBack;
                self.journal.save_atomic(&sel.session)?;
                reverted_sessions.push(sel.session.id);
                continue;
            }

            let mut errors = Vec::new();
            self.revert_session_entries(
                &sel.session,
                &mut actions,
                &mut skipped_preexisting,
                &mut uninstalled_apps,
                &mut errors,
            );
            if !errors.is_empty() {
                sel.session.status = SessionStatus::PartialFailed;
                sel.session.warnings.push(format!(
                    "Rollback encountered {} error(s): {}",
                    errors.len(),
                    errors.join("; ")
                ));
                let _ = self.journal.save_atomic(&sel.session);
                return Err(CoreError::RollbackFailed {
                    session_id: sel.session.id,
                    errors,
                });
            }

            sel.session.status = SessionStatus::RolledBack;
            self.journal.save_atomic(&sel.session)?;
            reverted_sessions.push(sel.session.id);
        }

        if !skipped_preexisting.is_empty() {
            warnings.push(format!(
                "Preserved preexisting package(s) without uninstalling: {}",
                skipped_preexisting.join(", ")
            ));
        }

        Ok(RollbackReport {
            dry_run: false,
            reverted_sessions,
            actions,
            skipped_preexisting,
            warnings,
        })
    }

    /// Returns a read-only overview of active sessions, managed apps, journal history, and pre-flight status.
    pub fn status(&self) -> Result<StatusReport, CoreError> {
        let all_sessions = self.journal.list_sessions()?;
        let active: Vec<&JournalSession> = all_sessions.iter().filter(|s| s.is_active()).collect();

        let history: Vec<SessionSummary> = all_sessions.iter().map(SessionSummary::from).collect();
        let active_sessions: Vec<SessionSummary> =
            active.iter().copied().map(SessionSummary::from).collect();

        // Collect the latest active PackageInstall entry per app ID.
        let mut latest_app_record: BTreeMap<String, (String, bool, String)> = BTreeMap::new();
        for session in &active {
            for entry in &session.entries {
                if let JournalEntry::PackageInstall {
                    app_id,
                    provider,
                    preexisting,
                    installed_artifact,
                } = entry
                {
                    let effective_preexisting = *preexisting
                        || installed_artifact
                            .as_ref()
                            .is_some_and(|a| a.already_present_at_install_time);
                    latest_app_record.insert(
                        app_id.clone(),
                        (provider.clone(), effective_preexisting, session.id.clone()),
                    );
                }
            }
        }

        let mut managed_apps = Vec::with_capacity(latest_app_record.len());
        for (app_id, (provider, preexisting, session_id)) in latest_app_record {
            let probe = if let Some(app) = self.catalog.find_app(&app_id) {
                self.probe_app(app)
            } else {
                InstallProbe::NotInstalled
            };
            managed_apps.push(ManagedAppStatus {
                app_id,
                provider,
                preexisting,
                probe,
                session_id,
            });
        }

        let preflight = run_preflight(None, self.backend, &self.paths, PreflightOptions::default());

        Ok(StatusReport {
            paths: self.paths.clone(),
            active_sessions,
            history,
            managed_apps,
            preflight,
        })
    }

    /// Inspects live OS state against effective desired state from active sessions (read-only).
    pub fn doctor(&self) -> Result<DoctorReport, CoreError> {
        crate::doctor::run_doctor(self.backend, self.catalog, &self.paths, &self.journal)
    }

    /// Repairs only drifted items detected by `doctor()` and records a `SessionKind::Repair`
    /// journal linked to the latest active `Apply` session.
    pub fn doctor_fix(&self, dry_run: bool) -> Result<DoctorFixReport, CoreError> {
        crate::doctor::fix_drift(
            self.backend,
            self.catalog,
            &self.paths,
            &self.journal,
            dry_run,
        )
    }

    /// Inspects live OS state for all granular optimizations and catalog applications
    /// against active WinDust journal sessions (100% read-only: zero OS or journal mutations).
    pub fn inspect_live_state(
        &self,
        catalog_trust: CatalogTrustState,
    ) -> Result<LiveStateSnapshot, CoreError> {
        crate::live_state::inspect_live_state(
            self.backend,
            self.catalog,
            &self.paths,
            &self.journal,
            catalog_trust,
        )
    }

    /// Inspects live OS state for all granular optimizations, optionally probing catalog applications.
    pub fn inspect_live_state_with_probes(
        &self,
        catalog_trust: CatalogTrustState,
        include_app_probes: bool,
    ) -> Result<LiveStateSnapshot, CoreError> {
        crate::live_state::inspect_live_state_with_probes(
            self.backend,
            self.catalog,
            &self.paths,
            &self.journal,
            catalog_trust,
            include_app_probes,
        )
    }

    /// Exports a resolved [`ExecutionPlan`] as plain, auditable, deterministic PowerShell (`.ps1`).
    #[must_use]
    pub fn export_plan_ps1(&self, plan: &ExecutionPlan) -> String {
        crate::ps1_export::export_plan_to_powershell(plan, self.catalog)
    }

    fn execute_step(
        &self,
        step: &PlanStep,
        session: &mut JournalSession,
        prefetched: &BTreeMap<String, windust_winops::DownloadedFile>,
        resolved_app_dirs: &mut BTreeMap<String, PathBuf>,
    ) -> Result<(), CoreError> {
        match step {
            PlanStep::CreateRestorePoint { description } => {
                // Best-effort: NEVER fails and NEVER triggers auto-rollback!
                match self.backend.inspector().create_restore_point(description) {
                    RestorePointOutcome::Created { description } => {
                        session.entries.push(JournalEntry::RestorePoint {
                            description,
                            created: true,
                            reason: None,
                        });
                    }
                    RestorePointOutcome::SkippedBestEffort { reason } => {
                        session
                            .warnings
                            .push(format!("Restore point skipped (best-effort): {reason}"));
                        session.entries.push(JournalEntry::RestorePoint {
                            description: description.clone(),
                            created: false,
                            reason: Some(reason),
                        });
                    }
                }
                self.journal.save_atomic(session)?;
                Ok(())
            }

            PlanStep::InstallApp {
                app_id, provider, ..
            } => {
                let app = self.catalog.find_app(app_id).ok_or_else(|| {
                    CoreError::InvalidPlan(format!("app '{app_id}' not found in catalog"))
                })?;
                let prov = self.backend.provider(provider.as_str()).ok_or_else(|| {
                    CoreError::WinOps(windust_winops::WinOpsError::ProviderUnavailable(
                        provider.as_str().to_owned(),
                    ))
                })?;

                match prov.probe(app, &self.paths.apps)? {
                    InstallProbe::Preexisting { executable_path } => {
                        if let Some(dir) = executable_path.as_deref().and_then(|p| p.parent()) {
                            resolved_app_dirs.insert(app.id.clone(), dir.to_path_buf());
                        }
                        session.entries.push(JournalEntry::PackageInstall {
                            app_id: app.id.clone(),
                            provider: provider.as_str().to_owned(),
                            preexisting: true,
                            installed_artifact: None,
                        });
                        self.journal.save_atomic(session)?;
                        Ok(())
                    }
                    InstallProbe::ManagedByWinDust { install_dir, .. } => {
                        resolved_app_dirs.insert(app.id.clone(), install_dir);
                        // Already present prior to this session: mark preexisting so rolling back
                        // this session does not delete an earlier session's installation.
                        session.entries.push(JournalEntry::PackageInstall {
                            app_id: app.id.clone(),
                            provider: provider.as_str().to_owned(),
                            preexisting: true,
                            installed_artifact: None,
                        });
                        self.journal.save_atomic(session)?;
                        Ok(())
                    }
                    InstallProbe::NotInstalled => {
                        // Write-Ahead: persist intent before invoking package provider.
                        session.entries.push(JournalEntry::PackageInstall {
                            app_id: app.id.clone(),
                            provider: provider.as_str().to_owned(),
                            preexisting: false,
                            installed_artifact: None,
                        });
                        self.journal.save_atomic(session)?;

                        let staged = prefetched.get(&app.id);
                        let artifact = prov.install(app, &self.paths.apps, staged)?;

                        if let Some(dir) = &artifact.install_dir {
                            resolved_app_dirs.insert(app.id.clone(), dir.clone());
                        } else if let Some(dir) =
                            artifact.executable_path.as_deref().and_then(|p| p.parent())
                        {
                            resolved_app_dirs.insert(app.id.clone(), dir.to_path_buf());
                        }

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
                        self.journal.save_atomic(session)?;
                        Ok(())
                    }
                }
            }

            PlanStep::ApplyIfeo {
                app_id,
                target_exe,
                launcher_relative_path,
            } => {
                let base_dir = resolved_app_dirs
                    .get(app_id)
                    .cloned()
                    .or_else(|| {
                        let app = self.catalog.find_app(app_id)?;
                        match self.probe_app(app) {
                            InstallProbe::ManagedByWinDust { install_dir, .. } => Some(install_dir),
                            InstallProbe::Preexisting {
                                executable_path: Some(exe),
                            } => exe.parent().map(PathBuf::from),
                            _ => None,
                        }
                    })
                    .unwrap_or_else(|| self.paths.app_dir(app_id));
                let launcher_path = base_dir.join(launcher_relative_path);
                if !self.backend.inspector().path_exists(&launcher_path) {
                    return Err(CoreError::WinOps(windust_winops::WinOpsError::InvalidPath(
                        format!(
                            "IFEO launcher binary does not exist on disk: {}",
                            launcher_path.display()
                        ),
                    )));
                }
                let key = ifeo_debugger_key(target_exe)?;
                let quoted_debugger = format_ifeo_debugger_value(&launcher_path)?;

                let prior_debugger = match self.backend.registry().read_value(&key)? {
                    Some(RegValue::String(s) | RegValue::ExpandString(s)) => Some(s),
                    Some(RegValue::Dword(v)) => Some(v.to_string()),
                    None => None,
                };

                session.entries.push(JournalEntry::IfeoChange {
                    target_exe: target_exe.clone(),
                    prior_debugger,
                    applied_debugger: quoted_debugger.clone(),
                });
                self.journal.save_atomic(session)?;

                self.backend
                    .registry()
                    .write_value(&key, &RegValue::String(quoted_debugger))?;
                Ok(())
            }

            PlanStep::ConfigureService {
                service_name,
                desired_start_type,
                desired_running,
                ..
            } => {
                let prior = self.backend.services().query_service(service_name)?;
                session.entries.push(JournalEntry::ServiceChange {
                    service: service_name.clone(),
                    prior_start_type: prior.start_type,
                    prior_running: prior.running,
                    applied_start_type: *desired_start_type,
                    applied_running: *desired_running,
                });
                self.journal.save_atomic(session)?;

                self.backend
                    .services()
                    .set_start_type(service_name, *desired_start_type)?;
                if *desired_running {
                    if !prior.running {
                        self.backend.services().start_service(service_name)?;
                    }
                } else if prior.running {
                    self.backend.services().stop_service(service_name)?;
                }
                Ok(())
            }

            PlanStep::ApplyOptimization { entries, .. } => {
                for policy in entries {
                    let prior = self.backend.registry().read_value(&policy.key)?;
                    session.entries.push(JournalEntry::RegistryChange {
                        key: policy.key.clone(),
                        prior,
                        applied: Some(policy.desired.clone()),
                        description: policy.description.clone(),
                    });
                    self.journal.save_atomic(session)?;

                    self.backend
                        .registry()
                        .write_value(&policy.key, &policy.desired)?;
                }
                Ok(())
            }

            PlanStep::ConfigureAutostart {
                app_id,
                run_value_name,
                relative_executable,
                args,
            } => {
                let base_dir = resolved_app_dirs
                    .get(app_id)
                    .cloned()
                    .unwrap_or_else(|| self.paths.app_dir(app_id));
                let exe_path = base_dir.join(relative_executable);
                let command_line = format_command_line(&exe_path, args)?;

                let prior_command = self.backend.autostart().read_run_entry(run_value_name)?;
                session.entries.push(JournalEntry::AutostartChange {
                    name: run_value_name.clone(),
                    prior_command,
                    applied_command: command_line.clone(),
                });
                self.journal.save_atomic(session)?;

                self.backend
                    .autostart()
                    .write_run_entry(run_value_name, &command_line)?;
                Ok(())
            }
        }
    }

    pub(crate) fn revert_session_entries(
        &self,
        session: &JournalSession,
        actions: &mut Vec<RollbackActionSummary>,
        skipped_preexisting: &mut Vec<String>,
        uninstalled_apps: &mut HashSet<String>,
        errors: &mut Vec<String>,
    ) {
        for entry in session.entries.iter().rev() {
            revert_single_entry(
                self.backend,
                self.catalog,
                &session.id,
                entry,
                actions,
                skipped_preexisting,
                uninstalled_apps,
                errors,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn revert_single_entry(
    backend: &dyn SystemBackend,
    catalog: &Catalog,
    session_id: &str,
    entry: &JournalEntry,
    actions: &mut Vec<RollbackActionSummary>,
    skipped_preexisting: &mut Vec<String>,
    uninstalled_apps: &mut HashSet<String>,
    errors: &mut Vec<String>,
) {
    match entry {
        JournalEntry::RegistryChange { key, prior, .. } => {
            let res = match prior {
                Some(val) => backend.registry().write_value(key, val),
                None => backend.registry().delete_value(key),
            };
            if let Err(err) = res {
                errors.push(format!(
                    "registry {:?}\\{}\\{}: {err}",
                    key.hive, key.path, key.name
                ));
            }
            actions.push(RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "registry".to_owned(),
                detail: format!("{:?}\\{}\\{} -> {:?}", key.hive, key.path, key.name, prior),
                skipped: false,
            });
        }

        JournalEntry::ServiceChange {
            service,
            prior_start_type,
            prior_running,
            ..
        } => {
            if let Err(err) = backend
                .services()
                .set_start_type(service, *prior_start_type)
            {
                errors.push(format!("service '{service}' set_start_type: {err}"));
            }
            let runtime_res = if *prior_running {
                backend.services().start_service(service)
            } else {
                backend.services().stop_service(service)
            };
            if let Err(err) = runtime_res {
                errors.push(format!("service '{service}' runtime restore: {err}"));
            }
            actions.push(RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "service".to_owned(),
                detail: format!(
                    "{service} -> start_type={prior_start_type:?}, running={prior_running}"
                ),
                skipped: false,
            });
        }

        JournalEntry::IfeoChange {
            target_exe,
            prior_debugger,
            ..
        } => {
            match ifeo_debugger_key(target_exe) {
                Ok(key) => {
                    let res = match prior_debugger {
                        Some(val) => backend
                            .registry()
                            .write_value(&key, &RegValue::String(val.clone())),
                        None => backend.registry().delete_value(&key),
                    };
                    if let Err(err) = res {
                        errors.push(format!("IFEO '{target_exe}': {err}"));
                    }
                }
                Err(err) => errors.push(format!("IFEO key '{target_exe}': {err}")),
            }
            actions.push(RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "ifeo".to_owned(),
                detail: format!("{target_exe} -> {:?}", prior_debugger),
                skipped: false,
            });
        }

        JournalEntry::PackageInstall {
            app_id,
            provider,
            preexisting,
            installed_artifact,
        } => {
            if *preexisting {
                skipped_preexisting.push(app_id.clone());
                actions.push(RollbackActionSummary {
                    session_id: session_id.to_owned(),
                    kind: "package".to_owned(),
                    detail: format!("skip preexisting app '{app_id}' ({provider})"),
                    skipped: true,
                });
                return;
            }

            let Some(artifact) = installed_artifact else {
                actions.push(RollbackActionSummary {
                    session_id: session_id.to_owned(),
                    kind: "package".to_owned(),
                    detail: format!("skip uncommitted app install '{app_id}' ({provider})"),
                    skipped: true,
                });
                return;
            };

            if artifact.already_present_at_install_time {
                skipped_preexisting.push(app_id.clone());
                actions.push(RollbackActionSummary {
                    session_id: session_id.to_owned(),
                    kind: "package".to_owned(),
                    detail: format!(
                        "skip already-present app '{app_id}' ({provider}, 0x8A15002B/preexisting)"
                    ),
                    skipped: true,
                });
                return;
            }

            if !uninstalled_apps.insert(app_id.clone()) {
                actions.push(RollbackActionSummary {
                    session_id: session_id.to_owned(),
                    kind: "package".to_owned(),
                    detail: format!("skip already-uninstalled app '{app_id}' ({provider})"),
                    skipped: true,
                });
                return;
            }

            let app_entry = catalog
                .find_app(app_id)
                .cloned()
                .unwrap_or_else(|| synthetic_app_entry_for_rollback(app_id, artifact));

            match backend.provider(provider) {
                Some(prov) => {
                    if let Err(err) = prov.uninstall(&app_entry, artifact) {
                        errors.push(format!("uninstall '{app_id}' via '{provider}': {err}"));
                    }
                }
                None => {
                    errors.push(format!(
                        "provider '{provider}' unavailable to uninstall '{app_id}'"
                    ));
                }
            }
            actions.push(RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "package".to_owned(),
                detail: format!("uninstall '{app_id}' via '{provider}'"),
                skipped: false,
            });
        }

        JournalEntry::AutostartChange {
            name,
            prior_command,
            ..
        } => {
            let res = match prior_command {
                Some(cmd) => backend.autostart().write_raw_run_entry(name, cmd),
                None => backend.autostart().delete_run_entry(name),
            };
            if let Err(err) = res {
                errors.push(format!("autostart '{name}': {err}"));
            }
            actions.push(RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "autostart".to_owned(),
                detail: format!("{name} -> {:?}", prior_command),
                skipped: false,
            });
        }

        JournalEntry::RestorePoint { description, .. } => {
            actions.push(RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "restore_point".to_owned(),
                detail: format!("preserve restore point record ({description})"),
                skipped: true,
            });
        }
    }
}

fn describe_rollback_entry(
    session_id: &str,
    entry: &JournalEntry,
) -> (RollbackActionSummary, Option<String>) {
    match entry {
        JournalEntry::RegistryChange { key, prior, .. } => (
            RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "registry".to_owned(),
                detail: format!("{:?}\\{}\\{} -> {:?}", key.hive, key.path, key.name, prior),
                skipped: false,
            },
            None,
        ),
        JournalEntry::ServiceChange {
            service,
            prior_start_type,
            prior_running,
            ..
        } => (
            RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "service".to_owned(),
                detail: format!(
                    "{service} -> start_type={prior_start_type:?}, running={prior_running}"
                ),
                skipped: false,
            },
            None,
        ),
        JournalEntry::IfeoChange {
            target_exe,
            prior_debugger,
            ..
        } => (
            RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "ifeo".to_owned(),
                detail: format!("{target_exe} -> {:?}", prior_debugger),
                skipped: false,
            },
            None,
        ),
        JournalEntry::PackageInstall {
            app_id,
            provider,
            preexisting,
            installed_artifact,
        } => {
            let is_protected = *preexisting
                || installed_artifact
                    .as_ref()
                    .is_some_and(|a| a.already_present_at_install_time);
            if is_protected {
                (
                    RollbackActionSummary {
                        session_id: session_id.to_owned(),
                        kind: "package".to_owned(),
                        detail: format!("skip preexisting app '{app_id}' ({provider})"),
                        skipped: true,
                    },
                    Some(app_id.clone()),
                )
            } else if installed_artifact.is_none() {
                (
                    RollbackActionSummary {
                        session_id: session_id.to_owned(),
                        kind: "package".to_owned(),
                        detail: format!("skip uncommitted app install '{app_id}' ({provider})"),
                        skipped: true,
                    },
                    None,
                )
            } else {
                (
                    RollbackActionSummary {
                        session_id: session_id.to_owned(),
                        kind: "package".to_owned(),
                        detail: format!("uninstall '{app_id}' via '{provider}'"),
                        skipped: false,
                    },
                    None,
                )
            }
        }
        JournalEntry::AutostartChange {
            name,
            prior_command,
            ..
        } => (
            RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "autostart".to_owned(),
                detail: format!("{name} -> {:?}", prior_command),
                skipped: false,
            },
            None,
        ),
        JournalEntry::RestorePoint { description, .. } => (
            RollbackActionSummary {
                session_id: session_id.to_owned(),
                kind: "restore_point".to_owned(),
                detail: format!("preserve restore point record ({description})"),
                skipped: true,
            },
            None,
        ),
    }
}

struct RollbackSelection {
    session: JournalSession,
    /// When true, mark the dependent `Repair` session `RolledBack` without re-writing
    /// its post-drift `prior` values onto the OS.
    skip_entry_reversal: bool,
}

/// Selects active sessions to revert in strict LIFO order (newest first).
fn select_sessions_for_rollback(
    chronological_sessions: &[JournalSession],
    target: &RollbackTarget,
) -> Result<Vec<RollbackSelection>, CoreError> {
    match target {
        RollbackTarget::All => {
            let active_apply_ids: HashSet<&str> = chronological_sessions
                .iter()
                .filter(|s| s.is_active() && s.session_kind == SessionKind::Apply)
                .map(|s| s.id.as_str())
                .collect();

            let active: Vec<RollbackSelection> = chronological_sessions
                .iter()
                .rev()
                .filter(|s| s.is_active())
                .map(|s| {
                    let dependent_repair = s.session_kind == SessionKind::Repair
                        && s.parent_apply_session_id
                            .as_deref()
                            .is_some_and(|pid| active_apply_ids.contains(pid));
                    RollbackSelection {
                        session: s.clone(),
                        skip_entry_reversal: dependent_repair,
                    }
                })
                .collect();
            Ok(active)
        }

        RollbackTarget::Last => {
            // Find the latest active Apply session; if none exists, fall back to latest active Repair.
            let anchor = chronological_sessions
                .iter()
                .rev()
                .find(|s| s.is_active() && s.session_kind == SessionKind::Apply)
                .or_else(|| chronological_sessions.iter().rev().find(|s| s.is_active()));

            let Some(anchor) = anchor else {
                return Ok(Vec::new());
            };

            Ok(collect_session_and_dependents_lifo(
                chronological_sessions,
                anchor,
            ))
        }

        RollbackTarget::Session(id) => {
            let target_session = chronological_sessions
                .iter()
                .find(|s| &s.id == id)
                .ok_or_else(|| CoreError::SessionNotFound(id.clone()))?;

            if !target_session.is_active() {
                return Err(CoreError::InvalidPlan(format!(
                    "session '{id}' is already {:?}",
                    target_session.status
                )));
            }

            Ok(collect_session_and_dependents_lifo(
                chronological_sessions,
                target_session,
            ))
        }
    }
}

fn collect_session_and_dependents_lifo(
    chronological_sessions: &[JournalSession],
    anchor: &JournalSession,
) -> Vec<RollbackSelection> {
    let mut selected = Vec::new();
    let mut seen = HashSet::new();

    // Dependent active Repair sessions linked to this Apply session are marked RolledBack
    // WITHOUT re-writing their post-drift `prior` values; the anchor Apply then restores
    // its original pre-Apply `prior` values cleanly without corrupting earlier Apply sessions.
    if anchor.session_kind == SessionKind::Apply {
        for session in chronological_sessions.iter().rev() {
            if session.is_active()
                && session.session_kind == SessionKind::Repair
                && session.parent_apply_session_id.as_deref() == Some(anchor.id.as_str())
                && seen.insert(session.id.clone())
            {
                selected.push(RollbackSelection {
                    session: session.clone(),
                    skip_entry_reversal: true,
                });
            }
        }
    }

    if seen.insert(anchor.id.clone()) {
        selected.push(RollbackSelection {
            session: anchor.clone(),
            skip_entry_reversal: false,
        });
    }

    selected
}

fn synthetic_app_entry_for_rollback(app_id: &str, artifact: &InstalledArtifact) -> AppEntry {
    AppEntry {
        id: app_id.to_owned(),
        name: app_id.to_owned(),
        description: String::new(),
        tier: Tier::Stable,
        category: AppCategory::HardwareUtility,
        homepage: String::new(),
        license: String::new(),
        author: String::new(),
        github_repo: None,
        github_stars: None,
        stack: String::new(),
        rank: 1,
        impact_note: String::new(),
        replaces: None,
        winget: artifact.winget_id.as_ref().map(|id| WinGetSource {
            id: id.clone(),
            notes: None,
        }),
        github_release: None,
        suggests_default_apps: false,
        autostart: None,
        ifeo: None,
    }
}
