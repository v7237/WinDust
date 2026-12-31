use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::Serialize;
use windust_catalog::{
    Catalog, CatalogError, CatalogSyncConfig, CatalogTrustState, LoadedCatalog, Tier,
    UserProfileFile, cached_catalog_path, cached_signature_path, load_user_profile,
    save_user_profile, sync_catalog, user_profile_from_builtin, validate_user_profile,
};
use windust_core::i18n::{self, Lang};
use windust_core::{
    ApplyOptions, ApplyReport, CheckSeverity, CoreError, DoctorFixReport, DoctorReport,
    DriftGuardConfig, DriftGuardStatus, DriftItem, Engine, ExecutionPlan, ExportFormat,
    LiveItemState, LiveStateSnapshot, MaintenanceTaskInfo, PlanOptions, PlanSource, PlanStep,
    PreflightOptions, PreflightReport, RollbackReport, SessionKind, SessionStatus, StatusReport,
    UnattendConfig, UnattendWindustSource, UpgradeOptions, UpgradeReport, UpgradeStatus,
    WinDustPaths, export_plan_to_powershell, generate_autounattend_xml, write_autounattend_xml,
};
use windust_winops::{
    InstallProbe, MaintenanceLogEvent, MaintenanceResult, RegValue, SystemBackend, WinOpsError,
};

use crate::cli::{
    ApplyArgs, CatalogArgs, CatalogCommands, CatalogStatusArgs, CatalogSyncArgs, Commands,
    DEFAULT_PROFILE, DoctorArgs, DriftGuardArgs, DriftGuardCommands, DriftGuardInstallArgs,
    DriftGuardRemoveArgs, DriftGuardStatusArgs, ExportArgs, MaintainAction, MaintainArgs, PlanArgs,
    RollbackArgs, StatusArgs, UnattendArgs, UnattendCommands, UnattendGenerateArgs, UpgradeArgs,
};

/// Process exit codes for clear CLI automation and scripting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCode {
    Success = 0,
    GeneralError = 1,
    ValidationOrPlanError = 2,
    PreflightOrUacBlocked = 3,
    PrefetchOrIntegrityError = 4,
    TransactionFailed = 5,
}

impl ExitCode {
    #[must_use]
    pub const fn as_i32(self) -> i32 {
        self as i32
    }
}

/// Structured CLI error pairing a human-readable message with a deterministic exit code.
#[derive(Debug)]
pub struct CliError {
    pub code: ExitCode,
    pub message: String,
    pub hint: Option<String>,
}

impl CliError {
    #[must_use]
    pub fn new(code: ExitCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
        }
    }

    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Formats the error cleanly for stderr output.
    pub fn write_stderr(&self, err: &mut dyn Write) {
        let _ = writeln!(err, "Error: {}", self.message);
        if let Some(hint) = &self.hint {
            let _ = writeln!(err, "Hint: {hint}");
        }
    }
}

impl From<CatalogError> for CliError {
    fn from(err: CatalogError) -> Self {
        match &err {
            CatalogError::SignatureVerification(_)
            | CatalogError::SyncUrlRejected(_)
            | CatalogError::PayloadTooLarge { .. } => Self::new(
                ExitCode::PrefetchOrIntegrityError,
                format!("Catalog trust/security verification failed: {err}"),
            )
            .with_hint(
                "Cache was left untouched and WinDust continues using the verified embedded catalog offline.",
            ),
            CatalogError::SyncNetwork(_) => {
                Self::new(ExitCode::GeneralError, format!("Catalog sync failed: {err}")).with_hint(
                    "Check network access to github.com / raw.githubusercontent.com. WinDust continues working offline with its embedded catalog.",
                )
            }
            _ => Self::new(ExitCode::ValidationOrPlanError, err.to_string()).with_hint(
                "Verify your catalog.toml or profile.toml syntax, GitHub HTTPS URLs, and 64-hex SHA-256 digests.",
            ),
        }
    }
}

fn cli_error_from_winops(err: &WinOpsError) -> CliError {
    match err {
        WinOpsError::Sha256Mismatch { .. }
        | WinOpsError::DownloadRejected { .. }
        | WinOpsError::DownloadTooLarge { .. }
        | WinOpsError::ZipSlipDetected(_) => CliError::new(
            ExitCode::PrefetchOrIntegrityError,
            format!("Security/integrity check failed: {err}"),
        )
        .with_hint("Zero OS changes were made. Verify the catalog SHA-256 hash and asset URL."),
        WinOpsError::AccessDenied(_) => CliError::new(
            ExitCode::PreflightOrUacBlocked,
            format!("Access denied: {err}"),
        )
        .with_hint("Re-run from an elevated Administrator terminal."),
        WinOpsError::FileLocked(_) => CliError::new(
            ExitCode::TransactionFailed,
            format!("File locked by a running process: {err}"),
        )
        .with_hint("Close the running application and retry the command."),
        WinOpsError::TaskNamespaceViolation(_) => {
            CliError::new(ExitCode::ValidationOrPlanError, err.to_string()).with_hint(
                "WinDust only creates or removes scheduled tasks strictly inside the \\WinDust\\ namespace.",
            )
        }
        _ => CliError::new(ExitCode::GeneralError, err.to_string()),
    }
}

impl From<WinOpsError> for CliError {
    fn from(err: WinOpsError) -> Self {
        cli_error_from_winops(&err)
    }
}

impl From<CoreError> for CliError {
    fn from(err: CoreError) -> Self {
        match &err {
            CoreError::Catalog(_) => Self::new(ExitCode::ValidationOrPlanError, err.to_string())
                .with_hint(
                    "Verify the profile ID (`safe-debloat`, `stable`, `performance`, `rust-edge`) or your catalog/profile TOML syntax.",
                ),
            CoreError::InvalidPlan(_) | CoreError::InvalidSessionId(_) => {
                Self::new(ExitCode::ValidationOrPlanError, err.to_string())
            }
            CoreError::Tier1NotAllowed(_) => Self::new(
                ExitCode::ValidationOrPlanError,
                err.to_string(),
            )
            .with_hint(
                "Re-run with --allow-tier1 to opt in to Tier 1 actions (Appx removal requires online Microsoft Store/WinGet for rollback; Optional Features may require a reboot).",
            ),
            CoreError::EditionUnsupported(_) => Self::new(
                ExitCode::PreflightOrUacBlocked,
                err.to_string(),
            )
            .with_hint(
                "WUfB Security-Only, Windows Sandbox, and Hyper-V require Windows 11 Pro, Enterprise, or Education (WSL2 remains supported on Windows 11 Home).",
            ),
            CoreError::PreflightBlocked(report) => {
                let mut hints = Vec::new();
                if report
                    .blocking_checks()
                    .iter()
                    .any(|c| c.id == "uac_privileges")
                {
                    hints.push(
                        "Re-run from an elevated Administrator terminal, or pass --dry-run to preview without UAC.",
                    );
                }
                if report
                    .blocking_checks()
                    .iter()
                    .any(|c| c.id == "pending_reboot")
                {
                    hints.push(
                        "Reboot Windows first, or pass --force-pending-reboot to proceed anyway.",
                    );
                }
                if report
                    .blocking_checks()
                    .iter()
                    .any(|c| c.id == "windows_build")
                {
                    hints.push("WinDust requires Windows 11 (build >= 22000).");
                }
                if report
                    .blocking_checks()
                    .iter()
                    .any(|c| c.id == "windows_edition")
                {
                    hints.push(
                        "WUfB Security-Only, Windows Sandbox, and Hyper-V require Windows 11 Pro/Enterprise/Education (WSL2 remains supported on Windows 11 Home).",
                    );
                }
                if report
                    .blocking_checks()
                    .iter()
                    .any(|c| c.id == "disk_space")
                {
                    hints.push("Free up disk space on the target drive and retry.");
                }
                if report
                    .blocking_checks()
                    .iter()
                    .any(|c| c.id == "winget_availability")
                {
                    hints.push(
                        "Install or repair Microsoft App Installer (WinGet), or remove WinGet-only apps from your profile.",
                    );
                }
                let mut cli_err = Self::new(ExitCode::PreflightOrUacBlocked, err.to_string());
                if !hints.is_empty() {
                    cli_err = cli_err.with_hint(hints.join(" "));
                }
                cli_err
            }
            CoreError::PrefetchFailed { app_id, source } => {
                let detail = match source {
                    WinOpsError::Sha256Mismatch { expected, actual } => format!(
                        "SHA-256 integrity mismatch for '{app_id}' (expected {expected}, got {actual}). Aborted with 0 OS mutations."
                    ),
                    WinOpsError::DownloadRejected { url, reason } => format!(
                        "Download security policy rejected '{app_id}' ({url}): {reason}. Aborted with 0 OS mutations."
                    ),
                    WinOpsError::DownloadTooLarge { url, max_bytes } => format!(
                        "Download for '{app_id}' ({url}) exceeded max size ({max_bytes} bytes). Aborted with 0 OS mutations."
                    ),
                    other => format!(
                        "Prefetch failed for '{app_id}': {other}. Aborted with 0 OS mutations."
                    ),
                };
                Self::new(ExitCode::PrefetchOrIntegrityError, detail).with_hint(
                    "Check network access to github.com and run scripts/verify-catalog.ps1 to audit hashes.",
                )
            }
            CoreError::ApplyFailed {
                step,
                error,
                auto_rolled_back,
                rollback_errors,
                session_id,
            } => {
                let msg = if *auto_rolled_back {
                    format!(
                        "Apply failed at step '{step}': {error}\nAutomatic LIFO rollback SUCCEEDED (session {session_id}); system state was restored."
                    )
                } else if rollback_errors.is_empty() {
                    format!(
                        "Apply failed at step '{step}': {error}\nPartial changes were kept (--keep-partial) under session {session_id}."
                    )
                } else {
                    format!(
                        "Apply failed at step '{step}': {error}\nAuto-rollback for session {session_id} reported errors: {}",
                        rollback_errors.join("; ")
                    )
                };
                let hint = if *auto_rolled_back {
                    "Review the failing step above and re-run after fixing the cause.".to_owned()
                } else {
                    format!(
                        "Run `windust rollback --session {session_id}` to clean up remaining partial changes."
                    )
                };
                Self::new(ExitCode::TransactionFailed, msg).with_hint(hint)
            }
            CoreError::RollbackFailed { session_id, errors } => Self::new(
                ExitCode::TransactionFailed,
                format!(
                    "Rollback failed for session '{session_id}': {}",
                    errors.join("; ")
                ),
            )
            .with_hint("Ensure you are running elevated if reverting HKLM/SCM/IFEO entries."),
            CoreError::NoActiveSessions => {
                Self::new(ExitCode::ValidationOrPlanError, err.to_string()).with_hint(
                    "Apply a profile first (e.g. `windust apply --profile stable`) or run `windust status` to inspect history.",
                )
            }
            CoreError::SessionNotFound(_) => {
                Self::new(ExitCode::ValidationOrPlanError, err.to_string())
            }
            CoreError::WinOps(winops_err) => cli_error_from_winops(winops_err),
            _ => Self::new(ExitCode::GeneralError, err.to_string()),
        }
    }
}

/// JSON envelope returned by `windust plan --json`.
#[derive(Debug, Clone, Serialize)]
pub struct PlanJsonOutput {
    pub plan: ExecutionPlan,
    pub preflight: PreflightReport,
}

/// Concise Live State optimization counts included in `windust status` (text and `--json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LiveStateSummary {
    pub total: usize,
    pub windows_default: usize,
    pub windust_applied: usize,
    pub user_custom: usize,
    pub drifted: usize,
}

impl LiveStateSummary {
    #[must_use]
    pub fn from_snapshot(snapshot: &LiveStateSnapshot) -> Self {
        Self {
            total: snapshot.optimizations.len(),
            windows_default: snapshot.count_by_state(LiveItemState::WindowsDefault),
            windust_applied: snapshot.count_by_state(LiveItemState::WinDustApplied),
            user_custom: snapshot.count_by_state(LiveItemState::UserCustom),
            drifted: snapshot.count_by_state(LiveItemState::Drifted),
        }
    }
}

/// JSON envelope returned by `windust status --json`.
///
/// Flattens [`StatusReport`] to preserve all existing top-level JSON fields while adding
/// `catalog_trust`, `catalog_fallback_reason`, and `live_state_summary`.
#[derive(Debug, Clone, Serialize)]
pub struct StatusJsonOutput {
    #[serde(flatten)]
    pub report: StatusReport,
    pub catalog_trust: CatalogTrustState,
    pub catalog_fallback_reason: Option<String>,
    pub live_state_summary: LiveStateSummary,
    pub drift_guard: DriftGuardStatus,
}

/// JSON envelope returned by `windust maintain list --json`.
#[derive(Debug, Clone, Serialize)]
pub struct MaintainListOutput {
    pub tasks: Vec<MaintenanceTaskInfo>,
}

/// JSON envelope returned by `windust maintain <task> --json`.
#[derive(Debug, Clone, Serialize)]
pub struct MaintainRunOutput {
    pub dry_run: bool,
    pub result: MaintenanceResult,
    pub logs: Vec<MaintenanceLogEvent>,
}

/// JSON envelope returned by `windust catalog status --json`.
#[derive(Debug, Clone, Serialize)]
pub struct CatalogStatusOutput {
    pub trust: CatalogTrustState,
    pub source_path: Option<PathBuf>,
    pub cache_catalog_path: PathBuf,
    pub cache_signature_path: PathBuf,
    pub cache_catalog_exists: bool,
    pub cache_signature_exists: bool,
    pub app_count: usize,
    pub profile_count: usize,
    pub fallback_reason: Option<String>,
}

/// JSON envelope returned by `windust catalog sync --json`.
#[derive(Debug, Clone, Serialize)]
pub struct CatalogSyncOutput {
    pub trust: CatalogTrustState,
    pub cached_catalog_path: PathBuf,
    pub cached_signature_path: PathBuf,
    pub app_count: usize,
    pub profile_count: usize,
}

/// JSON envelope returned by `windust unattend generate --json`.
#[derive(Debug, Clone, Serialize)]
pub struct UnattendGenerateOutput {
    pub output_path: Option<PathBuf>,
    pub bytes: usize,
    pub config: UnattendConfig,
    pub xml: String,
}

/// Loads either an external validated `catalog.toml` or the best locally verified catalog
/// (`SignedCache` when valid, otherwise automatic fallback to `Embedded` — ZERO network).
pub fn load_catalog(
    catalog_path: Option<&Path>,
    paths: &WinDustPaths,
) -> Result<LoadedCatalog, CliError> {
    match catalog_path {
        Some(path) => Ok(LoadedCatalog {
            catalog: Catalog::load_from_path(path)?,
            trust: CatalogTrustState::Embedded,
            source_path: Some(path.to_path_buf()),
            fallback_reason: None,
        }),
        None => Ok(Catalog::load_best(
            &paths.cache,
            &CatalogSyncConfig::default(),
        )),
    }
}

/// Dispatches any CLI subcommand in English (`Lang::En`) against the given backend and paths.
#[cfg(test)]
pub fn execute_command(
    command: &Commands,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
    input: &mut dyn BufRead,
) -> Result<(), CliError> {
    execute_command_with_lang(command, Lang::En, backend, paths, out, input)
}

