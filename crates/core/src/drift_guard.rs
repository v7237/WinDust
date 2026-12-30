use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use windust_winops::{DriftGuardTrigger, ScheduledTaskSpec, SystemBackend, quote_windows_path};

use crate::doctor::DoctorReport;
use crate::error::CoreError;
use crate::paths::WinDustPaths;
use crate::v03_contracts::{DRIFT_GUARD_TASK_PATH, DriftGuardConfig, DriftGuardStatus};

/// Persisted metadata filename inside `paths.home` recording Drift Guard settings.
pub const DRIFT_GUARD_CONFIG_FILENAME: &str = "drift-guard.json";

/// Persisted latest diagnostic report filename inside `paths.home`.
pub const DRIFT_GUARD_REPORT_FILENAME: &str = "drift-guard-latest.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DriftGuardMetadata {
    auto_fix: bool,
    trigger: DriftGuardTrigger,
    updated_at: DateTime<Utc>,
}

/// Returns the canonical metadata path (`<WINDUST_HOME>/drift-guard.json`).
#[must_use]
pub fn drift_guard_config_path(paths: &WinDustPaths) -> PathBuf {
    paths.home.join(DRIFT_GUARD_CONFIG_FILENAME)
}

/// Returns the canonical latest report path (`<WINDUST_HOME>/drift-guard-latest.json`).
#[must_use]
pub fn drift_guard_report_path(paths: &WinDustPaths) -> PathBuf {
    paths.home.join(DRIFT_GUARD_REPORT_FILENAME)
}

/// Enables or updates the lightweight `\WinDust\DriftGuard` scheduled task.
///
/// Safety invariant: `DriftGuardConfig::default()` has `auto_fix: false` (diagnostic/notify-only
/// running `doctor --json` with zero OS mutations). `--auto-fix` is strictly opt-in.
pub fn enable_drift_guard(
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
    windust_exe: &Path,
    config: &DriftGuardConfig,
) -> Result<DriftGuardStatus, CoreError> {
    // Validate the executable path up front (rejects empty paths, embedded quotes, NUL/CR/LF).
    let _ = quote_windows_path(windust_exe)?;

    let args = if config.auto_fix {
        vec!["doctor".to_owned(), "--fix".to_owned(), "--json".to_owned()]
    } else {
        vec!["doctor".to_owned(), "--json".to_owned()]
    };

    let spec = ScheduledTaskSpec {
        task_path: DRIFT_GUARD_TASK_PATH.to_owned(),
        executable: windust_exe.to_path_buf(),
        args,
        trigger: config.trigger,
        run_elevated: config.auto_fix,
    };

    backend.tasks().create_or_update_windust_task(&spec)?;

    fs::create_dir_all(&paths.home)?;
    let meta = DriftGuardMetadata {
        auto_fix: config.auto_fix,
        trigger: config.trigger,
        updated_at: Utc::now(),
    };
    write_json_atomic(&drift_guard_config_path(paths), &meta)?;

    Ok(DriftGuardStatus {
        enabled: true,
        auto_fix: config.auto_fix,
        task_path: DRIFT_GUARD_TASK_PATH.to_owned(),
        last_report_path: drift_guard_report_path(paths),
    })
}

/// Disables and deletes the `\WinDust\DriftGuard` scheduled task (strictly within `\WinDust\`).
pub fn disable_drift_guard(
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
) -> Result<DriftGuardStatus, CoreError> {
    backend.tasks().delete_windust_task(DRIFT_GUARD_TASK_PATH)?;

    let cfg_path = drift_guard_config_path(paths);
    if cfg_path.is_file() {
        let _ = fs::remove_file(&cfg_path);
    }

    Ok(DriftGuardStatus {
        enabled: false,
        auto_fix: false,
        task_path: DRIFT_GUARD_TASK_PATH.to_owned(),
        last_report_path: drift_guard_report_path(paths),
    })
}

/// Queries the current status of `\WinDust\DriftGuard` without mutating the OS or filesystem.
pub fn query_drift_guard_status(
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
) -> Result<DriftGuardStatus, CoreError> {
    let state = backend.tasks().query_task(DRIFT_GUARD_TASK_PATH)?;
    let enabled = state.exists && state.enabled;

    let meta = read_metadata(&drift_guard_config_path(paths));
    let auto_fix = if enabled {
        meta.is_some_and(|m| m.auto_fix)
    } else {
        false
    };

    Ok(DriftGuardStatus {
        enabled,
        auto_fix,
        task_path: DRIFT_GUARD_TASK_PATH.to_owned(),
        last_report_path: drift_guard_report_path(paths),
    })
}

/// Atomically persists a diagnostic [`DoctorReport`] to `<WINDUST_HOME>/drift-guard-latest.json`.
pub fn save_drift_guard_report(
    paths: &WinDustPaths,
    report: &DoctorReport,
) -> Result<PathBuf, CoreError> {
    fs::create_dir_all(&paths.home)?;
    let dest = drift_guard_report_path(paths);
    write_json_atomic(&dest, report)?;
    Ok(dest)
}

fn read_metadata(path: &Path) -> Option<DriftGuardMetadata> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_json_atomic<T: Serialize>(dest: &Path, value: &T) -> Result<(), CoreError> {
    let payload = serde_json::to_vec_pretty(value)?;
    let tmp = dest.with_extension("json.tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(&payload)?;
        file.sync_all()?;
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&tmp, dest)?;
    Ok(())
}
