use serde::{Deserialize, Serialize};
use windust_winops::{SystemBackend, WindowsEdition};

use crate::paths::WinDustPaths;
use crate::planner::{ExecutionPlan, PlanStep};

/// Minimum supported Windows 11 OS build number (Windows 11 21H2 = 22000).
pub const MIN_WINDOWS_BUILD: u32 = 22_000;

/// Default minimum free disk space required on the target volume (512 MiB).
pub const DEFAULT_MIN_FREE_DISK_BYTES: u64 = 512 * 1024 * 1024;

/// Severity level for an individual pre-flight check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckSeverity {
    Ok,
    Warn,
    Blocking,
}

/// Outcome of a single pre-flight check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightCheck {
    pub id: String,
    pub title: String,
    pub severity: CheckSeverity,
    pub message: String,
}

/// Structured report produced by pre-flight inspection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub checks: Vec<PreflightCheck>,
}

impl PreflightReport {
    /// Returns true if no check is `CheckSeverity::Blocking`.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        !self.has_blocking()
    }

    /// Returns true if at least one check is `CheckSeverity::Blocking`.
    #[must_use]
    pub fn has_blocking(&self) -> bool {
        self.checks
            .iter()
            .any(|check| check.severity == CheckSeverity::Blocking)
    }

    /// Returns all blocking checks.
    #[must_use]
    pub fn blocking_checks(&self) -> Vec<&PreflightCheck> {
        self.checks
            .iter()
            .filter(|check| check.severity == CheckSeverity::Blocking)
            .collect()
    }

    /// Returns all warning checks.
    #[must_use]
    pub fn warning_checks(&self) -> Vec<&PreflightCheck> {
        self.checks
            .iter()
            .filter(|check| check.severity == CheckSeverity::Warn)
            .collect()
    }
}

/// Tunable knobs for running pre-flight checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreflightOptions {
    pub dry_run: bool,
    pub force_pending_reboot: bool,
    pub min_free_disk_bytes: u64,
}

impl Default for PreflightOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            force_pending_reboot: false,
            min_free_disk_bytes: DEFAULT_MIN_FREE_DISK_BYTES,
        }
    }
}