/// Dispatches any CLI subcommand with explicit language localization (`Lang::En` or `Lang::Es`).
pub fn execute_command_with_lang(
    command: &Commands,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
    input: &mut dyn BufRead,
) -> Result<(), CliError> {
    match command {
        Commands::Plan(args) => run_plan(args, lang, backend, paths, out),
        Commands::Apply(args) => run_apply(args, lang, backend, paths, out, input),
        Commands::Rollback(args) => run_rollback(args, lang, backend, paths, out, input),
        Commands::Status(args) => run_status(args, lang, backend, paths, out),
        Commands::Doctor(args) => run_doctor(args, lang, backend, paths, out),
        Commands::Export(args) => run_export(args, lang, backend, paths, out),
        Commands::Catalog(args) => run_catalog(args, lang, paths, out),
        Commands::Upgrade(args) => run_upgrade(args, lang, backend, paths, out),
        Commands::DriftGuard(args) => run_drift_guard(args, lang, backend, paths, out),
        Commands::Maintain(args) => run_maintain(args, lang, backend, paths, out),
        Commands::Unattend(args) => run_unattend(args, lang, out),
    }
}

fn resolve_plan_source(
    profile: Option<&str>,
    profile_file: Option<&Path>,
    catalog: &Catalog,
) -> Result<PlanSource, CliError> {
    if let Some(path) = profile_file {
        let user_profile = load_user_profile(path, catalog)?;
        Ok(PlanSource::UserProfile(user_profile))
    } else {
        let profile_id = profile.unwrap_or(DEFAULT_PROFILE);
        Ok(PlanSource::BuiltinProfile(profile_id.to_owned()))
    }
}

pub fn run_plan(
    args: &PlanArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let loaded = load_catalog(args.catalog.as_deref(), &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);
    let source = resolve_plan_source(
        args.profile.as_deref(),
        args.profile_file.as_deref(),
        &loaded.catalog,
    )?;
    let plan = engine.plan(
        &source,
        &PlanOptions {
            skip_restore_point: false,
            allow_tier1: args.allow_tier1,
            power_scheme: args.power_scheme,
            dns_preset: args.dns,
            app_presets: args.presets.clone(),
        },
    )?;
    let preflight = engine.preflight(
        Some(&plan),
        PreflightOptions {
            dry_run: true,
            ..PreflightOptions::default()
        },
    );

    if args.json {
        write_json(out, &PlanJsonOutput { plan, preflight })?;
        return Ok(());
    }

    render_plan_text(&plan, &preflight, lang, out)?;
    Ok(())
}

pub fn run_apply(
    args: &ApplyArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
    input: &mut dyn BufRead,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let loaded = load_catalog(args.catalog.as_deref(), &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);
    let source = resolve_plan_source(
        args.profile.as_deref(),
        args.profile_file.as_deref(),
        &loaded.catalog,
    )?;
    let plan = engine.plan(
        &source,
        &PlanOptions {
            skip_restore_point: args.skip_restore_point,
            allow_tier1: args.allow_tier1,
            power_scheme: args.power_scheme,
            dns_preset: args.dns,
            app_presets: args.presets.clone(),
        },
    )?;

    if !args.dry_run && !args.yes && !args.non_interactive {
        let preview_preflight = engine.preflight(
            Some(&plan),
            PreflightOptions {
                dry_run: false,
                force_pending_reboot: args.force_pending_reboot,
                ..PreflightOptions::default()
            },
        );
        render_plan_text(&plan, &preview_preflight, lang, out)?;
        if preview_preflight.has_blocking() {
            return Err(CoreError::PreflightBlocked(Box::new(preview_preflight)).into());
        }
        let prompt = match lang {
            Lang::En => format!(
                "Proceed to apply profile '{}' ({} steps)? [y/N]: ",
                plan.profile_name,
                plan.steps.len()
            ),
            Lang::Es => format!(
                "Continuar aplicando el perfil '{}' ({} pasos)? [s/N]: ",
                plan.profile_name,
                plan.steps.len()
            ),
        };
        if !prompt_yes_no_with_lang(&prompt, lang, out, input)? {
            write_line(out, s.cli_apply_cancelled)?;
            return Ok(());
        }
    }

    let options = ApplyOptions {
        dry_run: args.dry_run,
        keep_partial: args.keep_partial,
        force_pending_reboot: args.force_pending_reboot,
        min_free_disk_bytes: None,
    };

    let report = engine.apply(&plan, &options)?;
    render_apply_report(&report, lang, out)?;

    // Post-apply interactive prompt for default apps:
    // NEVER auto-open, NEVER prompt in --dry-run or --non-interactive.
    if !args.non_interactive && !args.dry_run && report.suggests_default_apps {
        let default_apps_prompt = match lang {
            Lang::En => {
                "One or more apps can replace Windows defaults. Open Windows Default Apps settings (ms-settings:defaultapps)? [y/N]: "
            }
            Lang::Es => {
                "Una o mas apps pueden reemplazar las predeterminadas de Windows. Abrir Aplicaciones predeterminadas (ms-settings:defaultapps)? [s/N]: "
            }
        };
        let confirmed = prompt_yes_no_with_lang(default_apps_prompt, lang, out, input)?;
        if confirmed {
            match backend.inspector().open_default_apps_settings() {
                Ok(()) => write_line(
                    out,
                    match lang {
                        Lang::En => "Opened Windows Default Apps settings.",
                        Lang::Es => "Configuracion de Aplicaciones predeterminadas abierta.",
                    },
                )?,
                Err(err) => {
                    write_line(
                        out,
                        &match lang {
                            Lang::En => {
                                format!("Warning: could not open Default Apps settings: {err}")
                            }
                            Lang::Es => format!(
                                "Advertencia: no se pudo abrir Aplicaciones predeterminadas: {err}"
                            ),
                        },
                    )?;
                }
            }
        }
    }

    Ok(())
}

pub fn run_rollback(
    args: &RollbackArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
    input: &mut dyn BufRead,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let loaded = load_catalog(None, &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);
    let target = args.target();

    if !args.dry_run && !args.yes {
        let preview = engine.rollback(target.clone(), true)?;
        render_rollback_report(&preview, lang, out)?;
        let requires_admin = preview.reverted_sessions.iter().any(|sid| {
            engine
                .journal()
                .load_session(sid)
                .is_ok_and(|sess| sess.rollback_requires_admin())
        });
        if requires_admin && !backend.inspector().is_elevated().unwrap_or(false) {
            return Err(
                CoreError::PreflightBlocked(Box::new(windust_core::uac_blocking_report(
                    "rollback",
                )))
                .into(),
            );
        }
        let prompt = match lang {
            Lang::En => format!(
                "Proceed to roll back {} session(s) ({} action(s))? [y/N]: ",
                preview.reverted_sessions.len(),
                preview.actions.len()
            ),
            Lang::Es => format!(
                "Continuar revirtiendo {} sesion(es) ({} accion(es))? [s/N]: ",
                preview.reverted_sessions.len(),
                preview.actions.len()
            ),
        };
        if !prompt_yes_no_with_lang(&prompt, lang, out, input)? {
            write_line(out, s.cli_rollback_cancelled)?;
            return Ok(());
        }
    }

    let report = engine.rollback(target, args.dry_run)?;
    render_rollback_report(&report, lang, out)?;
    Ok(())
}

pub fn run_status(
    args: &StatusArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let loaded = load_catalog(None, &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);
    let report = engine.status()?;
    let live_snapshot = engine.inspect_live_state_with_probes(loaded.trust.clone(), false)?;
    let live_state_summary = LiveStateSummary::from_snapshot(&live_snapshot);
    let drift_guard = engine.drift_guard_status()?;

    if args.json {
        write_json(
            out,
            &StatusJsonOutput {
                report,
                catalog_trust: loaded.trust,
                catalog_fallback_reason: loaded.fallback_reason,
                live_state_summary,
                drift_guard,
            },
        )?;
        return Ok(());
    }

    render_status_report(
        &report,
        &loaded.trust,
        loaded.fallback_reason.as_deref(),
        &live_state_summary,
        &drift_guard,
        lang,
        out,
    )?;
    Ok(())
}

pub fn run_doctor(
    args: &DoctorArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let loaded = load_catalog(None, &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);

    if args.fix {
        let fix_report = engine.doctor_fix(args.dry_run)?;
        if args.json {
            write_json(out, &fix_report)?;
            return Ok(());
        }
        render_doctor_fix_report(&fix_report, lang, out)?;
    } else {
        let report = engine.doctor()?;
        if args.json {
            write_json(out, &report)?;
            return Ok(());
        }
        render_doctor_report(&report, lang, out)?;
    }

    Ok(())
}

pub fn run_export(
    args: &ExportArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let loaded = load_catalog(args.catalog.as_deref(), &paths)?;
    let to_stdout = args.output == Path::new("-");

    match args.format {
        ExportFormat::Toml => {
            let user_profile: UserProfileFile = if let Some(path) = args.profile_file.as_deref() {
                load_user_profile(path, &loaded.catalog)?
            } else {
                let profile_id = args.profile.as_deref().unwrap_or(DEFAULT_PROFILE);
                user_profile_from_builtin(&loaded.catalog, profile_id)?
            };

            if to_stdout {
                validate_user_profile(&user_profile, &loaded.catalog)?;
                let rendered = toml::to_string_pretty(&user_profile)
                    .map_err(|err| CliError::new(ExitCode::GeneralError, err.to_string()))?;
                write!(out, "{rendered}").map_err(io_err)?;
            } else {
                save_user_profile(&args.output, &user_profile, &loaded.catalog)?;
                let msg = match lang {
                    Lang::En => format!(
                        "Exported profile '{}' ({} apps, {} optimizations, {} tweaks) to {}",
                        user_profile.name,
                        user_profile.apps.len(),
                        user_profile.optimizations.len(),
                        user_profile.tweaks.len(),
                        args.output.display()
                    ),
                    Lang::Es => format!(
                        "Perfil '{}' exportado ({} apps, {} optimizaciones, {} ajustes) en {}",
                        user_profile.name,
                        user_profile.apps.len(),
                        user_profile.optimizations.len(),
                        user_profile.tweaks.len(),
                        args.output.display()
                    ),
                };
                write_line(out, &msg)?;
            }
        }
        ExportFormat::PowerShell => {
            let engine = Engine::new(backend, &loaded.catalog, paths);
            let source = resolve_plan_source(
                args.profile.as_deref(),
                args.profile_file.as_deref(),
                &loaded.catalog,
            )?;
            let base_plan = engine.plan(
                &source,
                &PlanOptions {
                    skip_restore_point: true,
                    allow_tier1: args.allow_tier1,
                    power_scheme: args.power_scheme,
                    dns_preset: args.dns,
                    app_presets: args.presets.clone(),
                },
            )?;
            let plan = if base_plan.requires_admin {
                engine.plan(
                    &source,
                    &PlanOptions {
                        skip_restore_point: false,
                        allow_tier1: args.allow_tier1,
                        power_scheme: args.power_scheme,
                        dns_preset: args.dns,
                        app_presets: args.presets.clone(),
                    },
                )?
            } else {
                base_plan
            };
            let script = export_plan_to_powershell(&plan, &loaded.catalog);

            if to_stdout {
                write!(out, "{script}").map_err(io_err)?;
            } else {
                if let Some(parent) = args.output.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent).map_err(io_err)?;
                }
                fs::write(&args.output, script.as_bytes()).map_err(io_err)?;
                let msg = match lang {
                    Lang::En => format!(
                        "Exported plain auditable PowerShell script for profile '{}' ({} steps, requires_admin={}) to {}",
                        plan.profile_name,
                        plan.steps.len(),
                        plan.requires_admin,
                        args.output.display()
                    ),
                    Lang::Es => format!(
                        "Script PowerShell plano y auditable exportado para el perfil '{}' ({} pasos, requiere_admin={}) en {}",
                        plan.profile_name,
                        plan.steps.len(),
                        if plan.requires_admin { "si" } else { "no" },
                        args.output.display()
                    ),
                };
                write_line(out, &msg)?;
            }
        }
    }

    Ok(())
}

pub fn run_catalog(
    args: &CatalogArgs,
    lang: Lang,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    match &args.command {
        CatalogCommands::Status(status_args) => run_catalog_status(status_args, lang, &paths, out),
        CatalogCommands::Sync(sync_args) => run_catalog_sync(sync_args, lang, &paths, out),
    }
}

pub fn run_catalog_status(
    args: &CatalogStatusArgs,
    lang: Lang,
    paths: &WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    // Strictly read-only, ZERO network!
    let loaded = Catalog::load_best(&paths.cache, &CatalogSyncConfig::default());
    let cache_catalog = cached_catalog_path(&paths.cache);
    let cache_sig = cached_signature_path(&paths.cache);
    let output = CatalogStatusOutput {
        trust: loaded.trust,
        source_path: loaded.source_path,
        cache_catalog_exists: cache_catalog.is_file(),
        cache_signature_exists: cache_sig.is_file(),
        cache_catalog_path: cache_catalog,
        cache_signature_path: cache_sig,
        app_count: loaded.catalog.apps.len(),
        profile_count: loaded.catalog.profiles.len(),
        fallback_reason: loaded.fallback_reason,
    };

    if args.json {
        write_json(out, &output)?;
        return Ok(());
    }

    render_catalog_status(&output, lang, out)?;
    Ok(())
}

pub fn run_catalog_sync(
    args: &CatalogSyncArgs,
    lang: Lang,
    paths: &WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let mut config = CatalogSyncConfig::default();
    if let Some(url) = &args.url {
        config.catalog_url = url.clone();
        if args.sig_url.is_none() {
            config.signature_url = format!("{url}.sig");
        }
    }
    if let Some(sig_url) = &args.sig_url {
        config.signature_url = sig_url.clone();
    }

    let outcome = sync_catalog(&config, &paths.cache)?;
    let output = CatalogSyncOutput {
        trust: outcome.trust,
        cached_catalog_path: outcome.cached_catalog_path,
        cached_signature_path: outcome.cached_signature_path,
        app_count: outcome.catalog.apps.len(),
        profile_count: outcome.catalog.profiles.len(),
    };

    if args.json {
        write_json(out, &output)?;
        return Ok(());
    }

    write_line(out, s.header_catalog_sync)?;
    write_line(out, "==================================================")?;
    match lang {
        Lang::En => {
            write_line(
                out,
                &format!("Trust:     {}", format_trust_state(&output.trust)),
            )?;
            write_line(
                out,
                &format!("Catalog:   {}", output.cached_catalog_path.display()),
            )?;
            write_line(
                out,
                &format!("Signature: {}", output.cached_signature_path.display()),
            )?;
            write_line(
                out,
                &format!(
                    "Loaded:    {} apps, {} built-in profiles",
                    output.app_count, output.profile_count
                ),
            )?;
        }
        Lang::Es => {
            write_line(
                out,
                &format!(
                    "Confianza: {}",
                    format_trust_state_lang(&output.trust, lang)
                ),
            )?;
            write_line(
                out,
                &format!("Catalogo:  {}", output.cached_catalog_path.display()),
            )?;
            write_line(
                out,
                &format!("Firma:     {}", output.cached_signature_path.display()),
            )?;
            write_line(
                out,
                &format!(
                    "Cargado:   {} apps, {} perfiles integrados",
                    output.app_count, output.profile_count
                ),
            )?;
        }
    }
    Ok(())
}

pub fn run_upgrade(
    args: &UpgradeArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let loaded = load_catalog(args.catalog.as_deref(), &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);
    let options = UpgradeOptions {
        dry_run: args.dry_run,
        filter_app_id: args.app.clone(),
    };
    let report = engine.upgrade_managed_apps(loaded.trust, &options)?;

    if args.json {
        write_json(out, &report)?;
        return Ok(());
    }

    render_upgrade_report(&report, lang, out)?;
    Ok(())
}

pub fn run_drift_guard(
    args: &DriftGuardArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    match &args.command {
        DriftGuardCommands::Install(install_args) => {
            run_drift_guard_install(install_args, lang, backend, paths, out)
        }
        DriftGuardCommands::Remove(remove_args) => {
            run_drift_guard_remove(remove_args, lang, backend, paths, out)
        }
        DriftGuardCommands::Status(status_args) => {
            run_drift_guard_status(status_args, lang, backend, paths, out)
        }
    }
}

