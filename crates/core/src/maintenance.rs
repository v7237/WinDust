use std::sync::atomic::{AtomicBool, Ordering};

use windust_winops::{MaintenanceLogEvent, MaintenanceResult, MaintenanceTaskId, SystemBackend};

use crate::error::CoreError;
use crate::preflight::uac_blocking_report;
use crate::v03_contracts::MaintenanceTaskInfo;

/// Returns read-only metadata for all curated 1-click maintenance tasks.
#[must_use]
pub fn list_maintenance_tasks() -> Vec<MaintenanceTaskInfo> {
    MaintenanceTaskInfo::all()
}

/// Runs a 1-click maintenance task with granular UAC enforcement, optional `dry_run` preview,
/// live line-by-line log streaming, and cooperative cancellation via `cancel`.
pub fn run_maintenance_task(
    backend: &dyn SystemBackend,
    task: MaintenanceTaskId,
    dry_run: bool,
    cancel: &AtomicBool,
    on_log: &mut dyn FnMut(MaintenanceLogEvent),
) -> Result<MaintenanceResult, CoreError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CoreError::MaintenanceCancelled(task.title().to_owned()));
    }

    if dry_run {
        on_log(MaintenanceLogEvent {
            task,
            line: format!(
                "[dry-run] Would run '{}' (requires_admin={}, reboot_recommended={}): {}",
                task.title(),
                task.requires_admin(),
                task.reboot_recommended(),
                task.description()
            ),
            is_stderr: false,
        });
        return Ok(MaintenanceResult {
            task,
            succeeded: true,
            exit_code: Some(0),
            reboot_recommended: task.reboot_recommended(),
            summary: format!("Dry-run preview: {}", task.title()),
        });
    }

    if task.requires_admin() && !backend.inspector().is_elevated()? {
        return Err(CoreError::PreflightBlocked(Box::new(uac_blocking_report(
            &format!("maintenance task '{}'", task.title()),
        ))));
    }

    match backend.maintenance().run_maintenance(task, cancel, on_log) {
        Ok(result) => Ok(result),
        Err(err) => {
            if cancel.load(Ordering::Relaxed) {
                Err(CoreError::MaintenanceCancelled(task.title().to_owned()))
            } else {
                Err(CoreError::WinOps(err))
            }
        }
    }
}