/// Executes all pre-flight checks without mutating the OS.
///
/// When `plan` is `None` (read-only `status`) or `options.dry_run` is `true`,
/// UAC elevation and pending-reboot checks never block execution.
#[must_use]
pub fn run_preflight(
    plan: Option<&ExecutionPlan>,
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
    options: PreflightOptions,
) -> PreflightReport {
    let inspector = backend.inspector();
    let mut checks = Vec::with_capacity(6);

    // 1. Windows 11 build >= 22000 (always blocking if below threshold).
    checks.push(match inspector.windows_build() {
        Ok(build) if build >= MIN_WINDOWS_BUILD => PreflightCheck {
            id: "windows_build".to_owned(),
            title: "Windows 11 Build".to_owned(),
            severity: CheckSeverity::Ok,
            message: format!("Windows 11 build {build} (>= {MIN_WINDOWS_BUILD})"),
        },
        Ok(build) => PreflightCheck {
            id: "windows_build".to_owned(),
            title: "Windows 11 Build".to_owned(),
            severity: CheckSeverity::Blocking,
            message: format!(
                "Windows 11 build >= {MIN_WINDOWS_BUILD} is required; detected build {build}"
            ),
        },
        Err(err) => PreflightCheck {
            id: "windows_build".to_owned(),
            title: "Windows 11 Build".to_owned(),
            severity: CheckSeverity::Blocking,
            message: format!("failed to detect Windows build: {err}"),
        },
    });

    // 2. Granular UAC privilege check.
    let requires_admin = plan.is_some_and(|p| p.requires_admin);
    checks.push(match inspector.is_elevated() {
        Ok(elevated) => {
            if plan.is_none() || options.dry_run || !requires_admin {
                let note = if options.dry_run && requires_admin && !elevated {
                    "dry-run mode does not require Administrator privileges (real apply will require UAC)"
                        .to_owned()
                } else if elevated {
                    "running elevated; Administrator privileges not required for this operation"
                        .to_owned()
                } else {
                    "Administrator privileges not required for this operation".to_owned()
                };
                PreflightCheck {
                    id: "uac_privileges".to_owned(),
                    title: "UAC Privileges".to_owned(),
                    severity: CheckSeverity::Ok,
                    message: note,
                }
            } else if elevated {
                PreflightCheck {
                    id: "uac_privileges".to_owned(),
                    title: "UAC Privileges".to_owned(),
                    severity: CheckSeverity::Ok,
                    message: "running with Administrator privileges".to_owned(),
                }
            } else {
                PreflightCheck {
                    id: "uac_privileges".to_owned(),
                    title: "UAC Privileges".to_owned(),
                    severity: CheckSeverity::Blocking,
                    message: "Administrator privileges (UAC) are required because this plan modifies HKLM, SCM, IFEO, or creates a Restore Point".to_owned(),
                }
            }
        }
        Err(err) => {
            let severity = if plan.is_some() && !options.dry_run && requires_admin {
                CheckSeverity::Blocking
            } else {
                CheckSeverity::Warn
            };
            PreflightCheck {
                id: "uac_privileges".to_owned(),
                title: "UAC Privileges".to_owned(),
                severity,
                message: format!("failed to determine elevation status: {err}"),
            }
        }
    });

    // 3. WinGet availability (blocking only when a plan step has no github_release fallback).
    let winget_available = inspector.winget_available();
    checks.push(if let Some(plan) = plan {
        let mut winget_only_blocked = Vec::new();
        let mut fallback_apps = Vec::new();
        for step in &plan.steps {
            if let PlanStep::InstallApp {
                app_id,
                fallback_from_winget,
                winget_only_unavailable,
                ..
            } = step
            {
                if *winget_only_unavailable {
                    winget_only_blocked.push(app_id.as_str());
                } else if *fallback_from_winget {
                    fallback_apps.push(app_id.as_str());
                }
            }
        }

        if !winget_only_blocked.is_empty() {
            PreflightCheck {
                id: "winget_availability".to_owned(),
                title: "WinGet Availability".to_owned(),
                severity: CheckSeverity::Blocking,
                message: format!(
                    "WinGet is unavailable and required (no github_release fallback) for: {}",
                    winget_only_blocked.join(", ")
                ),
            }
        } else if !fallback_apps.is_empty() {
            PreflightCheck {
                id: "winget_availability".to_owned(),
                title: "WinGet Availability".to_owned(),
                severity: CheckSeverity::Warn,
                message: format!(
                    "WinGet is unavailable; falling back to verified github_release for: {}",
                    fallback_apps.join(", ")
                ),
            }
        } else if winget_available {
            PreflightCheck {
                id: "winget_availability".to_owned(),
                title: "WinGet Availability".to_owned(),
                severity: CheckSeverity::Ok,
                message: "WinGet is available".to_owned(),
            }
        } else {
            PreflightCheck {
                id: "winget_availability".to_owned(),
                title: "WinGet Availability".to_owned(),
                severity: CheckSeverity::Ok,
                message: "WinGet is unavailable, but no plan step depends on it".to_owned(),
            }
        }
    } else if winget_available {
        PreflightCheck {
            id: "winget_availability".to_owned(),
            title: "WinGet Availability".to_owned(),
            severity: CheckSeverity::Ok,
            message: "WinGet is available".to_owned(),
        }
    } else {
        PreflightCheck {
            id: "winget_availability".to_owned(),
            title: "WinGet Availability".to_owned(),
            severity: CheckSeverity::Warn,
            message: "WinGet is not available on PATH; WinGet-only apps cannot be installed"
                .to_owned(),
        }
    });

    // 4. Free disk space >= min_free_disk_bytes (default 512 MiB).
    let min_mib = options.min_free_disk_bytes / (1024 * 1024);
    checks.push(match inspector.free_disk_bytes(&paths.home) {
        Ok(free_bytes) if free_bytes >= options.min_free_disk_bytes => {
            let free_mib = free_bytes / (1024 * 1024);
            PreflightCheck {
                id: "disk_space".to_owned(),
                title: "Free Disk Space".to_owned(),
                severity: CheckSeverity::Ok,
                message: format!("{free_mib} MiB available (minimum {min_mib} MiB)"),
            }
        }
        Ok(free_bytes) => {
            let free_mib = free_bytes / (1024 * 1024);
            PreflightCheck {
                id: "disk_space".to_owned(),
                title: "Free Disk Space".to_owned(),
                severity: CheckSeverity::Blocking,
                message: format!(
                    "only {free_mib} MiB free on target volume; at least {min_mib} MiB required"
                ),
            }
        }
        Err(err) => PreflightCheck {
            id: "disk_space".to_owned(),
            title: "Free Disk Space".to_owned(),
            severity: CheckSeverity::Blocking,
            message: format!("failed to inspect free disk space: {err}"),
        },
    });

    // 5. Pending Windows Update reboot:
    //    - CBS (RebootPending) and Windows Update (RebootRequired) are blocking unless overridden.
    //    - PendingFileRenameOperations alone is a non-blocking warning.
    checks.push(match inspector.has_pending_reboot() {
        Ok(status) if !status.pending => PreflightCheck {
            id: "pending_reboot".to_owned(),
            title: "Pending Reboot".to_owned(),
            severity: CheckSeverity::Ok,
            message: "no pending Windows Update reboot detected".to_owned(),
        },
        Ok(status) if status.has_blocking_reboot() => {
            let blocking = if status.blocking_reasons.is_empty() {
                status.reasons.join(", ")
            } else {
                status.blocking_reasons.join(", ")
            };
            let suffix = if status.warning_reasons.is_empty() {
                String::new()
            } else {
                format!("; warnings: {}", status.warning_reasons.join(", "))
            };
            if options.force_pending_reboot || options.dry_run || plan.is_none() {
                PreflightCheck {
                    id: "pending_reboot".to_owned(),
                    title: "Pending Reboot".to_owned(),
                    severity: CheckSeverity::Warn,
                    message: format!("pending reboot detected ({blocking}{suffix}); continuing"),
                }
            } else {
                PreflightCheck {
                    id: "pending_reboot".to_owned(),
                    title: "Pending Reboot".to_owned(),
                    severity: CheckSeverity::Blocking,
                    message: format!(
                        "pending Windows Update reboot detected ({blocking}{suffix}); reboot first or pass --force-pending-reboot"
                    ),
                }
            }
        }
        Ok(status) => {
            let warnings = if status.warning_reasons.is_empty() {
                status.reasons.join(", ")
            } else {
                status.warning_reasons.join(", ")
            };
            PreflightCheck {
                id: "pending_reboot".to_owned(),
                title: "Pending Reboot".to_owned(),
                severity: CheckSeverity::Warn,
                message: format!(
                    "pending file rename operations detected ({warnings}); non-blocking warning"
                ),
            }
        }
        Err(err) => PreflightCheck {
            id: "pending_reboot".to_owned(),
            title: "Pending Reboot".to_owned(),
            severity: CheckSeverity::Warn,
            message: format!("could not inspect pending reboot state: {err}"),
        },
    });

    // 6. Windows Edition (`EditionID`) gating:
    //    On Windows 11 Home, block WUfB Security-Only, Windows Sandbox, and Hyper-V
    //    (while keeping WSL2 `feature_wsl2` allowed on Home). In `--dry-run`, warn instead of blocking.
    checks.push(match inspector.windows_edition() {
        Ok(edition) => {
            if let Some(plan) = plan {
                let unsupported = unsupported_home_items(plan);
                if edition == WindowsEdition::Home && !unsupported.is_empty() {
                    let severity = if options.dry_run {
                        CheckSeverity::Warn
                    } else {
                        CheckSeverity::Blocking
                    };
                    PreflightCheck {
                        id: "windows_edition".to_owned(),
                        title: "Windows Edition".to_owned(),
                        severity,
                        message: format!(
                            "Detected {}: {} require Windows 11 Pro, Enterprise, or Education (WSL2 remains supported on Home)",
                            edition.display_label(),
                            unsupported.join(", ")
                        ),
                    }
                } else {
                    PreflightCheck {
                        id: "windows_edition".to_owned(),
                        title: "Windows Edition".to_owned(),
                        severity: CheckSeverity::Ok,
                        message: format!("Detected {}", edition.display_label()),
                    }
                }
            } else {
                PreflightCheck {
                    id: "windows_edition".to_owned(),
                    title: "Windows Edition".to_owned(),
                    severity: CheckSeverity::Ok,
                    message: format!("Detected {}", edition.display_label()),
                }
            }
        }
        Err(err) => PreflightCheck {
            id: "windows_edition".to_owned(),
            title: "Windows Edition".to_owned(),
            severity: CheckSeverity::Warn,
            message: format!("could not detect Windows edition: {err}"),
        },
    });

    // 7. Battery check when applying high-draw power schemes (High Performance / Ultimate Performance).
    if let Some(plan) = plan
        && let Some(preset) = plan.steps.iter().find_map(|step| match step {
            PlanStep::SetPowerScheme { preset } if preset.warns_on_battery() => Some(*preset),
            _ => None,
        })
    {
        checks.push(match backend.power().is_on_battery_device() {
            Ok(true) => PreflightCheck {
                id: "power_battery".to_owned(),
                title: "Power Scheme Battery Check".to_owned(),
                severity: CheckSeverity::Warn,
                message: format!(
                    "Battery-powered device (laptop/tablet) detected: power scheme '{}' may significantly increase power draw and accelerate battery drain",
                    preset.title()
                ),
            },
            Ok(false) => PreflightCheck {
                id: "power_battery".to_owned(),
                title: "Power Scheme Battery Check".to_owned(),
                severity: CheckSeverity::Ok,
                message: format!(
                    "AC-only desktop system detected; power scheme '{}' does not impact battery life",
                    preset.title()
                ),
            },
            Err(err) => PreflightCheck {
                id: "power_battery".to_owned(),
                title: "Power Scheme Battery Check".to_owned(),
                severity: CheckSeverity::Warn,
                message: format!(
                    "Could not detect battery presence before applying '{}': {err}",
                    preset.title()
                ),
            },
        });
    }

    PreflightReport { checks }
}