fn run_drift_guard_install(
    args: &DriftGuardInstallArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let loaded = load_catalog(None, &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);
    let windust_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("windust.exe"));
    let config = DriftGuardConfig {
        auto_fix: args.auto_fix,
        trigger: args.trigger.into(),
    };
    let status = engine.enable_drift_guard(&windust_exe, &config)?;

    if args.json {
        write_json(out, &status)?;
        return Ok(());
    }

    write_line(out, s.cli_drift_guard_installed)?;
    write_line(out, "==================================================")?;
    render_drift_guard_status_fields(&status, Some(config.trigger.as_str()), lang, out)?;
    Ok(())
}

fn run_drift_guard_remove(
    args: &DriftGuardRemoveArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let loaded = load_catalog(None, &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);
    let status = engine.disable_drift_guard()?;

    if args.json {
        write_json(out, &status)?;
        return Ok(());
    }

    write_line(out, s.cli_drift_guard_removed)?;
    write_line(out, "==================================================")?;
    render_drift_guard_status_fields(&status, None, lang, out)?;
    Ok(())
}

fn run_drift_guard_status(
    args: &DriftGuardStatusArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let loaded = load_catalog(None, &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);
    let status = engine.drift_guard_status()?;

    if args.json {
        write_json(out, &status)?;
        return Ok(());
    }

    write_line(out, s.cli_drift_guard_status)?;
    write_line(out, "==================================================")?;
    render_drift_guard_status_fields(&status, None, lang, out)?;
    Ok(())
}

pub fn run_maintain(
    args: &MaintainArgs,
    lang: Lang,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    if args.action == MaintainAction::List {
        let tasks = Engine::maintenance_tasks();
        if args.json {
            write_json(out, &MaintainListOutput { tasks })?;
            return Ok(());
        }
        render_maintenance_list(&tasks, lang, out)?;
        return Ok(());
    }

    let task = args
        .action
        .task_id()
        .expect("non-list maintain action maps to MaintenanceTaskId");
    let loaded = load_catalog(None, &paths)?;
    let engine = Engine::new(backend, &loaded.catalog, paths);
    let cancel = AtomicBool::new(false);

    if args.json {
        let mut logs = Vec::new();
        let result = engine.run_maintenance_task(task, args.dry_run, &cancel, &mut |ev| {
            logs.push(ev);
        })?;
        write_json(
            out,
            &MaintainRunOutput {
                dry_run: args.dry_run,
                result,
                logs,
            },
        )?;
        return Ok(());
    }

    let dry_tag = if args.dry_run {
        format!(" {}", s.cli_dry_run_tag)
    } else {
        String::new()
    };
    write_line(
        out,
        &format!("WinDust {} — {}{dry_tag}", s.nav_maintenance, task.title()),
    )?;
    write_line(out, "==================================================")?;
    let result = engine.run_maintenance_task(task, args.dry_run, &cancel, &mut |ev| {
        if ev.is_stderr {
            let _ = writeln!(out, "[stderr] {}", ev.line);
        } else {
            let _ = writeln!(out, "{}", ev.line);
        }
        let _ = out.flush();
    })?;
    write_line(out, "--------------------------------------------------")?;
    let exit_str = result
        .exit_code
        .map_or_else(|| "<none>".to_owned(), |c| c.to_string());
    let reboot_str = if result.reboot_recommended {
        s.cli_yes
    } else {
        s.cli_no
    };
    let status_tag = if result.succeeded { "[OK]" } else { "[FAILED]" };
    let result_line = match lang {
        Lang::En => format!(
            "Result: {status_tag} {} (exit_code: {exit_str}, reboot_recommended: {reboot_str})",
            result.summary
        ),
        Lang::Es => format!(
            "Resultado: {status_tag} {} (codigo_salida: {exit_str}, reinicio_recomendado: {reboot_str})",
            result.summary
        ),
    };
    write_line(out, &result_line)?;
    Ok(())
}

pub fn run_unattend(args: &UnattendArgs, lang: Lang, out: &mut dyn Write) -> Result<(), CliError> {
    match &args.command {
        UnattendCommands::Generate(gen_args) => run_unattend_generate(gen_args, lang, out),
    }
}

pub fn run_unattend_generate(
    args: &UnattendGenerateArgs,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let config = args
        .to_config()
        .map_err(|msg| CliError::new(ExitCode::ValidationOrPlanError, msg))?;
    let to_stdout = args.output == Path::new("-");

    let xml = if to_stdout {
        generate_autounattend_xml(&config)?
    } else {
        write_autounattend_xml(&config, &args.output)?
    };

    if args.json {
        write_json(
            out,
            &UnattendGenerateOutput {
                output_path: if to_stdout {
                    None
                } else {
                    Some(args.output.clone())
                },
                bytes: xml.len(),
                config,
                xml,
            },
        )?;
        return Ok(());
    }

    if to_stdout {
        write!(out, "{xml}").map_err(io_err)?;
        return Ok(());
    }

    write_line(out, s.cli_unattend_header)?;
    write_line(out, "==================================================")?;
    write_line(out, s.unattend_generated_ok)?;
    write_line(
        out,
        &format!("  {}: {}", s.unattend_output_path, args.output.display()),
    )?;
    write_line(
        out,
        &format!("  {}: {}", s.unattend_username, config.username),
    )?;
    write_line(
        out,
        &format!("  {}: {}", s.unattend_computer_name, config.computer_name),
    )?;
    write_line(
        out,
        &format!(
            "  {}: {} | {}: {} | {}: {}",
            s.unattend_ui_language,
            config.ui_language,
            s.unattend_input_locale,
            config.input_locale,
            s.unattend_time_zone,
            config.time_zone
        ),
    )?;
    write_line(
        out,
        &format!(
            "  LabConfig bypass: {}",
            if config.bypass_hw_checks {
                s.cli_yes
            } else {
                s.cli_no
            }
        ),
    )?;
    let source_summary = match &config.windust_source {
        UnattendWindustSource::EmbeddedProfile { profile_id } => {
            format!("{} ({profile_id})", s.unattend_source_usb)
        }
        UnattendWindustSource::Sha256Url {
            url, profile_id, ..
        } => format!(
            "{} ({url}, profile={})",
            s.unattend_source_url,
            profile_id.as_deref().unwrap_or("safe-debloat")
        ),
        UnattendWindustSource::None => s.unattend_source_none.to_owned(),
    };
    write_line(
        out,
        &format!("  {}: {source_summary}", s.unattend_source_label),
    )?;
    write_line(out, &format!("  Bytes: {}", xml.len()))?;
    Ok(())
}

fn prompt_yes_no_with_lang(
    prompt: &str,
    lang: Lang,
    out: &mut dyn Write,
    input: &mut dyn BufRead,
) -> Result<bool, CliError> {
    write!(out, "{prompt}").map_err(io_err)?;
    out.flush().map_err(io_err)?;
    let mut line = String::new();
    let bytes = input.read_line(&mut line).map_err(io_err)?;
    if bytes == 0 {
        return Ok(false);
    }
    let answer = line.trim().to_lowercase();
    Ok(match lang {
        Lang::En => matches!(answer.as_str(), "y" | "yes"),
        Lang::Es => matches!(answer.as_str(), "y" | "yes" | "s" | "si" | "sí"),
    })
}

fn write_json<T: Serialize>(out: &mut dyn Write, value: &T) -> Result<(), CliError> {
    let json = serde_json::to_string_pretty(value)
        .map_err(|e| CliError::new(ExitCode::GeneralError, e.to_string()))?;
    writeln!(out, "{json}").map_err(io_err)?;
    Ok(())
}

fn write_line(out: &mut dyn Write, line: &str) -> Result<(), CliError> {
    writeln!(out, "{line}").map_err(io_err)
}

fn io_err(err: std::io::Error) -> CliError {
    CliError::new(ExitCode::GeneralError, format!("I/O error: {err}"))
}

fn render_plan_text(
    plan: &ExecutionPlan,
    preflight: &PreflightReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    write_line(
        out,
        &format!("{} — {}", s.cli_plan_header, plan.profile_name),
    )?;
    write_line(out, "==================================================")?;
    let summary_line = match lang {
        Lang::En => format!(
            "Apps: {} | {}: {} | Steps: {} | Requires Admin: {} | Tier 1: {} | Suggests Default Apps: {}",
            plan.apps.len(),
            s.header_optimizations,
            plan.optimizations.len(),
            plan.steps.len(),
            if plan.requires_admin {
                s.cli_yes
            } else {
                s.cli_no
            },
            if plan.has_tier1_steps {
                s.cli_yes
            } else {
                s.cli_no
            },
            if plan.suggests_default_apps {
                s.cli_yes
            } else {
                s.cli_no
            },
        ),
        Lang::Es => format!(
            "Apps: {} | {}: {} | Pasos: {} | Requiere Admin: {} | Tier 1: {} | Sugiere Apps Predet.: {}",
            plan.apps.len(),
            s.header_optimizations,
            plan.optimizations.len(),
            plan.steps.len(),
            if plan.requires_admin {
                s.cli_yes
            } else {
                s.cli_no
            },
            if plan.has_tier1_steps {
                s.cli_yes
            } else {
                s.cli_no
            },
            if plan.suggests_default_apps {
                s.cli_yes
            } else {
                s.cli_no
            },
        ),
    };
    write_line(out, &summary_line)?;

    if !plan.warnings.is_empty() {
        write_line(out, &format!("\n{}", s.cli_warnings))?;
        for w in &plan.warnings {
            write_line(out, &format!("  [WARN] {w}"))?;
        }
    }

    write_line(out, &format!("\n{}", s.cli_planned_steps))?;
    if plan.steps.is_empty() {
        write_line(out, &format!("  {}", s.cli_none))?;
    } else {
        for (idx, step) in plan.steps.iter().enumerate() {
            let tier1_tag = if step.is_tier1() { " [TIER 1]" } else { "" };
            let admin_tag = if step.requires_admin() {
                " [ADMIN]"
            } else {
                ""
            };
            write_line(
                out,
                &format!(
                    "  {}. {}{}{}",
                    idx + 1,
                    describe_plan_step(step),
                    tier1_tag,
                    admin_tag
                ),
            )?;
        }
    }

    render_preflight_section(preflight, lang, out)?;
    Ok(())
}

fn render_preflight_section(
    preflight: &PreflightReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    write_line(out, &format!("\n{}", s.cli_preflight_checks))?;
    for check in &preflight.checks {
        let badge = match check.severity {
            CheckSeverity::Ok => "[OK]   ",
            CheckSeverity::Warn => "[WARN] ",
            CheckSeverity::Blocking => "[BLOCK]",
        };
        write_line(
            out,
            &format!("  {badge} {}: {}", check.title, check.message),
        )?;
    }
    Ok(())
}

fn render_apply_report(
    report: &ApplyReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    if report.dry_run {
        let preview_line = match lang {
            Lang::En => format!(
                "{} Preview for profile '{}' (0 OS mutations, 0 journal files written)",
                s.cli_dry_run_tag, report.plan.profile_name
            ),
            Lang::Es => format!(
                "{} Vista previa para el perfil '{}' (0 cambios en el SO, 0 archivos de journal escritos)",
                s.cli_dry_run_tag, report.plan.profile_name
            ),
        };
        write_line(out, &preview_line)?;
        render_plan_text(&report.plan, &report.preflight, lang, out)?;
        return Ok(());
    }

    match lang {
        Lang::En => {
            write_line(
                out,
                &format!(
                    "Applied profile '{}' successfully (status: {})",
                    report.plan.profile_name,
                    format_session_status(report.status)
                ),
            )?;
            if let Some(session_id) = &report.session_id {
                write_line(out, &format!("  Session ID:        {session_id}"))?;
            }
            write_line(
                out,
                &format!("  Steps executed:    {}", report.steps_executed),
            )?;
            write_line(
                out,
                &format!("  Journal entries:   {}", report.entries_recorded),
            )?;
            if !report.prefetched_apps.is_empty() {
                write_line(
                    out,
                    &format!(
                        "  Prefetched (SHA-256 verified): {}",
                        report.prefetched_apps.join(", ")
                    ),
                )?;
            }
            if !report.reused_cached_apps.is_empty() {
                write_line(
                    out,
                    &format!(
                        "  Reused from cache: {}",
                        report.reused_cached_apps.join(", ")
                    ),
                )?;
            }
        }
        Lang::Es => {
            write_line(
                out,
                &format!(
                    "Perfil '{}' aplicado correctamente (estado: {})",
                    report.plan.profile_name,
                    format_session_status(report.status)
                ),
            )?;
            if let Some(session_id) = &report.session_id {
                write_line(out, &format!("  ID de sesion:      {session_id}"))?;
            }
            write_line(
                out,
                &format!("  Pasos ejecutados:  {}", report.steps_executed),
            )?;
            write_line(
                out,
                &format!("  Entradas journal:  {}", report.entries_recorded),
            )?;
            if !report.prefetched_apps.is_empty() {
                write_line(
                    out,
                    &format!(
                        "  Descargadas (SHA-256 verificado): {}",
                        report.prefetched_apps.join(", ")
                    ),
                )?;
            }
            if !report.reused_cached_apps.is_empty() {
                write_line(
                    out,
                    &format!(
                        "  Reutilizadas de cache: {}",
                        report.reused_cached_apps.join(", ")
                    ),
                )?;
            }
        }
    }
    if !report.warnings.is_empty() {
        write_line(out, &format!("  {}", s.cli_warnings))?;
        for w in &report.warnings {
            write_line(out, &format!("    - {w}"))?;
        }
    }
    Ok(())
}

fn render_rollback_report(
    report: &RollbackReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let prefix = if report.dry_run {
        format!("{} ", s.cli_dry_run_tag)
    } else {
        String::new()
    };
    let summary_line = match lang {
        Lang::En => format!(
            "{prefix}{} — {} session(s), {} action(s)",
            s.cli_rollback_summary,
            report.reverted_sessions.len(),
            report.actions.len()
        ),
        Lang::Es => format!(
            "{prefix}{} — {} sesion(es), {} accion(es)",
            s.cli_rollback_summary,
            report.reverted_sessions.len(),
            report.actions.len()
        ),
    };
    write_line(out, &summary_line)?;
    let session_label = match lang {
        Lang::En => "Session",
        Lang::Es => "Sesion",
    };
    for sid in &report.reverted_sessions {
        write_line(out, &format!("  {session_label}: {sid}"))?;
    }
    for action in &report.actions {
        let skipped = if action.skipped { " [SKIPPED]" } else { "" };
        write_line(
            out,
            &format!("    - [{}] {}{}", action.kind, action.detail, skipped),
        )?;
    }
    if !report.skipped_preexisting.is_empty() {
        let preserved_line = match lang {
            Lang::En => format!(
                "  Preserved preexisting apps (not uninstalled): {}",
                report.skipped_preexisting.join(", ")
            ),
            Lang::Es => format!(
                "  Apps preexistentes preservadas (no desinstaladas): {}",
                report.skipped_preexisting.join(", ")
            ),
        };
        write_line(out, &preserved_line)?;
    }
    for w in &report.warnings {
        write_line(out, &format!("  [WARN] {w}"))?;
    }
    Ok(())
}

