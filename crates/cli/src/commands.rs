use std::io::{BufRead, Write};
use std::path::Path;

use serde::Serialize;
use windust_catalog::{
    Catalog, CatalogError, Tier, UserProfileFile, load_user_profile, save_user_profile,
    user_profile_from_builtin,
};
use windust_core::{
    ApplyOptions, ApplyReport, CheckSeverity, CoreError, DoctorFixReport, DoctorReport, DriftItem,
    Engine, ExecutionPlan, PlanOptions, PlanSource, PlanStep, PreflightOptions, PreflightReport,
    RollbackReport, SessionKind, SessionStatus, StatusReport, WinDustPaths,
};
use windust_winops::{InstallProbe, RegValue, SystemBackend, WinOpsError};

use crate::cli::{
    ApplyArgs, Commands, DEFAULT_PROFILE, DoctorArgs, ExportArgs, PlanArgs, RollbackArgs,
    StatusArgs,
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
        Self::new(ExitCode::ValidationOrPlanError, err.to_string()).with_hint(
            "Verify your catalog.toml or profile.toml syntax, GitHub HTTPS URLs, and 64-hex SHA-256 digests.",
        )
    }
}

impl From<WinOpsError> for CliError {
    fn from(err: WinOpsError) -> Self {
        match &err {
            WinOpsError::Sha256Mismatch { .. }
            | WinOpsError::DownloadRejected { .. }
            | WinOpsError::DownloadTooLarge { .. }
            | WinOpsError::ZipSlipDetected(_) => Self::new(
                ExitCode::PrefetchOrIntegrityError,
                format!("Security/integrity check failed: {err}"),
            )
            .with_hint("Zero OS changes were made. Verify the catalog SHA-256 hash and asset URL."),
            WinOpsError::AccessDenied(_) => Self::new(
                ExitCode::PreflightOrUacBlocked,
                format!("Access denied: {err}"),
            )
            .with_hint("Re-run from an elevated Administrator terminal."),
            _ => Self::new(ExitCode::GeneralError, err.to_string()),
        }
    }
}