fn unsupported_home_items(plan: &ExecutionPlan) -> Vec<&'static str> {
    const HOME_UNSUPPORTED: &[(&str, &str)] = &[
        (
            "wu_security_only_wufb",
            "WUfB Security-Only (wu_security_only_wufb)",
        ),
        (
            "feature_windows_sandbox",
            "Windows Sandbox (feature_windows_sandbox)",
        ),
        ("feature_hyper_v", "Hyper-V (feature_hyper_v)"),
    ];

    let mut blocked = Vec::new();
    for &(opt_id, label) in HOME_UNSUPPORTED {
        let in_plan = plan.optimizations.iter().any(|id| id == opt_id)
            || plan.steps.iter().any(|step| match step {
                PlanStep::ApplyOptimization {
                    optimization_id, ..
                }
                | PlanStep::ConfigureOptionalFeature {
                    optimization_id, ..
                } => optimization_id == opt_id,
                _ => false,
            });
        if in_plan {
            blocked.push(label);
        }
    }
    blocked
}

/// Builds a focused UAC blocking report for `rollback` or `doctor --fix` when Admin is needed.
#[must_use]
pub fn uac_blocking_report(operation: &str) -> PreflightReport {
    PreflightReport {
        checks: vec![PreflightCheck {
            id: "uac_privileges".to_owned(),
            title: "UAC Privileges".to_owned(),
            severity: CheckSeverity::Blocking,
            message: format!(
                "Administrator privileges (UAC) are required for {operation} because it modifies HKLM, SCM, or IFEO"
            ),
        }],
    }
}