fn render_status_report(
    report: &StatusReport,
    catalog_trust: &CatalogTrustState,
    catalog_fallback_reason: Option<&str>,
    live_state: &LiveStateSummary,
    drift_guard: &DriftGuardStatus,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    write_line(out, s.header_status)?;
    write_line(out, "==================================================")?;
    match lang {
        Lang::En => {
            write_line(out, &format!("Home:    {}", report.paths.home.display()))?;
            write_line(out, &format!("Apps:    {}", report.paths.apps.display()))?;
            write_line(out, &format!("Cache:   {}", report.paths.cache.display()))?;
            write_line(out, &format!("Journal: {}", report.paths.journal.display()))?;
            write_line(
                out,
                &format!("Catalog: {}", format_trust_state(catalog_trust)),
            )?;
            if let Some(reason) = catalog_fallback_reason {
                write_line(out, &format!("  Note:  {reason}"))?;
            }
            let dg_summary = if !drift_guard.enabled {
                "Disabled".to_owned()
            } else if drift_guard.auto_fix {
                format!("Enabled (Auto-Fix opt-in, task: {})", drift_guard.task_path)
            } else {
                format!("Enabled (Notify-Only, task: {})", drift_guard.task_path)
            };
            write_line(out, &format!("Guard:   {dg_summary}"))?;
        }
        Lang::Es => {
            write_line(out, &format!("Inicio:   {}", report.paths.home.display()))?;
            write_line(out, &format!("Apps:     {}", report.paths.apps.display()))?;
            write_line(out, &format!("Cache:    {}", report.paths.cache.display()))?;
            write_line(
                out,
                &format!("Journal:  {}", report.paths.journal.display()),
            )?;
            write_line(
                out,
                &format!("Catalogo: {}", format_trust_state_lang(catalog_trust, lang)),
            )?;
            if let Some(reason) = catalog_fallback_reason {
                write_line(out, &format!("  Nota:   {reason}"))?;
            }
            let dg_summary = if !drift_guard.enabled {
                "Desactivado".to_owned()
            } else if drift_guard.auto_fix {
                format!(
                    "Activado (Auto-Reparacion opcional, tarea: {})",
                    drift_guard.task_path
                )
            } else {
                format!(
                    "Activado (Solo notificacion, tarea: {})",
                    drift_guard.task_path
                )
            };
            write_line(out, &format!("Guardia:  {dg_summary}"))?;
        }
    }

    let opt_word = match lang {
        Lang::En => "optimizations",
        Lang::Es => "optimizaciones",
    };
    write_line(
        out,
        &format!(
            "\n{} ({} {opt_word}): {}={} | {}={} | {}={} | {}={}",
            s.cli_live_state,
            live_state.total,
            s.live_default,
            live_state.windows_default,
            s.live_windust,
            live_state.windust_applied,
            s.live_custom,
            live_state.user_custom,
            s.live_drifted,
            live_state.drifted
        ),
    )?;

    render_preflight_section(&report.preflight, lang, out)?;

    write_line(
        out,
        &format!(
            "\n{} ({}):",
            s.cli_active_sessions,
            report.active_sessions.len()
        ),
    )?;
    if report.active_sessions.is_empty() {
        write_line(out, &format!("  {}", s.cli_none))?;
    } else {
        let entries_word = match lang {
            Lang::En => "entries",
            Lang::Es => "entradas",
        };
        let parent_word = match lang {
            Lang::En => "parent",
            Lang::Es => "padre",
        };
        for sess in &report.active_sessions {
            let parent = sess
                .parent_apply_session_id
                .as_deref()
                .map(|p| format!(" ({parent_word}: {p})"))
                .unwrap_or_default();
            write_line(
                out,
                &format!(
                    "  - [{}] {} | {} | {} | {} {entries_word}{}",
                    format_session_kind(sess.session_kind),
                    sess.id,
                    sess.profile_name,
                    format_session_status(sess.status),
                    sess.entry_count,
                    parent
                ),
            )?;
        }
    }

    write_line(
        out,
        &format!("\n{} ({}):", s.cli_managed_apps, report.managed_apps.len()),
    )?;
    if report.managed_apps.is_empty() {
        write_line(out, &format!("  {}", s.cli_none))?;
    } else {
        let pre_tag = match lang {
            Lang::En => " [preexisting]",
            Lang::Es => " [preexistente]",
        };
        for app in &report.managed_apps {
            let pre = if app.preexisting { pre_tag } else { "" };
            write_line(
                out,
                &format!(
                    "  - {} via {} — {}{}",
                    app.app_id,
                    app.provider,
                    format_probe(&app.probe),
                    pre
                ),
            )?;
        }
    }

    write_line(
        out,
        &format!(
            "\n{} ({} total):",
            s.cli_journal_history,
            report.history.len()
        ),
    )?;
    if report.history.is_empty() {
        write_line(out, &format!("  {}", s.cli_none))?;
    } else {
        for sess in report.history.iter().rev().take(10) {
            write_line(
                out,
                &format!(
                    "  - [{}] {} | {} | {} | {}",
                    format_session_kind(sess.session_kind),
                    sess.created_at.format("%Y-%m-%d %H:%M UTC"),
                    sess.profile_name,
                    format_session_status(sess.status),
                    sess.id
                ),
            )?;
        }
    }
    Ok(())
}

fn render_catalog_status(
    status: &CatalogStatusOutput,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    write_line(out, s.header_catalog_status)?;
    write_line(out, "==================================================")?;
    match lang {
        Lang::En => {
            write_line(
                out,
                &format!("Trust:     {}", format_trust_state(&status.trust)),
            )?;
            write_line(
                out,
                &format!(
                    "Source:    {}",
                    status
                        .source_path
                        .as_ref()
                        .map_or_else(|| "embedded".to_owned(), |p| p.display().to_string())
                ),
            )?;
            write_line(
                out,
                &format!(
                    "Cache:     {} ({})",
                    status.cache_catalog_path.display(),
                    if status.cache_catalog_exists {
                        "present"
                    } else {
                        "not cached"
                    }
                ),
            )?;
            write_line(
                out,
                &format!(
                    "Signature: {} ({})",
                    status.cache_signature_path.display(),
                    if status.cache_signature_exists {
                        "present"
                    } else {
                        "not cached"
                    }
                ),
            )?;
            write_line(
                out,
                &format!(
                    "Contents:  {} apps, {} built-in profiles",
                    status.app_count, status.profile_count
                ),
            )?;
            if let Some(reason) = &status.fallback_reason {
                write_line(out, &format!("Fallback:  {reason}"))?;
            }
        }
        Lang::Es => {
            write_line(
                out,
                &format!(
                    "Confianza: {}",
                    format_trust_state_lang(&status.trust, lang)
                ),
            )?;
            write_line(
                out,
                &format!(
                    "Origen:    {}",
                    status
                        .source_path
                        .as_ref()
                        .map_or_else(|| "integrado".to_owned(), |p| p.display().to_string())
                ),
            )?;
            write_line(
                out,
                &format!(
                    "Cache:     {} ({})",
                    status.cache_catalog_path.display(),
                    if status.cache_catalog_exists {
                        "presente"
                    } else {
                        "sin cache"
                    }
                ),
            )?;
            write_line(
                out,
                &format!(
                    "Firma:     {} ({})",
                    status.cache_signature_path.display(),
                    if status.cache_signature_exists {
                        "presente"
                    } else {
                        "sin cache"
                    }
                ),
            )?;
            write_line(
                out,
                &format!(
                    "Contenido: {} apps, {} perfiles integrados",
                    status.app_count, status.profile_count
                ),
            )?;
            if let Some(reason) = &status.fallback_reason {
                write_line(out, &format!("Respaldo:  {reason}"))?;
            }
        }
    }
    Ok(())
}

#[must_use]
pub fn format_trust_state(trust: &CatalogTrustState) -> String {
    format_trust_state_lang(trust, Lang::En)
}

#[must_use]
pub fn format_trust_state_lang(trust: &CatalogTrustState, lang: Lang) -> String {
    match (trust, lang) {
        (CatalogTrustState::Embedded, Lang::En) => "Embedded (compiled-in)".to_owned(),
        (CatalogTrustState::Embedded, Lang::Es) => "Integrado (compilado)".to_owned(),
        (CatalogTrustState::SignedCache { synced_at, key_id }, Lang::En) => format!(
            "SignedCache (key_id: {key_id}, synced_at: {})",
            synced_at.format("%Y-%m-%d %H:%M UTC")
        ),
        (CatalogTrustState::SignedCache { synced_at, key_id }, Lang::Es) => format!(
            "CacheFirmada (key_id: {key_id}, sincronizado: {})",
            synced_at.format("%Y-%m-%d %H:%M UTC")
        ),
    }
}

fn render_doctor_report(
    report: &DoctorReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let header_line = match lang {
        Lang::En => format!(
            "WinDust {} — checked {} active session(s)",
            s.nav_doctor, report.checked_sessions
        ),
        Lang::Es => format!(
            "WinDust {} — {} sesion(es) activa(s) verificada(s)",
            s.nav_doctor, report.checked_sessions
        ),
    };
    write_line(out, &header_line)?;
    write_line(out, "==================================================")?;
    if report.is_clean() {
        write_line(out, s.cli_doctor_clean)?;
        return Ok(());
    }
    let drift_line = match lang {
        Lang::En => format!(
            "{} ({} item(s), requires Admin to fix: {})",
            s.cli_doctor_drift,
            report.drift_count(),
            if report.requires_admin_to_fix {
                s.cli_yes
            } else {
                s.cli_no
            }
        ),
        Lang::Es => format!(
            "{} ({} elemento(s), requiere Admin para reparar: {})",
            s.cli_doctor_drift,
            report.drift_count(),
            if report.requires_admin_to_fix {
                s.cli_yes
            } else {
                s.cli_no
            }
        ),
    };
    write_line(out, &drift_line)?;
    for item in &report.items {
        write_line(out, &format!("  - {}", describe_drift_item(item)))?;
    }
    write_line(out, &format!("\n{}", s.cli_doctor_fix_hint))?;
    Ok(())
}

fn render_doctor_fix_report(
    fix: &DoctorFixReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    if fix.dry_run {
        let preview = match lang {
            Lang::En => format!(
                "{} Doctor repair preview (0 OS mutations):",
                s.cli_dry_run_tag
            ),
            Lang::Es => format!(
                "{} Vista previa de reparacion de Doctor (0 cambios en el SO):",
                s.cli_dry_run_tag
            ),
        };
        write_line(out, &preview)?;
        render_doctor_report(&fix.report, lang, out)?;
        return Ok(());
    }
    if fix.report.is_clean() {
        write_line(out, s.cli_doctor_already_clean)?;
        return Ok(());
    }
    let repaired_line = match lang {
        Lang::En => format!(
            "Doctor repaired {} drift item(s) in Repair session {}",
            fix.repaired_count,
            fix.session_id.as_deref().unwrap_or("<none>")
        ),
        Lang::Es => format!(
            "Doctor reparo {} elemento(s) con deriva en la sesion de reparacion {}",
            fix.repaired_count,
            fix.session_id.as_deref().unwrap_or("<ninguna>")
        ),
    };
    write_line(out, &repaired_line)?;
    if let Some(parent) = &fix.parent_apply_session_id {
        let parent_line = match lang {
            Lang::En => format!("  Linked to parent Apply session: {parent}"),
            Lang::Es => format!("  Vinculada a la sesion Apply padre: {parent}"),
        };
        write_line(out, &parent_line)?;
    }
    for w in &fix.warnings {
        write_line(out, &format!("  [WARN] {w}"))?;
    }
    Ok(())
}

fn render_upgrade_report(
    report: &UpgradeReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    let prefix = if report.dry_run {
        format!("{} ", s.cli_dry_run_tag)
    } else {
        String::new()
    };
    write_line(out, &format!("{prefix}{}", s.header_upgrade))?;
    write_line(out, "==================================================")?;
    let cat_line = match lang {
        Lang::En => format!("Catalog: {}", format_trust_state(&report.catalog_trust)),
        Lang::Es => format!(
            "Catalogo: {}",
            format_trust_state_lang(&report.catalog_trust, lang)
        ),
    };
    write_line(out, &cat_line)?;
    if report.items.is_empty() {
        write_line(
            out,
            match lang {
                Lang::En => "  (no WinDust-managed applications found)",
                Lang::Es => "  (no se encontraron aplicaciones gestionadas por WinDust)",
            },
        )?;
    } else {
        for item in &report.items {
            let (badge, detail) = match &item.status {
                UpgradeStatus::UpToDate => ("[UP-TO-DATE]         ", None),
                UpgradeStatus::WouldUpgrade => ("[WOULD-UPGRADE]      ", None),
                UpgradeStatus::Upgraded => ("[UPGRADED]           ", None),
                UpgradeStatus::SkippedPreexisting => ("[SKIPPED-PREEXISTING]", None),
                UpgradeStatus::Failed(msg) => ("[FAILED]             ", Some(msg.as_str())),
            };
            let version_info = match (&item.current_version, &item.target_version) {
                (Some(cur), Some(tgt)) if cur != tgt => format!(" ({cur} -> {tgt})"),
                (Some(cur), _) => format!(" ({cur})"),
                (None, Some(tgt)) => format!(" (-> {tgt})"),
                (None, None) => String::new(),
            };
            write_line(
                out,
                &format!(
                    "  {badge} {} ({}) via {}{version_info}",
                    item.app_name, item.app_id, item.provider
                ),
            )?;
            if let Some(msg) = detail {
                let reason_label = match lang {
                    Lang::En => "Reason",
                    Lang::Es => "Motivo",
                };
                write_line(out, &format!("    {reason_label}: {msg}"))?;
            }
        }
    }
    for warning in &report.warnings {
        write_line(out, &format!("  [WARN] {warning}"))?;
    }
    Ok(())
}

fn render_drift_guard_status_fields(
    status: &DriftGuardStatus,
    trigger: Option<&str>,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    match lang {
        Lang::En => {
            write_line(
                out,
                &format!(
                    "State:       {}",
                    if status.enabled {
                        "Enabled"
                    } else {
                        "Disabled"
                    }
                ),
            )?;
            write_line(
                out,
                &format!(
                    "Mode:        {}",
                    if !status.enabled {
                        "Inactive"
                    } else if status.auto_fix {
                        "Auto-Fix (opt-in; runs `windust doctor --fix --json`)"
                    } else {
                        "Notify-Only (diagnostic default; runs `windust doctor --json` with zero OS mutations)"
                    }
                ),
            )?;
            if let Some(trig) = trigger {
                write_line(out, &format!("Trigger:     {trig}"))?;
            }
            write_line(out, &format!("Task Path:   {}", status.task_path))?;
            write_line(
                out,
                &format!("Report Path: {}", status.last_report_path.display()),
            )?;
        }
        Lang::Es => {
            write_line(
                out,
                &format!(
                    "Estado:      {}",
                    if status.enabled {
                        "Activado"
                    } else {
                        "Desactivado"
                    }
                ),
            )?;
            write_line(
                out,
                &format!(
                    "Modo:        {}",
                    if !status.enabled {
                        "Inactivo"
                    } else if status.auto_fix {
                        "Auto-Reparacion (opcional; ejecuta `windust doctor --fix --json`)"
                    } else {
                        "Solo notificacion (predeterminado; ejecuta `windust doctor --json` sin cambios en el SO)"
                    }
                ),
            )?;
            if let Some(trig) = trigger {
                write_line(out, &format!("Disparador:  {trig}"))?;
            }
            write_line(out, &format!("Tarea:       {}", status.task_path))?;
            write_line(
                out,
                &format!("Reporte:     {}", status.last_report_path.display()),
            )?;
        }
    }
    Ok(())
}

fn render_maintenance_list(
    tasks: &[MaintenanceTaskInfo],
    lang: Lang,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let s = i18n::strings(lang);
    write_line(out, s.cli_maintain_tasks)?;
    write_line(out, "==================================================")?;
    for task in tasks {
        let admin = if task.requires_admin { " [ADMIN]" } else { "" };
        let reboot = if task.reboot_recommended {
            " [REBOOT RECOMMENDED]"
        } else {
            ""
        };
        write_line(
            out,
            &format!("  - {:<14} {}{admin}{reboot}", task.slug, task.title),
        )?;
        write_line(out, &format!("    {}", task.description))?;
    }
    write_line(out, &format!("\n{}", s.cli_maintain_hint))?;
    Ok(())
}