impl From<CoreError> for CliError {
    fn from(err: CoreError) -> Self {
        match &err {
            CoreError::Catalog(_) | CoreError::InvalidPlan(_) | CoreError::InvalidSessionId(_) => {
                Self::new(ExitCode::ValidationOrPlanError, err.to_string())
            }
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
            CoreError::NoActiveSessions | CoreError::SessionNotFound(_) => {
                Self::new(ExitCode::ValidationOrPlanError, err.to_string())
            }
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

/// Loads either an external validated `catalog.toml` or the embedded catalog.
pub fn load_catalog(catalog_path: Option<&Path>) -> Result<Catalog, CliError> {
    match catalog_path {
        Some(path) => Ok(Catalog::load_from_path(path)?),
        None => Ok(Catalog::load_embedded()?),
    }
}

/// Dispatches any CLI subcommand against the given `SystemBackend` and `WinDustPaths`.
pub fn execute_command(
    command: &Commands,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
    input: &mut dyn BufRead,
) -> Result<(), CliError> {
    match command {
        Commands::Plan(args) => run_plan(args, backend, paths, out),
        Commands::Apply(args) => run_apply(args, backend, paths, out, input),
        Commands::Rollback(args) => run_rollback(args, backend, paths, out, input),
        Commands::Status(args) => run_status(args, backend, paths, out),
        Commands::Doctor(args) => run_doctor(args, backend, paths, out),
        Commands::Export(args) => run_export(args, out),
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
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let catalog = load_catalog(args.catalog.as_deref())?;
    let engine = Engine::new(backend, &catalog, paths);
    let source = resolve_plan_source(
        args.profile.as_deref(),
        args.profile_file.as_deref(),
        &catalog,
    )?;
    let plan = engine.plan(&source, &PlanOptions::default())?;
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

    render_plan_text(&plan, &preflight, out)?;
    Ok(())
}

pub fn run_apply(
    args: &ApplyArgs,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
    input: &mut dyn BufRead,
) -> Result<(), CliError> {
    let catalog = load_catalog(args.catalog.as_deref())?;
    let engine = Engine::new(backend, &catalog, paths);
    let source = resolve_plan_source(
        args.profile.as_deref(),
        args.profile_file.as_deref(),
        &catalog,
    )?;
    let plan = engine.plan(
        &source,
        &PlanOptions {
            skip_restore_point: args.skip_restore_point,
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
        render_plan_text(&plan, &preview_preflight, out)?;
        if preview_preflight.has_blocking() {
            return Err(CoreError::PreflightBlocked(Box::new(preview_preflight)).into());
        }
        let prompt = format!(
            "Proceed to apply profile '{}' ({} steps)? [y/N]: ",
            plan.profile_name,
            plan.steps.len()
        );
        if !prompt_yes_no(&prompt, out, input)? {
            write_line(out, "Apply cancelled by user (0 changes made).")?;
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
    render_apply_report(&report, out)?;

    // Post-apply interactive prompt for default apps:
    // NEVER auto-open, NEVER prompt in --dry-run or --non-interactive.
    if !args.non_interactive && !args.dry_run && report.suggests_default_apps {
        let confirmed = prompt_yes_no(
            "One or more apps can replace Windows defaults. Open Windows Default Apps settings (ms-settings:defaultapps)? [y/N]: ",
            out,
            input,
        )?;
        if confirmed {
            match backend.inspector().open_default_apps_settings() {
                Ok(()) => write_line(out, "Opened Windows Default Apps settings.")?,
                Err(err) => {
                    write_line(
                        out,
                        &format!("Warning: could not open Default Apps settings: {err}"),
                    )?;
                }
            }
        }
    }

    Ok(())
}

pub fn run_rollback(
    args: &RollbackArgs,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
    input: &mut dyn BufRead,
) -> Result<(), CliError> {
    let catalog = Catalog::load_embedded()?;
    let engine = Engine::new(backend, &catalog, paths);
    let target = args.target();

    if !args.dry_run && !args.yes {
        let preview = engine.rollback(target.clone(), true)?;
        render_rollback_report(&preview, out)?;
        let prompt = format!(
            "Proceed to roll back {} session(s) ({} action(s))? [y/N]: ",
            preview.reverted_sessions.len(),
            preview.actions.len()
        );
        if !prompt_yes_no(&prompt, out, input)? {
            write_line(out, "Rollback cancelled by user (0 changes made).")?;
            return Ok(());
        }
    }

    let report = engine.rollback(target, args.dry_run)?;
    render_rollback_report(&report, out)?;
    Ok(())
}

pub fn run_status(
    args: &StatusArgs,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let catalog = Catalog::load_embedded()?;
    let engine = Engine::new(backend, &catalog, paths);
    let report = engine.status()?;

    if args.json {
        write_json(out, &report)?;
        return Ok(());
    }

    render_status_report(&report, out)?;
    Ok(())
}

pub fn run_doctor(
    args: &DoctorArgs,
    backend: &dyn SystemBackend,
    paths: WinDustPaths,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let catalog = Catalog::load_embedded()?;
    let engine = Engine::new(backend, &catalog, paths);

    if args.fix {
        let fix_report = engine.doctor_fix(args.dry_run)?;
        if args.json {
            write_json(out, &fix_report)?;
            return Ok(());
        }
        render_doctor_fix_report(&fix_report, out)?;
    } else {
        let report = engine.doctor()?;
        if args.json {
            write_json(out, &report)?;
            return Ok(());
        }
        render_doctor_report(&report, out)?;
    }

    Ok(())
}

pub fn run_export(args: &ExportArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let catalog = load_catalog(args.catalog.as_deref())?;
    let profile_id = args.profile.as_deref().unwrap_or(DEFAULT_PROFILE);
    let user_profile: UserProfileFile = user_profile_from_builtin(&catalog, profile_id)?;
    save_user_profile(&args.output, &user_profile, &catalog)?;
    write_line(
        out,
        &format!(
            "Exported profile '{}' ({} apps, {} optimizations, {} tweaks) to {}",
            user_profile.name,
            user_profile.apps.len(),
            user_profile.optimizations.len(),
            user_profile.tweaks.len(),
            args.output.display()
        ),
    )?;
    Ok(())
}

fn prompt_yes_no(
    prompt: &str,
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
    let answer = line.trim().to_ascii_lowercase();
    Ok(matches!(answer.as_str(), "y" | "yes"))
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
    out: &mut dyn Write,
) -> Result<(), CliError> {
    write_line(
        out,
        &format!("WinDust Execution Plan — {}", plan.profile_name),
    )?;
    write_line(out, "==================================================")?;
    write_line(
        out,
        &format!(
            "Apps: {} | Optimizations: {} | Steps: {} | Requires Admin: {} | Suggests Default Apps: {}",
            plan.apps.len(),
            plan.optimizations.len(),
            plan.steps.len(),
            if plan.requires_admin { "yes" } else { "no" },
            if plan.suggests_default_apps {
                "yes"
            } else {
                "no"
            },
        ),
    )?;

    if !plan.warnings.is_empty() {
        write_line(out, "\nWarnings:")?;
        for w in &plan.warnings {
            write_line(out, &format!("  [WARN] {w}"))?;
        }
    }

    write_line(out, "\nPlanned Steps:")?;
    if plan.steps.is_empty() {
        write_line(out, "  (none)")?;
    } else {
        for (idx, step) in plan.steps.iter().enumerate() {
            let admin_tag = if step.requires_admin() {
                " [ADMIN]"
            } else {
                ""
            };
            write_line(
                out,
                &format!("  {}. {}{}", idx + 1, describe_plan_step(step), admin_tag),
            )?;
        }
    }

    render_preflight_section(preflight, out)?;
    Ok(())
}

fn render_preflight_section(
    preflight: &PreflightReport,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    write_line(out, "\nPre-Flight Checks:")?;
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

fn render_apply_report(report: &ApplyReport, out: &mut dyn Write) -> Result<(), CliError> {
    if report.dry_run {
        write_line(
            out,
            &format!(
                "[DRY-RUN] Preview for profile '{}' (0 OS mutations, 0 journal files written)",
                report.plan.profile_name
            ),
        )?;
        render_plan_text(&report.plan, &report.preflight, out)?;
        return Ok(());
    }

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
    if !report.warnings.is_empty() {
        write_line(out, "  Warnings:")?;
        for w in &report.warnings {
            write_line(out, &format!("    - {w}"))?;
        }
    }
    Ok(())
}

fn render_rollback_report(report: &RollbackReport, out: &mut dyn Write) -> Result<(), CliError> {
    let prefix = if report.dry_run { "[DRY-RUN] " } else { "" };
    write_line(
        out,
        &format!(
            "{prefix}Rollback summary — {} session(s), {} action(s)",
            report.reverted_sessions.len(),
            report.actions.len()
        ),
    )?;
    for sid in &report.reverted_sessions {
        write_line(out, &format!("  Session: {sid}"))?;
    }
    for action in &report.actions {
        let skipped = if action.skipped { " [SKIPPED]" } else { "" };
        write_line(
            out,
            &format!("    - [{}] {}{}", action.kind, action.detail, skipped),
        )?;
    }
    if !report.skipped_preexisting.is_empty() {
        write_line(
            out,
            &format!(
                "  Preserved preexisting apps (not uninstalled): {}",
                report.skipped_preexisting.join(", ")
            ),
        )?;
    }
    for w in &report.warnings {
        write_line(out, &format!("  [WARN] {w}"))?;
    }
    Ok(())
}

fn render_status_report(report: &StatusReport, out: &mut dyn Write) -> Result<(), CliError> {
    write_line(out, "WinDust Status")?;
    write_line(out, "==================================================")?;
    write_line(out, &format!("Home:    {}", report.paths.home.display()))?;
    write_line(out, &format!("Apps:    {}", report.paths.apps.display()))?;
    write_line(out, &format!("Cache:   {}", report.paths.cache.display()))?;
    write_line(out, &format!("Journal: {}", report.paths.journal.display()))?;

    render_preflight_section(&report.preflight, out)?;

    write_line(
        out,
        &format!("\nActive Sessions ({}):", report.active_sessions.len()),
    )?;
    if report.active_sessions.is_empty() {
        write_line(out, "  (none)")?;
    } else {
        for s in &report.active_sessions {
            let parent = s
                .parent_apply_session_id
                .as_deref()
                .map(|p| format!(" (parent: {p})"))
                .unwrap_or_default();
            write_line(
                out,
                &format!(
                    "  - [{}] {} | {} | {} | {} entries{}",
                    format_session_kind(s.session_kind),
                    s.id,
                    s.profile_name,
                    format_session_status(s.status),
                    s.entry_count,
                    parent
                ),
            )?;
        }
    }

    write_line(
        out,
        &format!("\nManaged Applications ({}):", report.managed_apps.len()),
    )?;
    if report.managed_apps.is_empty() {
        write_line(out, "  (none)")?;
    } else {
        for app in &report.managed_apps {
            let pre = if app.preexisting {
                " [preexisting]"
            } else {
                ""
            };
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
        &format!("\nJournal History ({} total):", report.history.len()),
    )?;
    for s in report.history.iter().rev().take(10) {
        write_line(
            out,
            &format!(
                "  - [{}] {} | {} | {} | {}",
                format_session_kind(s.session_kind),
                s.created_at.format("%Y-%m-%d %H:%M UTC"),
                s.profile_name,
                format_session_status(s.status),
                s.id
            ),
        )?;
    }
    Ok(())
}

fn render_doctor_report(report: &DoctorReport, out: &mut dyn Write) -> Result<(), CliError> {
    write_line(
        out,
        &format!(
            "WinDust Doctor — checked {} active session(s)",
            report.checked_sessions
        ),
    )?;
    write_line(out, "==================================================")?;
    if report.is_clean() {
        write_line(out, "Status: CLEAN (0 drift items detected)")?;
        return Ok(());
    }
    write_line(
        out,
        &format!(
            "Status: DRIFT DETECTED ({} item(s), requires Admin to fix: {})",
            report.drift_count(),
            if report.requires_admin_to_fix {
                "yes"
            } else {
                "no"
            }
        ),
    )?;
    for item in &report.items {
        write_line(out, &format!("  - {}", describe_drift_item(item)))?;
    }
    write_line(
        out,
        "\nRun `windust doctor --fix` to repair drifted items transactionally.",
    )?;
    Ok(())
}

fn render_doctor_fix_report(fix: &DoctorFixReport, out: &mut dyn Write) -> Result<(), CliError> {
    if fix.dry_run {
        write_line(out, "[DRY-RUN] Doctor repair preview (0 OS mutations):")?;
        render_doctor_report(&fix.report, out)?;
        return Ok(());
    }
    if fix.report.is_clean() {
        write_line(out, "Doctor: system is already clean (0 repairs needed).")?;
        return Ok(());
    }
    write_line(
        out,
        &format!(
            "Doctor repaired {} drift item(s) in Repair session {}",
            fix.repaired_count,
            fix.session_id.as_deref().unwrap_or("<none>")
        ),
    )?;
    if let Some(parent) = &fix.parent_apply_session_id {
        write_line(out, &format!("  Linked to parent Apply session: {parent}"))?;
    }
    for w in &fix.warnings {
        write_line(out, &format!("  [WARN] {w}"))?;
    }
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
        PlanStep::ConfigureAutostart {
            app_id,
            run_value_name,
            ..
        } => format!("Autostart HKCU\\Run\\{run_value_name} ({app_id})"),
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
    }
}

fn format_opt_reg(val: Option<&RegValue>) -> String {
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
        assert_eq!(status_json["active_sessions"].as_array().unwrap().len(), 0);
        assert!(status_json["paths"]["home"].is_string());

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
                catalog: None,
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
                catalog: None,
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
}