#[must_use]
pub fn describe_plan_step(step: &PlanStep) -> String {
    match step {
        PlanStep::CreateRestorePoint { description } => {
            format!("Create Restore Point (best-effort): {description}")
        }
        PlanStep::InstallApp {
            app_id,
            app_name,
            provider,
            fallback_from_winget,
            winget_only_unavailable,
        } => {
            let note = if *winget_only_unavailable {
                " [WinGet unavailable!]"
            } else if *fallback_from_winget {
                " [fallback from WinGet]"
            } else {
                ""
            };
            format!(
                "Install {app_name} ({app_id}) via {}{note}",
                provider.as_str()
            )
        }
        PlanStep::ApplyIfeo {
            app_id,
            target_exe,
            launcher_relative_path,
        } => format!("IFEO {target_exe} -> {app_id}/{launcher_relative_path}"),
        PlanStep::ConfigureService {
            optimization_id,
            title,
            service_name,
            desired_start_type,
            desired_running,
            ..
        } => format!(
            "[Services] {title} ({optimization_id}: {service_name} -> start={desired_start_type:?}, running={desired_running})"
        ),
        PlanStep::ApplyOptimization {
            optimization_id,
            title,
            category,
            entries,
        } => {
            let key_word = if entries.len() == 1 { "key" } else { "keys" };
            format!(
                "[{}] {title} ({optimization_id}, {} registry {key_word})",
                category.title(),
                entries.len()
            )
        }
        PlanStep::ConfigureScheduledTask {
            optimization_id,
            title,
            task_path,
            desired_enabled,
        } => format!(
            "[Scheduled Tasks] {title} ({optimization_id}: {task_path} -> {})",
            if *desired_enabled {
                "enable"
            } else {
                "disable"
            }
        ),
        PlanStep::RemoveAppxPackage {
            optimization_id,
            title,
            package_name,
            package_family_name,
            store_id,
            remove_provisioned,
        } => format!(
            "[Appx Debloat] {title} ({optimization_id}: {package_name}, PFN={package_family_name}, StoreId={store_id}{})",
            if *remove_provisioned {
                ", +provisioned"
            } else {
                ""
            }
        ),
        PlanStep::ConfigureOptionalFeature {
            optimization_id,
            title,
            feature_names,
            desired_enabled,
        } => format!(
            "[Optional Feature] {title} ({optimization_id}: {} -> {})",
            feature_names.join(", "),
            if *desired_enabled {
                "enable"
            } else {
                "disable"
            }
        ),
        PlanStep::ConfigureAutostart {
            app_id,
            run_value_name,
            ..
        } => format!("Autostart HKCU\\Run\\{run_value_name} ({app_id})"),
        PlanStep::SetPowerScheme { preset } => {
            format!("[Power Scheme] {} ({})", preset.title(), preset.guid())
        }
        PlanStep::SetDns { preset } => {
            let detail = if preset.ipv4_servers().is_empty() {
                "DHCP".to_owned()
            } else {
                preset.ipv4_servers().join(", ")
            };
            format!("[DNS] {} ({detail})", preset.title())
        }
        PlanStep::ApplyAppPreset {
            preset,
            config_path,
        } => format!(
            "[App Preset] {} -> {}",
            preset.title(),
            config_path.display()
        ),
    }
}

#[must_use]
pub fn describe_drift_item(item: &DriftItem) -> String {
    let admin = if item.requires_admin() {
        " [ADMIN]"
    } else {
        ""
    };
    match item {
        DriftItem::RegistryPolicy {
            key,
            expected,
            actual,
            description,
            ..
        } => format!(
            "[Policy] {:?}\\{}\\{} — expected {}, actual {} ({description}){admin}",
            key.hive,
            key.path,
            key.name,
            format_opt_reg(expected.as_ref()),
            format_opt_reg(actual.as_ref())
        ),
        DriftItem::Service {
            service,
            expected_start_type,
            expected_running,
            actual_start_type,
            actual_running,
            ..
        } => format!(
            "[Service] {service} — expected {expected_start_type:?}/running={expected_running}, actual {actual_start_type:?}/running={actual_running}{admin}"
        ),
        DriftItem::Ifeo {
            target_exe,
            expected_debugger,
            actual_debugger,
            ..
        } => format!(
            "[IFEO] {target_exe} — expected {expected_debugger}, actual {}{admin}",
            actual_debugger.as_deref().unwrap_or("<unset>")
        ),
        DriftItem::Autostart {
            name,
            expected_command,
            actual_command,
            ..
        } => format!(
            "[Autostart] {name} — expected {expected_command}, actual {}{admin}",
            actual_command.as_deref().unwrap_or("<unset>")
        ),
        DriftItem::ManagedAppMissing {
            app_id, provider, ..
        } => format!("[App Missing] {app_id} (provider: {provider}){admin}"),
        DriftItem::ScheduledTask {
            task_path,
            expected_enabled,
            actual_enabled,
            optimization_id,
            ..
        } => format!(
            "[Scheduled Task] {task_path} ({optimization_id}) — expected enabled={expected_enabled}, actual enabled={actual_enabled}{admin}"
        ),
        DriftItem::AppxPackage {
            package_name,
            package_family_name,
            store_id,
            optimization_id,
            ..
        } => format!(
            "[Appx] {package_name} ({optimization_id}, PFN={package_family_name}, StoreId={store_id}) — reappeared after removal [TIER 1]{admin}"
        ),
        DriftItem::OptionalFeature {
            feature_name,
            expected_enabled,
            actual_enabled,
            optimization_id,
            ..
        } => format!(
            "[Optional Feature] {feature_name} ({optimization_id}) — expected enabled={expected_enabled}, actual enabled={actual_enabled} [TIER 1]{admin}"
        ),
        DriftItem::PowerScheme {
            expected_guid,
            actual_guid,
            optimization_id,
            ..
        } => format!(
            "[Power Scheme] ({optimization_id}) — expected {expected_guid}, actual {actual_guid}{admin}"
        ),
        DriftItem::Dns {
            interface_name,
            expected_preset,
            actual,
            optimization_id,
            ..
        } => {
            let actual_desc = if actual.is_dhcp {
                "dhcp".to_owned()
            } else {
                actual.servers.join(", ")
            };
            format!(
                "[DNS] {interface_name} ({optimization_id}) — expected {}, actual {actual_desc}{admin}",
                expected_preset.as_str()
            )
        }
        DriftItem::AppPreset {
            app_id,
            config_path,
            missing,
            ..
        } => format!(
            "[App Preset] {app_id} ({}) — {}{admin}",
            config_path.display(),
            if *missing {
                "config file missing"
            } else {
                "config file modified"
            }
        ),
    }
}

#[must_use]
pub fn format_opt_reg(val: Option<&RegValue>) -> String {
    match val {
        None => "<missing>".to_owned(),
        Some(RegValue::Dword(v)) => format!("DWORD({v})"),
        Some(RegValue::String(s)) => format!("SZ(\"{s}\")"),
        Some(RegValue::ExpandString(s)) => format!("EXPAND_SZ(\"{s}\")"),
    }
}

#[must_use]
pub const fn format_session_kind(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Apply => "APPLY",
        SessionKind::Repair => "REPAIR",
    }
}

#[must_use]
pub const fn format_session_status(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::InProgress => "InProgress",
        SessionStatus::Applied => "Applied",
        SessionStatus::RolledBack => "RolledBack",
        SessionStatus::PartialFailed => "PartialFailed",
    }
}

#[must_use]
pub const fn format_tier_badge(tier: Tier) -> &'static str {
    match tier {
        Tier::Stable => "[STABLE]",
        Tier::Experimental => "[RUST-EDGE]",
    }
}

#[must_use]
pub const fn format_probe(probe: &InstallProbe) -> &'static str {
    match probe {
        InstallProbe::NotInstalled => "Not installed",
        InstallProbe::Preexisting { .. } => "Preexisting",
        InstallProbe::ManagedByWinDust { .. } => "Managed",
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use windust_winops::MockSystemBackend;

    use super::*;

    fn test_paths(tmp: &tempfile::TempDir) -> WinDustPaths {
        WinDustPaths::from_home(tmp.path().to_path_buf())
    }

    #[test]
    fn plan_json_serializes_cleanly_against_mock_backend() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = MockSystemBackend::new();
        backend.set_elevated(false); // plan must never require Admin

        let mut out = Vec::new();
        let mut input = Cursor::new(Vec::new());
        let cmd = Commands::Plan(PlanArgs {
            profile: Some("stable".to_owned()),
            profile_file: None,
            catalog: None,
            allow_tier1: false,
            power_scheme: None,
            dns: None,
            presets: vec![],
            json: true,
        });

        execute_command(&cmd, &backend, test_paths(&tmp), &mut out, &mut input)
            .expect("plan --json should succeed");

        let parsed: serde_json::Value =
            serde_json::from_slice(&out).expect("output should be valid JSON");
        assert_eq!(parsed["plan"]["profile_name"], "stable");
        assert!(parsed["plan"]["steps"].as_array().unwrap().len() >= 3);
        assert!(parsed["preflight"]["checks"].as_array().unwrap().len() >= 5);
    }

    #[test]
    fn status_and_doctor_json_serialize_cleanly_against_mock_backend() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = MockSystemBackend::new();
        backend.set_elevated(false);

        let mut status_out = Vec::new();
        let mut input = Cursor::new(Vec::new());
        execute_command(
            &Commands::Status(StatusArgs { json: true }),
            &backend,
            test_paths(&tmp),
            &mut status_out,
            &mut input,
        )
        .expect("status --json should succeed");
        let status_json: serde_json::Value =
            serde_json::from_slice(&status_out).expect("valid status json");
        let expected_total = windust_winops::all_optimizations().len();
        assert_eq!(expected_total, 71);
        assert_eq!(status_json["active_sessions"].as_array().unwrap().len(), 0);
        assert!(status_json["paths"]["home"].is_string());
        assert_eq!(status_json["catalog_trust"]["source"], "embedded");
        assert_eq!(status_json["live_state_summary"]["total"], expected_total);
        assert_eq!(
            status_json["live_state_summary"]["windows_default"],
            expected_total
        );
        assert_eq!(status_json["live_state_summary"]["windust_applied"], 0);
        assert_eq!(status_json["live_state_summary"]["user_custom"], 0);
        assert_eq!(status_json["live_state_summary"]["drifted"], 0);
        assert_eq!(status_json["drift_guard"]["enabled"], false);
        assert_eq!(status_json["drift_guard"]["auto_fix"], false);

        let mut doctor_out = Vec::new();
        execute_command(
            &Commands::Doctor(DoctorArgs {
                fix: false,
                dry_run: false,
                json: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut doctor_out,
            &mut input,
        )
        .expect("doctor --json should succeed");
        let doctor_json: serde_json::Value =
            serde_json::from_slice(&doctor_out).expect("valid doctor json");
        assert_eq!(doctor_json["checked_sessions"], 0);
        assert_eq!(doctor_json["items"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn apply_post_prompt_respects_non_interactive_and_user_choice() {
        // 1. Export a profile with sumatrapdf (suggests_default_apps = true)
        let tmp = tempfile::tempdir().unwrap();
        let profile_path = tmp.path().join("sumatra.toml");
        let catalog = Catalog::load_embedded().unwrap();
        let user_profile = UserProfileFile {
            schema_version: windust_catalog::SCHEMA_VERSION,
            name: "sumatra-only".to_owned(),
            base_profile: None,
            apps: vec!["sumatrapdf".to_owned()],
            tweaks: vec![],
            optimizations: vec![],
            ifeo_taskmgr_app: None,
        };
        save_user_profile(&profile_path, &user_profile, &catalog).unwrap();

        // Non-interactive MUST NEVER open ms-settings:defaultapps
        let backend = MockSystemBackend::new();
        let mut out = Vec::new();
        let mut input = Cursor::new(b"y\n".to_vec());
        execute_command(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(profile_path.clone()),
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut out,
            &mut input,
        )
        .expect("non-interactive apply should succeed");
        assert_eq!(backend.default_apps_opened_count(), 0);

        // Interactive with "n\n" MUST NOT open ms-settings:defaultapps
        let tmp2 = tempfile::tempdir().unwrap();
        let backend2 = MockSystemBackend::new();
        let mut out2 = Vec::new();
        let mut input2 = Cursor::new(b"n\n".to_vec());
        execute_command(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(profile_path.clone()),
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: false,
                yes: true,
            }),
            &backend2,
            test_paths(&tmp2),
            &mut out2,
            &mut input2,
        )
        .expect("interactive apply (N) should succeed");
        assert_eq!(backend2.default_apps_opened_count(), 0);

        // Interactive with "y\n" opens ms-settings:defaultapps once
        let tmp3 = tempfile::tempdir().unwrap();
        let backend3 = MockSystemBackend::new();
        let mut out3 = Vec::new();
        let mut input3 = Cursor::new(b"y\n".to_vec());
        execute_command(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(profile_path),
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: false,
                yes: true,
            }),
            &backend3,
            test_paths(&tmp3),
            &mut out3,
            &mut input3,
        )
        .expect("interactive apply (y) should succeed");
        assert_eq!(backend3.default_apps_opened_count(), 1);
    }

    #[test]
    fn uac_preflight_block_returns_dedicated_exit_code_and_hint() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = MockSystemBackend::new();
        backend.set_elevated(false);

        let mut out = Vec::new();
        let mut input = Cursor::new(Vec::new());
        let err = execute_command(
            &Commands::Apply(ApplyArgs {
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut out,
            &mut input,
        )
        .expect_err("unprivileged apply touching HKLM should fail preflight");

        assert_eq!(err.code, ExitCode::PreflightOrUacBlocked);
        assert!(err.hint.as_deref().unwrap_or("").contains("Administrator"));
    }

    #[test]
    fn export_and_rollback_cli_commands_work_end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let exported = tmp.path().join("exported.toml");
        let backend = MockSystemBackend::new();

        let mut out = Vec::new();
        let mut input = Cursor::new(Vec::new());
        execute_command(
            &Commands::Export(ExportArgs {
                output: exported.clone(),
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                format: ExportFormat::Toml,
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
            }),
            &backend,
            test_paths(&tmp),
            &mut out,
            &mut input,
        )
        .expect("export should succeed");
        assert!(exported.is_file());

        // Apply the exported profile
        let mut apply_out = Vec::new();
        execute_command(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(exported),
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut apply_out,
            &mut input,
        )
        .expect("apply exported profile should succeed");

        // Doctor should be clean in JSON
        let mut doc_out = Vec::new();
        execute_command(
            &Commands::Doctor(DoctorArgs {
                fix: false,
                dry_run: false,
                json: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut doc_out,
            &mut input,
        )
        .expect("doctor --json should succeed");
        let doc_json: serde_json::Value = serde_json::from_slice(&doc_out).unwrap();
        assert_eq!(doc_json["checked_sessions"], 1);
        assert_eq!(doc_json["items"].as_array().unwrap().len(), 0);

        // Rollback --last --yes
        let mut rb_out = Vec::new();
        execute_command(
            &Commands::Rollback(RollbackArgs {
                last: true,
                session: None,
                all: false,
                dry_run: false,
                yes: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut rb_out,
            &mut input,
        )
        .expect("rollback --last should succeed");
        let rb_text = String::from_utf8(rb_out).unwrap();
        assert!(rb_text.contains("Rollback summary"));
    }

    #[test]
    fn sha256_mismatch_during_prefetch_returns_integrity_exit_code() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = Catalog::load_embedded().unwrap();
        let krokiet = catalog.find_app("krokiet").expect("krokiet in catalog");
        let gh = krokiet.github_release.as_ref().unwrap();

        let profile_path = tmp.path().join("krokiet.toml");
        let user_profile = UserProfileFile {
            schema_version: windust_catalog::SCHEMA_VERSION,
            name: "krokiet-test".to_owned(),
            base_profile: None,
            apps: vec!["krokiet".to_owned()],
            tweaks: vec![],
            optimizations: vec![],
            ifeo_taskmgr_app: None,
        };
        save_user_profile(&profile_path, &user_profile, &catalog).unwrap();

        let backend = MockSystemBackend::new();
        backend.register_download_bytes(&gh.url, b"tampered-bytes".to_vec());

        let mut out = Vec::new();
        let mut input = Cursor::new(Vec::new());
        let err = execute_command(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(profile_path),
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut out,
            &mut input,
        )
        .expect_err("tampered download must fail SHA-256 verification");

        assert_eq!(err.code, ExitCode::PrefetchOrIntegrityError);
        assert!(err.message.contains("SHA-256"));
        assert!(err.message.contains("0 OS mutations"));
    }

    #[test]
    fn doctor_fix_json_repairs_drift_and_serializes_repair_session() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = MockSystemBackend::new();
        let mut out = Vec::new();
        let mut input = Cursor::new(Vec::new());

        execute_command(
            &Commands::Apply(ApplyArgs {
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut out,
            &mut input,
        )
        .expect("apply safe-debloat should succeed");

        // Simulate Windows Update deleting an Edge policy value
        backend.remove_registry_directly(&windust_winops::RegistryKeySpec {
            hive: windust_winops::RegHive::Hklm,
            path: windust_winops::policies::EDGE_POLICY_PATH.to_owned(),
            name: "HubsSidebarEnabled".to_owned(),
        });

        let mut fix_out = Vec::new();
        execute_command(
            &Commands::Doctor(DoctorArgs {
                fix: true,
                dry_run: false,
                json: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut fix_out,
            &mut input,
        )
        .expect("doctor --fix --json should succeed");

        let parsed: serde_json::Value =
            serde_json::from_slice(&fix_out).expect("valid doctor fix json");
        assert_eq!(parsed["repaired_count"], 1);
        assert!(parsed["session_id"].is_string());
        assert!(parsed["parent_apply_session_id"].is_string());
    }

    #[test]
    fn plan_displays_granular_optimizations_and_export_preserves_them() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = MockSystemBackend::new();
        backend.set_elevated(false);
        let mut input = Cursor::new(Vec::new());

        // 1. Export the `performance` built-in profile and verify optimizations are preserved
        let exported = tmp.path().join("performance.toml");
        let mut export_out = Vec::new();
        execute_command(
            &Commands::Export(ExportArgs {
                output: exported.clone(),
                profile: Some("performance".to_owned()),
                profile_file: None,
                format: ExportFormat::Toml,
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
            }),
            &backend,
            test_paths(&tmp),
            &mut export_out,
            &mut input,
        )
        .expect("export performance should succeed");

        let catalog = Catalog::load_embedded().unwrap();
        let loaded = load_user_profile(&exported, &catalog).expect("exported profile should load");
        assert!(
            loaded.optimizations.len() >= 36,
            "expected granular optimizations preserved in profile.toml, got {}",
            loaded.optimizations.len()
        );
        assert!(
            loaded
                .optimizations
                .iter()
                .any(|id| id == "perf_enable_hags")
        );

        // 2. Plan from exported profile.toml and verify human-readable output lists granular steps
        let mut plan_out = Vec::new();
        execute_command(
            &Commands::Plan(PlanArgs {
                profile: None,
                profile_file: Some(exported),
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                json: false,
            }),
            &backend,
            test_paths(&tmp),
            &mut plan_out,
            &mut input,
        )
        .expect("plan --profile-file should succeed");

        let plan_text = String::from_utf8(plan_out).unwrap();
        assert!(plan_text.contains("Optimizations:"));
        assert!(plan_text.contains("perf_enable_hags"));
        assert!(plan_text.contains("[Services]"));
    }

    #[test]
    fn status_live_state_summary_reflects_all_four_states_in_text_and_json() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = MockSystemBackend::new();
        let catalog = Catalog::load_embedded().unwrap();

        // 1. Pre-configure one optimization outside WinDust -> UserCustom (`shell_show_file_extensions`)
        let ext_opt = windust_winops::find_optimization("shell_show_file_extensions")
            .expect("shell_show_file_extensions exists");
        if let windust_winops::OptimizationAction::Registry(entries) = &ext_opt.action {
            for entry in entries {
                backend
                    .registry()
                    .write_value(&entry.key, &entry.desired)
                    .expect("seed user custom registry value");
            }
        }

        // 2. Apply a profile containing two optimizations (`privacy_telemetry_basic` and `ai_windows_copilot`)
        let profile_path = tmp.path().join("two-opts.toml");
        let user_profile = UserProfileFile {
            schema_version: windust_catalog::SCHEMA_VERSION,
            name: "two-opts".to_owned(),
            base_profile: None,
            apps: vec![],
            tweaks: vec![],
            optimizations: vec![
                "privacy_telemetry_basic".to_owned(),
                "ai_windows_copilot".to_owned(),
            ],
            ifeo_taskmgr_app: None,
        };
        save_user_profile(&profile_path, &user_profile, &catalog).unwrap();

        let mut apply_out = Vec::new();
        let mut input = Cursor::new(Vec::new());
        execute_command(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(profile_path),
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            test_paths(&tmp),
            &mut apply_out,
            &mut input,
        )
        .expect("apply two-opts should succeed");

        // 3. Simulate Windows Update drifting `ai_windows_copilot`
        let copilot_opt = windust_winops::find_optimization("ai_windows_copilot")
            .expect("ai_windows_copilot exists");
        if let windust_winops::OptimizationAction::Registry(entries) = &copilot_opt.action {
            backend.remove_registry_directly(&entries[0].key);
        }

        // 4. Verify `windust status --json` reports all 4 classifications accurately
        backend.set_elevated(false); // status never requires Admin
        let mut json_out = Vec::new();
        execute_command(
            &Commands::Status(StatusArgs { json: true }),
            &backend,
            test_paths(&tmp),
            &mut json_out,
            &mut input,
        )
        .expect("status --json should succeed");

        let expected_total = windust_winops::all_optimizations().len();
        let expected_default = expected_total - 3;
        let parsed: serde_json::Value = serde_json::from_slice(&json_out).expect("valid JSON");
        assert_eq!(parsed["catalog_trust"]["source"], "embedded");
        assert_eq!(parsed["live_state_summary"]["total"], expected_total);
        assert_eq!(parsed["live_state_summary"]["windust_applied"], 1);
        assert_eq!(parsed["live_state_summary"]["drifted"], 1);
        assert_eq!(parsed["live_state_summary"]["user_custom"], 1);
        assert_eq!(
            parsed["live_state_summary"]["windows_default"],
            expected_default
        );

        // 5. Verify human-readable `windust status` includes Catalog trust and Live State summary
        let mut text_out = Vec::new();
        execute_command(
            &Commands::Status(StatusArgs { json: false }),
            &backend,
            test_paths(&tmp),
            &mut text_out,
            &mut input,
        )
        .expect("status text should succeed");
        let text = String::from_utf8(text_out).unwrap();
        assert!(text.contains("Catalog: Embedded"));
        assert!(text.contains(&format!(
            "DEFAULT={expected_default} | WINDUST=1 | CUSTOM=1 | DRIFTED=1"
        )));
    }

    #[test]
    fn catalog_status_reports_embedded_and_fallback_reason_without_network() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_elevated(false);
        let mut input = Cursor::new(Vec::new());

        // 1. Fresh cache directory -> Embedded (zero network)
        let mut json_out = Vec::new();
        execute_command(
            &Commands::Catalog(CatalogArgs {
                command: CatalogCommands::Status(CatalogStatusArgs { json: true }),
            }),
            &backend,
            paths.clone(),
            &mut json_out,
            &mut input,
        )
        .expect("catalog status --json should succeed");

        let parsed: serde_json::Value =
            serde_json::from_slice(&json_out).expect("valid catalog status json");
        assert_eq!(parsed["trust"]["source"], "embedded");
        assert_eq!(parsed["cache_catalog_exists"], false);
        assert_eq!(parsed["cache_signature_exists"], false);
        assert!(parsed["app_count"].as_u64().unwrap() >= 39);
        assert!(parsed["profile_count"].as_u64().unwrap() >= 4);

        // 2. Write tampered cached catalog without valid signature -> safe fallback to Embedded with reason
        fs::create_dir_all(&paths.cache).unwrap();
        fs::write(cached_catalog_path(&paths.cache), "tampered = true\n").unwrap();
        fs::write(cached_signature_path(&paths.cache), "bad sig\n").unwrap();

        let mut text_out = Vec::new();
        execute_command(
            &Commands::Catalog(CatalogArgs {
                command: CatalogCommands::Status(CatalogStatusArgs { json: false }),
            }),
            &backend,
            paths.clone(),
            &mut text_out,
            &mut input,
        )
        .expect("catalog status text should succeed on tampered cache");

        let text = String::from_utf8(text_out).unwrap();
        assert!(text.contains("Trust:     Embedded"));
        assert!(text.contains("Fallback:"));

        let mut tampered_json = Vec::new();
        execute_command(
            &Commands::Catalog(CatalogArgs {
                command: CatalogCommands::Status(CatalogStatusArgs { json: true }),
            }),
            &backend,
            paths,
            &mut tampered_json,
            &mut input,
        )
        .expect("catalog status --json should succeed on tampered cache");
        let tampered_parsed: serde_json::Value = serde_json::from_slice(&tampered_json).unwrap();
        assert_eq!(tampered_parsed["trust"]["source"], "embedded");
        assert_eq!(tampered_parsed["cache_catalog_exists"], true);
        assert!(
            tampered_parsed["fallback_reason"]
                .as_str()
                .is_some_and(|r| !r.is_empty())
        );
    }

    #[test]
    fn catalog_sync_rejects_disallowed_url_without_network() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        let mut out = Vec::new();
        let mut input = Cursor::new(Vec::new());

        let err = execute_command(
            &Commands::Catalog(CatalogArgs {
                command: CatalogCommands::Sync(CatalogSyncArgs {
                    url: Some("http://evil.example/catalog.toml".to_owned()),
                    sig_url: None,
                    json: false,
                }),
            }),
            &backend,
            paths.clone(),
            &mut out,
            &mut input,
        )
        .expect_err("disallowed sync URL must be rejected before network");

        assert_eq!(err.code, ExitCode::PrefetchOrIntegrityError);
        assert!(!cached_catalog_path(&paths.cache).exists());
        assert!(!cached_signature_path(&paths.cache).exists());
    }

    #[test]
    fn export_format_ps1_generates_plain_auditable_powershell_file_and_stdout() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_elevated(false); // export never requires Admin
        let mut input = Cursor::new(Vec::new());

        // 1. Export `stable` profile to a `.ps1` file
        let ps1_path = tmp.path().join("stable.ps1");
        let mut file_cmd_out = Vec::new();
        execute_command(
            &Commands::Export(ExportArgs {
                output: ps1_path.clone(),
                profile: Some("stable".to_owned()),
                profile_file: None,
                format: ExportFormat::PowerShell,
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
            }),
            &backend,
            paths.clone(),
            &mut file_cmd_out,
            &mut input,
        )
        .expect("export --format ps1 to file should succeed");

        assert!(ps1_path.is_file());
        let file_script = fs::read_to_string(&ps1_path).expect("read exported ps1");
        assert!(file_script.contains("#Requires -Version 5.1"));
        assert!(file_script.contains("#Requires -RunAsAdministrator"));
        assert!(file_script.contains("winget install"));
        assert!(file_script.contains("Get-FileHash"));
        assert!(file_script.contains("SHA256"));
        assert!(file_script.contains("Set-ItemProperty"));

        // Strictly plain auditable PowerShell — zero obfuscation
        let lower = file_script.to_ascii_lowercase();
        assert!(!lower.contains("-encodedcommand"));
        assert!(!lower.contains("-enc "));
        assert!(!lower.contains("frombase64string"));
        assert!(!lower.contains("invoke-expression"));

        // 2. Export same profile to stdout (`--output -`) and confirm byte-for-byte determinism
        let mut stdout_buf = Vec::new();
        execute_command(
            &Commands::Export(ExportArgs {
                output: PathBuf::from("-"),
                profile: Some("stable".to_owned()),
                profile_file: None,
                format: ExportFormat::PowerShell,
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
            }),
            &backend,
            paths.clone(),
            &mut stdout_buf,
            &mut input,
        )
        .expect("export --format ps1 --output - should succeed");
        let stdout_script = String::from_utf8(stdout_buf).expect("valid utf8");
        assert_eq!(stdout_script, file_script);

        // 3. Export custom HKCU-only profile.toml to `.ps1` -> must NOT emit `#Requires -RunAsAdministrator`
        let catalog = Catalog::load_embedded().unwrap();
        let hkcu_profile_path = tmp.path().join("hkcu-only.toml");
        let hkcu_profile = UserProfileFile {
            schema_version: windust_catalog::SCHEMA_VERSION,
            name: "hkcu-only".to_owned(),
            base_profile: None,
            apps: vec![],
            tweaks: vec![],
            optimizations: vec!["shell_show_file_extensions".to_owned()],
            ifeo_taskmgr_app: None,
        };
        save_user_profile(&hkcu_profile_path, &hkcu_profile, &catalog).unwrap();

        let mut hkcu_stdout = Vec::new();
        execute_command(
            &Commands::Export(ExportArgs {
                output: PathBuf::from("-"),
                profile: None,
                profile_file: Some(hkcu_profile_path),
                format: ExportFormat::PowerShell,
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
            }),
            &backend,
            paths,
            &mut hkcu_stdout,
            &mut input,
        )
        .expect("export --profile-file --format ps1 should succeed");
        let hkcu_script = String::from_utf8(hkcu_stdout).unwrap();
        assert!(hkcu_script.contains("#Requires -Version 5.1"));
        assert!(!hkcu_script.contains("#Requires -RunAsAdministrator"));
        assert!(hkcu_script.contains("HKCU:"));
    }

    #[test]
    fn tier1_gate_rejects_without_allow_tier1_and_allows_with_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_elevated(false);
        let catalog = Catalog::load_embedded().unwrap();

        let profile_path = tmp.path().join("tier1-appx.toml");
        let user_profile = UserProfileFile {
            schema_version: windust_catalog::SCHEMA_VERSION,
            name: "tier1-test".to_owned(),
            base_profile: None,
            apps: vec![],
            tweaks: vec![],
            optimizations: vec![
                "task_compat_appraiser".to_owned(),
                "wu_security_only_wufb".to_owned(),
                "appx_clipchamp".to_owned(),
                "feature_wsl2".to_owned(),
            ],
            ifeo_taskmgr_app: None,
        };
        save_user_profile(&profile_path, &user_profile, &catalog).unwrap();

        let mut input = Cursor::new(Vec::new());
        let mut out = Vec::new();

        // 1. `plan` without `--allow-tier1` must reject with clear hint
        let plan_err = execute_command(
            &Commands::Plan(PlanArgs {
                profile: None,
                profile_file: Some(profile_path.clone()),
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                json: false,
            }),
            &backend,
            paths.clone(),
            &mut out,
            &mut input,
        )
        .expect_err("Tier 1 plan without --allow-tier1 must fail");
        assert_eq!(plan_err.code, ExitCode::ValidationOrPlanError);
        assert!(
            plan_err
                .hint
                .as_deref()
                .unwrap_or("")
                .contains("--allow-tier1")
        );

        // 2. `apply --dry-run` without `--allow-tier1` must also reject
        let apply_err = execute_command(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(profile_path.clone()),
                catalog: None,
                dry_run: true,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            paths.clone(),
            &mut out,
            &mut input,
        )
        .expect_err("Tier 1 apply without --allow-tier1 must fail");
        assert_eq!(apply_err.code, ExitCode::ValidationOrPlanError);

        // 3. `export --format ps1` without `--allow-tier1` must reject
        let export_err = execute_command(
            &Commands::Export(ExportArgs {
                output: PathBuf::from("-"),
                profile: None,
                profile_file: Some(profile_path.clone()),
                format: ExportFormat::PowerShell,
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
            }),
            &backend,
            paths.clone(),
            &mut out,
            &mut input,
        )
        .expect_err("Tier 1 ps1 export without --allow-tier1 must fail");
        assert_eq!(export_err.code, ExitCode::ValidationOrPlanError);

        // 4. `plan --allow-tier1` succeeds and renders Scheduled Tasks, WUfB, and [TIER 1] badges
        let mut allowed_out = Vec::new();
        execute_command(
            &Commands::Plan(PlanArgs {
                profile: None,
                profile_file: Some(profile_path.clone()),
                catalog: None,
                allow_tier1: true,
                power_scheme: None,
                dns: None,
                presets: vec![],
                json: false,
            }),
            &backend,
            paths.clone(),
            &mut allowed_out,
            &mut input,
        )
        .expect("plan --allow-tier1 should succeed");
        let plan_text = String::from_utf8(allowed_out).unwrap();
        assert!(plan_text.contains("Tier 1: yes"));
        assert!(plan_text.contains("[TIER 1]"));
        assert!(plan_text.contains("[Scheduled Tasks]"));
        assert!(plan_text.contains("wu_security_only_wufb"));
        assert!(plan_text.contains("appx_clipchamp"));
        assert!(plan_text.contains("feature_wsl2"));

        // 5. `export --format ps1 --allow-tier1` succeeds
        let mut ps1_out = Vec::new();
        execute_command(
            &Commands::Export(ExportArgs {
                output: PathBuf::from("-"),
                profile: None,
                profile_file: Some(profile_path),
                format: ExportFormat::PowerShell,
                catalog: None,
                allow_tier1: true,
                power_scheme: None,
                dns: None,
                presets: vec![],
            }),
            &backend,
            paths,
            &mut ps1_out,
            &mut input,
        )
        .expect("export --format ps1 --allow-tier1 should succeed");
        let ps1 = String::from_utf8(ps1_out).unwrap();
        assert!(ps1.contains("Disable-ScheduledTask"));
        assert!(ps1.contains("Remove-AppxPackage"));
        assert!(ps1.contains("Enable-WindowsOptionalFeature"));
    }

    #[test]
    fn windows_home_edition_blocks_wufb_and_sandbox_while_allowing_wsl2() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_windows_edition(windust_winops::WindowsEdition::Home);
        let catalog = Catalog::load_embedded().unwrap();

        let sandbox_profile = tmp.path().join("sandbox.toml");
        save_user_profile(
            &sandbox_profile,
            &UserProfileFile {
                schema_version: windust_catalog::SCHEMA_VERSION,
                name: "sandbox-home".to_owned(),
                base_profile: None,
                apps: vec![],
                tweaks: vec![],
                optimizations: vec!["feature_windows_sandbox".to_owned()],
                ifeo_taskmgr_app: None,
            },
            &catalog,
        )
        .unwrap();

        let mut out = Vec::new();
        let mut input = Cursor::new(Vec::new());
        let err = execute_command(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(sandbox_profile),
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: true,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            paths.clone(),
            &mut out,
            &mut input,
        )
        .expect_err("Windows Sandbox must be blocked on Windows 11 Home");
        assert_eq!(err.code, ExitCode::PreflightOrUacBlocked);
        assert!(err.hint.as_deref().unwrap_or("").contains("WSL2"));

        // WSL2 remains allowed on Windows 11 Home
        let wsl_profile = tmp.path().join("wsl2.toml");
        save_user_profile(
            &wsl_profile,
            &UserProfileFile {
                schema_version: windust_catalog::SCHEMA_VERSION,
                name: "wsl2-home".to_owned(),
                base_profile: None,
                apps: vec![],
                tweaks: vec![],
                optimizations: vec!["feature_wsl2".to_owned()],
                ifeo_taskmgr_app: None,
            },
            &catalog,
        )
        .unwrap();

        let mut wsl_out = Vec::new();
        execute_command(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(wsl_profile),
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: true,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            paths,
            &mut wsl_out,
            &mut input,
        )
        .expect("WSL2 should succeed on Windows 11 Home with --allow-tier1");
    }

    #[test]
    fn upgrade_dry_run_and_json_work_against_mock_backend() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_elevated(false); // upgrade --dry-run must never require Admin
        let mut input = Cursor::new(Vec::new());

        // 1. Fresh home -> 0 managed apps
        let mut empty_json = Vec::new();
        execute_command(
            &Commands::Upgrade(UpgradeArgs {
                dry_run: true,
                app: None,
                catalog: None,
                json: true,
            }),
            &backend,
            paths.clone(),
            &mut empty_json,
            &mut input,
        )
        .expect("upgrade --dry-run --json should succeed");
        let parsed_empty: serde_json::Value = serde_json::from_slice(&empty_json).unwrap();
        assert_eq!(parsed_empty["dry_run"], true);
        assert_eq!(parsed_empty["items"].as_array().unwrap().len(), 0);
        assert_eq!(parsed_empty["catalog_trust"]["source"], "embedded");

        // 2. Seed a managed portable app (`krokiet`) with an older metadata digest -> WouldUpgrade
        let app_dir = paths.app_dir("krokiet");
        fs::create_dir_all(&app_dir).unwrap();
        windust_winops::write_portable_meta(
            &app_dir,
            &windust_winops::PortableAppMeta {
                app_id: "krokiet".to_owned(),
                tag: "v0.0.1-old".to_owned(),
                sha256: "0".repeat(64),
            },
        )
        .unwrap();

        let mut json_out = Vec::new();
        execute_command(
            &Commands::Upgrade(UpgradeArgs {
                dry_run: true,
                app: Some("krokiet".to_owned()),
                catalog: None,
                json: true,
            }),
            &backend,
            paths.clone(),
            &mut json_out,
            &mut input,
        )
        .expect("upgrade --dry-run --app krokiet --json should succeed");
        let parsed: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(parsed["items"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["items"][0]["app_id"], "krokiet");
        assert_eq!(parsed["items"][0]["status"]["status"], "would_upgrade");

        let mut text_out = Vec::new();
        execute_command(
            &Commands::Upgrade(UpgradeArgs {
                dry_run: true,
                app: Some("krokiet".to_owned()),
                catalog: None,
                json: false,
            }),
            &backend,
            paths,
            &mut text_out,
            &mut input,
        )
        .expect("upgrade --dry-run text should succeed");
        let text = String::from_utf8(text_out).unwrap();
        assert!(text.contains("[DRY-RUN]"));
        assert!(text.contains("[WOULD-UPGRADE]"));
        assert!(text.contains("krokiet"));
    }

    #[test]
    fn drift_guard_status_install_and_remove_work_in_text_and_json() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_elevated(false);
        let mut input = Cursor::new(Vec::new());

        // 1. Initial status: disabled, zero files created
        let mut status_out = Vec::new();
        execute_command(
            &Commands::DriftGuard(DriftGuardArgs {
                command: DriftGuardCommands::Status(DriftGuardStatusArgs { json: true }),
            }),
            &backend,
            paths.clone(),
            &mut status_out,
            &mut input,
        )
        .expect("drift-guard status --json should succeed");
        let status_json: serde_json::Value = serde_json::from_slice(&status_out).unwrap();
        assert_eq!(status_json["enabled"], false);
        assert_eq!(status_json["auto_fix"], false);
        assert_eq!(status_json["task_path"], r"\WinDust\DriftGuard");

        // 2. Install with default notify-only (auto_fix: false)
        let mut install_out = Vec::new();
        execute_command(
            &Commands::DriftGuard(DriftGuardArgs {
                command: DriftGuardCommands::Install(DriftGuardInstallArgs {
                    auto_fix: false,
                    trigger: crate::cli::CliDriftGuardTrigger::WindowsUpdate,
                    json: true,
                }),
            }),
            &backend,
            paths.clone(),
            &mut install_out,
            &mut input,
        )
        .expect("drift-guard install --json should succeed");
        let install_json: serde_json::Value = serde_json::from_slice(&install_out).unwrap();
        assert_eq!(install_json["enabled"], true);
        assert_eq!(install_json["auto_fix"], false);

        // 3. Upgrade to opt-in --auto-fix and inspect text status
        let mut autofix_out = Vec::new();
        execute_command(
            &Commands::DriftGuard(DriftGuardArgs {
                command: DriftGuardCommands::Install(DriftGuardInstallArgs {
                    auto_fix: true,
                    trigger: crate::cli::CliDriftGuardTrigger::Both,
                    json: false,
                }),
            }),
            &backend,
            paths.clone(),
            &mut autofix_out,
            &mut input,
        )
        .expect("drift-guard install --auto-fix should succeed");
        let autofix_text = String::from_utf8(autofix_out).unwrap();
        assert!(autofix_text.contains("Auto-Fix (opt-in"));
        assert!(autofix_text.contains(r"\WinDust\DriftGuard"));

        // 4. Remove
        let mut remove_out = Vec::new();
        execute_command(
            &Commands::DriftGuard(DriftGuardArgs {
                command: DriftGuardCommands::Remove(DriftGuardRemoveArgs { json: true }),
            }),
            &backend,
            paths,
            &mut remove_out,
            &mut input,
        )
        .expect("drift-guard remove --json should succeed");
        let remove_json: serde_json::Value = serde_json::from_slice(&remove_out).unwrap();
        assert_eq!(remove_json["enabled"], false);
        assert_eq!(remove_json["auto_fix"], false);
    }

    #[test]
    fn maintain_list_and_dism_dry_run_work_in_text_and_json() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_elevated(false); // list and --dry-run must never require Admin
        let mut input = Cursor::new(Vec::new());

        // 1. `maintain list` text & JSON
        let mut list_text_out = Vec::new();
        execute_command(
            &Commands::Maintain(MaintainArgs {
                action: MaintainAction::List,
                dry_run: false,
                json: false,
            }),
            &backend,
            paths.clone(),
            &mut list_text_out,
            &mut input,
        )
        .expect("maintain list should succeed");
        let list_text = String::from_utf8(list_text_out).unwrap();
        assert!(list_text.contains("dism"));
        assert!(list_text.contains("sfc"));
        assert!(list_text.contains("net-reset"));
        assert!(list_text.contains("wu-cache"));
        assert!(list_text.contains("store-winget"));

        let mut list_json_out = Vec::new();
        execute_command(
            &Commands::Maintain(MaintainArgs {
                action: MaintainAction::List,
                dry_run: false,
                json: true,
            }),
            &backend,
            paths.clone(),
            &mut list_json_out,
            &mut input,
        )
        .expect("maintain list --json should succeed");
        let list_json: serde_json::Value = serde_json::from_slice(&list_json_out).unwrap();
        assert_eq!(list_json["tasks"].as_array().unwrap().len(), 5);

        // 2. `maintain dism --dry-run` text streaming & JSON
        let mut dism_text_out = Vec::new();
        execute_command(
            &Commands::Maintain(MaintainArgs {
                action: MaintainAction::Dism,
                dry_run: true,
                json: false,
            }),
            &backend,
            paths.clone(),
            &mut dism_text_out,
            &mut input,
        )
        .expect("maintain dism --dry-run text should succeed");
        let dism_text = String::from_utf8(dism_text_out).unwrap();
        assert!(dism_text.contains("[DRY-RUN]"));
        assert!(dism_text.contains("DISM /RestoreHealth"));

        let mut dism_json_out = Vec::new();
        execute_command(
            &Commands::Maintain(MaintainArgs {
                action: MaintainAction::Dism,
                dry_run: true,
                json: true,
            }),
            &backend,
            paths.clone(),
            &mut dism_json_out,
            &mut input,
        )
        .expect("maintain dism --dry-run --json should succeed");
        let dism_json: serde_json::Value = serde_json::from_slice(&dism_json_out).unwrap();
        assert_eq!(dism_json["dry_run"], true);
        assert_eq!(dism_json["result"]["succeeded"], true);
        assert!(!dism_json["logs"].as_array().unwrap().is_empty());

        // 3. `maintain dism` without `--dry-run` when non-elevated must block on UAC
        let mut uac_out = Vec::new();
        let uac_err = execute_command(
            &Commands::Maintain(MaintainArgs {
                action: MaintainAction::Dism,
                dry_run: false,
                json: false,
            }),
            &backend,
            paths,
            &mut uac_out,
            &mut input,
        )
        .expect_err("non-elevated maintain dism must fail UAC check");
        assert_eq!(uac_err.code, ExitCode::PreflightOrUacBlocked);
        assert!(
            uac_err
                .hint
                .as_deref()
                .unwrap_or("")
                .contains("Administrator")
        );
    }

    #[test]
    fn lang_en_and_lang_es_localize_cli_headers_and_summaries() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_elevated(false);
        let mut input = Cursor::new(Vec::new());

        // 1. Status in EN vs ES
        let mut status_en = Vec::new();
        execute_command_with_lang(
            &Commands::Status(StatusArgs { json: false }),
            Lang::En,
            &backend,
            paths.clone(),
            &mut status_en,
            &mut input,
        )
        .expect("status en");
        let en_text = String::from_utf8(status_en).unwrap();
        assert!(en_text.contains("WinDust Status"));
        assert!(en_text.contains("Active Sessions"));
        assert!(en_text.contains("Live State"));

        let mut status_es = Vec::new();
        execute_command_with_lang(
            &Commands::Status(StatusArgs { json: false }),
            Lang::Es,
            &backend,
            paths.clone(),
            &mut status_es,
            &mut input,
        )
        .expect("status es");
        let es_text = String::from_utf8(status_es).unwrap();
        assert!(es_text.contains("Estado de WinDust"));
        assert!(es_text.contains("Sesiones activas"));
        assert!(es_text.contains("Estado en vivo"));
        assert!(es_text.contains("PREDET.="));

        // 2. Plan & Doctor & Maintain list in ES
        let mut plan_es = Vec::new();
        execute_command_with_lang(
            &Commands::Plan(PlanArgs {
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                json: false,
            }),
            Lang::Es,
            &backend,
            paths.clone(),
            &mut plan_es,
            &mut input,
        )
        .expect("plan es");
        let plan_es_text = String::from_utf8(plan_es).unwrap();
        assert!(plan_es_text.contains("Plan de ejecucion de WinDust"));
        assert!(plan_es_text.contains("Pasos planificados:"));
        assert!(plan_es_text.contains("Verificaciones previas:"));

        let mut doctor_es = Vec::new();
        execute_command_with_lang(
            &Commands::Doctor(DoctorArgs {
                fix: false,
                dry_run: false,
                json: false,
            }),
            Lang::Es,
            &backend,
            paths.clone(),
            &mut doctor_es,
            &mut input,
        )
        .expect("doctor es");
        let doctor_es_text = String::from_utf8(doctor_es).unwrap();
        assert!(doctor_es_text.contains("Estado: LIMPIO"));

        let mut maint_es = Vec::new();
        execute_command_with_lang(
            &Commands::Maintain(MaintainArgs {
                action: MaintainAction::List,
                dry_run: false,
                json: false,
            }),
            Lang::Es,
            &backend,
            paths,
            &mut maint_es,
            &mut input,
        )
        .expect("maintain list es");
        let maint_es_text = String::from_utf8(maint_es).unwrap();
        assert!(maint_es_text.contains("Tareas de mantenimiento de WinDust"));
    }

    #[test]
    fn unattend_generate_supports_file_stdout_json_es_and_rejects_invalid_input() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_elevated(false);
        let mut input = Cursor::new(Vec::new());

        // 1. Default offline USB mode written to file in Spanish
        let xml_path = tmp.path().join("autounattend.xml");
        let mut es_out = Vec::new();
        execute_command_with_lang(
            &Commands::Unattend(UnattendArgs {
                command: UnattendCommands::Generate(UnattendGenerateArgs {
                    profile: "safe-debloat".to_owned(),
                    output: xml_path.clone(),
                    username: "Alex".to_owned(),
                    computer_name: "WINDUST-LAB".to_owned(),
                    ui_language: "es-ES".to_owned(),
                    input_locale: "es-ES".to_owned(),
                    time_zone: "Romance Standard Time".to_owned(),
                    bypass_hw_checks: true,
                    windust_url: None,
                    windust_sha256: None,
                    no_windust: false,
                    json: false,
                }),
            }),
            Lang::Es,
            &backend,
            paths.clone(),
            &mut es_out,
            &mut input,
        )
        .expect("unattend generate to file should succeed");
        assert!(xml_path.is_file());
        let summary_es = String::from_utf8(es_out).unwrap();
        assert!(summary_es.contains("Generador Unattend de WinDust"));
        assert!(summary_es.contains("autounattend.xml generado correctamente"));
        let disk_xml = fs::read_to_string(&xml_path).unwrap();
        assert!(disk_xml.contains("<unattend"));
        assert!(disk_xml.contains("windowsPE"));
        assert!(disk_xml.contains("specialize"));
        assert!(disk_xml.contains("oobeSystem"));
        assert!(disk_xml.contains("BypassTPMCheck"));
        assert!(disk_xml.contains("safe-debloat"));

        // 2. Online SHA-256 mode with `--output -` and `--json`
        let sha = "a".repeat(64);
        let mut json_out = Vec::new();
        execute_command_with_lang(
            &Commands::Unattend(UnattendArgs {
                command: UnattendCommands::Generate(UnattendGenerateArgs {
                    profile: "stable".to_owned(),
                    output: PathBuf::from("-"),
                    username: "User".to_owned(),
                    computer_name: "WINDUST-PC".to_owned(),
                    ui_language: "en-US".to_owned(),
                    input_locale: "en-US".to_owned(),
                    time_zone: "UTC".to_owned(),
                    bypass_hw_checks: false,
                    windust_url: Some(
                        "https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe"
                            .to_owned(),
                    ),
                    windust_sha256: Some(sha.clone()),
                    no_windust: false,
                    json: true,
                }),
            }),
            Lang::En,
            &backend,
            paths.clone(),
            &mut json_out,
            &mut input,
        )
        .expect("unattend generate --json should succeed");
        let parsed: serde_json::Value =
            serde_json::from_slice(&json_out).expect("valid unattend json");
        assert!(parsed["output_path"].is_null());
        assert!(parsed["bytes"].as_u64().unwrap() > 100);
        let xml_str = parsed["xml"].as_str().unwrap();
        assert!(xml_str.contains(&sha));
        assert!(xml_str.contains("Get-FileHash"));
        assert!(!xml_str.contains("BypassTPMCheck"));

        // 3. Invalid username or non-GitHub URL must be rejected cleanly
        let mut bad_out = Vec::new();
        let err = execute_command(
            &Commands::Unattend(UnattendArgs {
                command: UnattendCommands::Generate(UnattendGenerateArgs {
                    profile: "safe-debloat".to_owned(),
                    output: PathBuf::from("-"),
                    username: "bad<user>".to_owned(),
                    computer_name: "WINDUST-PC".to_owned(),
                    ui_language: "en-US".to_owned(),
                    input_locale: "en-US".to_owned(),
                    time_zone: "UTC".to_owned(),
                    bypass_hw_checks: false,
                    windust_url: None,
                    windust_sha256: None,
                    no_windust: true,
                    json: false,
                }),
            }),
            &backend,
            paths,
            &mut bad_out,
            &mut input,
        )
        .expect_err("invalid username must be rejected");
        assert_eq!(err.code, ExitCode::ValidationOrPlanError);
    }

    #[test]
    fn plan_apply_and_export_wire_power_scheme_dns_and_app_presets() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_on_battery_device(true);
        let mut input = Cursor::new(Vec::new());

        // 1. `plan --json` includes SetPowerScheme, SetDns, ApplyAppPreset + battery warning
        let mut plan_json_out = Vec::new();
        execute_command(
            &Commands::Plan(PlanArgs {
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                catalog: None,
                allow_tier1: false,
                power_scheme: Some(windust_winops::PowerSchemePreset::UltimatePerformance),
                dns: Some(windust_winops::DnsPreset::Cloudflare),
                presets: vec![
                    windust_core::AppPresetId::SumatraPdf,
                    windust_core::AppPresetId::Mpv,
                ],
                json: true,
            }),
            &backend,
            paths.clone(),
            &mut plan_json_out,
            &mut input,
        )
        .expect("plan with power/dns/presets should succeed");

        let parsed: serde_json::Value = serde_json::from_slice(&plan_json_out).unwrap();
        let steps = parsed["plan"]["steps"].as_array().unwrap();
        assert!(steps.iter().any(|st| st["kind"] == "set_power_scheme"));
        assert!(steps.iter().any(|st| st["kind"] == "set_dns"));
        assert_eq!(
            steps
                .iter()
                .filter(|st| st["kind"] == "apply_app_preset")
                .count(),
            2
        );
        let checks = parsed["preflight"]["checks"].as_array().unwrap();
        assert!(
            checks
                .iter()
                .any(|c| c["id"] == "power_battery" && c["severity"] == "warn")
        );

        // 2. Text plan describes the new steps cleanly
        let mut plan_text_out = Vec::new();
        execute_command(
            &Commands::Plan(PlanArgs {
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                catalog: None,
                allow_tier1: false,
                power_scheme: Some(windust_winops::PowerSchemePreset::HighPerformance),
                dns: Some(windust_winops::DnsPreset::Quad9),
                presets: vec![windust_core::AppPresetId::WindowsTerminal],
                json: false,
            }),
            &backend,
            paths.clone(),
            &mut plan_text_out,
            &mut input,
        )
        .expect("text plan with power/dns/presets should succeed");
        let plan_text = String::from_utf8(plan_text_out).unwrap();
        assert!(plan_text.contains("[Power Scheme]"));
        assert!(plan_text.contains("[DNS]"));
        assert!(plan_text.contains("[App Preset]"));

        // 3. `apply` + `rollback` with power scheme and DNS against MockSystemBackend
        let mut apply_out = Vec::new();
        execute_command(
            &Commands::Apply(ApplyArgs {
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: Some(windust_winops::PowerSchemePreset::HighPerformance),
                dns: Some(windust_winops::DnsPreset::Quad9),
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            paths.clone(),
            &mut apply_out,
            &mut input,
        )
        .expect("apply with power+dns should succeed");
        assert_eq!(
            backend.power().active_power_scheme().unwrap(),
            windust_winops::POWER_SCHEME_HIGH_PERFORMANCE_GUID
        );
        assert_eq!(
            backend.dns().query_active_dns().unwrap().servers,
            vec!["9.9.9.9".to_owned(), "149.112.112.112".to_owned()]
        );

        let mut rb_out = Vec::new();
        execute_command(
            &Commands::Rollback(RollbackArgs {
                last: true,
                session: None,
                all: false,
                dry_run: false,
                yes: true,
            }),
            &backend,
            paths.clone(),
            &mut rb_out,
            &mut input,
        )
        .expect("rollback should restore power and dns");
        assert_eq!(
            backend.power().active_power_scheme().unwrap(),
            windust_winops::POWER_SCHEME_BALANCED_GUID
        );
        assert!(backend.dns().query_active_dns().unwrap().is_dhcp);

        // 4. `export --format ps1` emits plain PowerShell for power, DNS, and presets
        let mut ps1_out = Vec::new();
        execute_command(
            &Commands::Export(ExportArgs {
                output: PathBuf::from("-"),
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                format: ExportFormat::PowerShell,
                catalog: None,
                allow_tier1: false,
                power_scheme: Some(windust_winops::PowerSchemePreset::HighPerformance),
                dns: Some(windust_winops::DnsPreset::Cloudflare),
                presets: vec![windust_core::AppPresetId::Mpv],
            }),
            &backend,
            paths,
            &mut ps1_out,
            &mut input,
        )
        .expect("export ps1 with power/dns/presets should succeed");
        let ps1 = String::from_utf8(ps1_out).unwrap();
        assert!(ps1.contains("powercfg /setactive"));
        assert!(ps1.contains("netsh interface ipv4"));
        assert!(ps1.contains("mpv"));
    }

    #[test]
    fn spanish_prompts_accept_si_and_es_output_is_consistently_localized() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        let catalog = Catalog::load_embedded().unwrap();

        // 1. Export in Spanish
        let exported = tmp.path().join("es-profile.toml");
        let mut export_out = Vec::new();
        let mut empty_in = Cursor::new(Vec::new());
        execute_command_with_lang(
            &Commands::Export(ExportArgs {
                output: exported.clone(),
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                format: ExportFormat::Toml,
                catalog: None,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
            }),
            Lang::Es,
            &backend,
            paths.clone(),
            &mut export_out,
            &mut empty_in,
        )
        .expect("export es");
        let export_text = String::from_utf8(export_out).unwrap();
        assert!(export_text.contains("exportado"));

        // 2. Interactive apply in Spanish accepting "si\n"
        let profile_path = tmp.path().join("single-opt.toml");
        save_user_profile(
            &profile_path,
            &UserProfileFile {
                schema_version: windust_catalog::SCHEMA_VERSION,
                name: "single-opt".to_owned(),
                base_profile: None,
                apps: vec![],
                tweaks: vec![],
                optimizations: vec!["shell_show_file_extensions".to_owned()],
                ifeo_taskmgr_app: None,
            },
            &catalog,
        )
        .unwrap();

        let mut apply_out = Vec::new();
        let mut si_in = Cursor::new(b"si\n".to_vec());
        execute_command_with_lang(
            &Commands::Apply(ApplyArgs {
                profile: None,
                profile_file: Some(profile_path),
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: false,
                yes: false,
            }),
            Lang::Es,
            &backend,
            paths.clone(),
            &mut apply_out,
            &mut si_in,
        )
        .expect("spanish interactive apply with 'si' should succeed");
        let apply_text = String::from_utf8(apply_out).unwrap();
        assert!(apply_text.contains("[s/N]"));
        assert!(apply_text.contains("aplicado correctamente"));

        // 3. Interactive rollback in Spanish accepting "s\n"
        let mut rb_out = Vec::new();
        let mut s_in = Cursor::new(b"s\n".to_vec());
        execute_command_with_lang(
            &Commands::Rollback(RollbackArgs {
                last: true,
                session: None,
                all: false,
                dry_run: false,
                yes: false,
            }),
            Lang::Es,
            &backend,
            paths.clone(),
            &mut rb_out,
            &mut s_in,
        )
        .expect("spanish interactive rollback with 's' should succeed");
        let rb_text = String::from_utf8(rb_out).unwrap();
        assert!(rb_text.contains("Continuar revirtiendo"));
        assert!(rb_text.contains("Resumen de reversion"));

        // 4. Status / catalog status / drift-guard / upgrade in Spanish
        let mut status_out = Vec::new();
        execute_command_with_lang(
            &Commands::Status(StatusArgs { json: false }),
            Lang::Es,
            &backend,
            paths.clone(),
            &mut status_out,
            &mut empty_in,
        )
        .expect("status es");
        let status_text = String::from_utf8(status_out).unwrap();
        assert!(status_text.contains("optimizaciones"));
        assert!(status_text.contains("Guardia:"));
        assert!(!status_text.contains("optimizations"));

        let mut cat_out = Vec::new();
        execute_command_with_lang(
            &Commands::Catalog(CatalogArgs {
                command: CatalogCommands::Status(CatalogStatusArgs { json: false }),
            }),
            Lang::Es,
            &backend,
            paths.clone(),
            &mut cat_out,
            &mut empty_in,
        )
        .expect("catalog status es");
        let cat_text = String::from_utf8(cat_out).unwrap();
        assert!(cat_text.contains("Confianza:"));
        assert!(cat_text.contains("Contenido:"));

        let mut dg_out = Vec::new();
        execute_command_with_lang(
            &Commands::DriftGuard(DriftGuardArgs {
                command: DriftGuardCommands::Status(DriftGuardStatusArgs { json: false }),
            }),
            Lang::Es,
            &backend,
            paths,
            &mut dg_out,
            &mut empty_in,
        )
        .expect("drift-guard status es");
        let dg_text = String::from_utf8(dg_out).unwrap();
        assert!(dg_text.contains("Desactivado"));
    }

    #[test]
    fn non_admin_interactive_rollback_fails_fast_before_prompting() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        let mut out = Vec::new();
        let mut input = Cursor::new(Vec::new());

        // Apply HKLM profile while elevated
        execute_command(
            &Commands::Apply(ApplyArgs {
                profile: Some("safe-debloat".to_owned()),
                profile_file: None,
                catalog: None,
                dry_run: false,
                keep_partial: false,
                skip_restore_point: true,
                force_pending_reboot: false,
                allow_tier1: false,
                power_scheme: None,
                dns: None,
                presets: vec![],
                non_interactive: true,
                yes: true,
            }),
            &backend,
            paths.clone(),
            &mut out,
            &mut input,
        )
        .expect("elevated apply should succeed");

        // Drop elevation and run interactive rollback without `--yes`:
        // MUST fail fast with PreflightOrUacBlocked before prompting `[y/N]`.
        backend.set_elevated(false);
        let mut rb_out = Vec::new();
        let err = execute_command(
            &Commands::Rollback(RollbackArgs {
                last: true,
                session: None,
                all: false,
                dry_run: false,
                yes: false,
            }),
            &backend,
            paths,
            &mut rb_out,
            &mut input,
        )
        .expect_err("non-admin rollback touching HKLM must fail fast");

        assert_eq!(err.code, ExitCode::PreflightOrUacBlocked);
        assert!(err.hint.as_deref().unwrap_or("").contains("Administrator"));
        let rb_text = String::from_utf8(rb_out).unwrap();
        assert!(!rb_text.contains("[y/N]"));
    }

    #[test]
    fn status_empty_history_renders_none_and_cli_sources_contain_zero_emojis() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(&tmp);
        let backend = MockSystemBackend::new();
        backend.set_elevated(false);
        let mut out = Vec::new();
        let mut input = Cursor::new(Vec::new());

        execute_command(
            &Commands::Status(StatusArgs { json: false }),
            &backend,
            paths,
            &mut out,
            &mut input,
        )
        .expect("status should succeed");
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Journal History (0 total):\n  (none)"));

        // Verify zero emojis in all CLI/TUI source files
        for rel in [
            "src/main.rs",
            "src/cli.rs",
            "src/commands.rs",
            "src/tui/mod.rs",
            "src/tui/app.rs",
            "src/tui/ui.rs",
        ] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
            let src = fs::read_to_string(&path).expect("read cli source file");
            assert!(
                !src.chars().any(|ch| {
                    let cp = ch as u32;
                    (0x1F300..=0x1FAFF).contains(&cp)
                        || (0x2600..=0x27BF).contains(&cp)
                        || (0xFE00..=0xFE0F).contains(&cp)
                }),
                "emoji found in {rel}"
            );
        }
    }
}
