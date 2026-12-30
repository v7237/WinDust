use std::str::FromStr;

use serde::{Deserialize, Serialize};

pub use windust_catalog as catalog;
pub use windust_winops as winops;

pub mod doctor;
pub mod drift_guard;
pub mod engine;
pub mod error;
pub mod i18n;
pub mod journal;
pub mod live_state;
pub mod maintenance;
pub mod paths;
pub mod planner;
pub mod prefetch;
pub mod preflight;
pub mod presets;
pub mod ps1_export;
pub mod unattend;
pub mod upgrade;
pub mod v03_contracts;
pub mod v04_contracts;

pub use doctor::{DoctorFixReport, DoctorReport, DriftItem, fix_drift, run_doctor};
pub use drift_guard::{
    DRIFT_GUARD_CONFIG_FILENAME, DRIFT_GUARD_REPORT_FILENAME, disable_drift_guard,
    drift_guard_config_path, drift_guard_report_path, enable_drift_guard, query_drift_guard_status,
    save_drift_guard_report,
};
pub use engine::{
    ApplyOptions, ApplyReport, Engine, ManagedAppStatus, RollbackActionSummary, RollbackReport,
    SessionSummary, StatusReport,
};
pub use error::CoreError;
pub use journal::{JOURNAL_SCHEMA_VERSION, JournalEntry, JournalSession, JournalStore};
pub use live_state::{
    LiveItemState, LiveOptimizationStatus, LiveStateSnapshot, inspect_live_state,
    inspect_live_state_with_probes,
};
pub use maintenance::{list_maintenance_tasks, run_maintenance_task};
pub use paths::{WINDUST_HOME_ENV, WinDustPaths};
pub use planner::{ExecutionPlan, PlanOptions, PlanSource, PlanStep, ResolvedProvider, build_plan};
pub use prefetch::{PrefetchResult, compute_file_sha256, prefetch_apps, prefetch_plan_artifacts};
pub use preflight::{
    CheckSeverity, DEFAULT_MIN_FREE_DISK_BYTES, MIN_WINDOWS_BUILD, PreflightCheck,
    PreflightOptions, PreflightReport, run_preflight, uac_blocking_report,
};
pub use presets::{
    AppPresetSpec, PresetBaseDir, apply_app_preset, preset_spec, resolve_preset_path,
};
pub use ps1_export::export_plan_to_powershell;
pub use unattend::{generate_autounattend_xml, write_autounattend_xml};
pub use upgrade::upgrade_managed_apps;
pub use v03_contracts::{
    DRIFT_GUARD_TASK_PATH, DriftGuardConfig, DriftGuardStatus, MaintenanceTaskInfo, UpgradeAppItem,
    UpgradeOptions, UpgradeReport, UpgradeStatus,
};
pub use v04_contracts::{
    AppPresetApplyResult, AppPresetId, Lang, UnattendConfig, UnattendWindustSource,
    escape_xml_text, validate_unattend_config,
};

/// Output format for `windust export`.
///
/// Invariant: `ExportFormat::PowerShell` MUST emit plain, auditable, deterministic PowerShell
/// (never obfuscated commands, `-EncodedCommand`, or Base64 payloads).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    #[default]
    Toml,
    PowerShell,
}

impl ExportFormat {
    /// Canonical identifier for CLI flags and structured output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Toml => "toml",
            Self::PowerShell => "ps1",
        }
    }

    /// Recommended file extension without leading dot.
    #[must_use]
    pub const fn default_extension(self) -> &'static str {
        self.as_str()
    }
}

impl FromStr for ExportFormat {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "toml" => Ok(Self::Toml),
            "ps1" | "powershell" => Ok(Self::PowerShell),
            other => Err(format!(
                "unsupported export format '{other}' (expected 'toml' or 'ps1')"
            )),
        }
    }
}

/// Distinguishes a primary `apply` transaction from a `doctor --fix` repair session.
///
/// Contract: `rollback --last` MUST revert the latest `Apply` session together with
/// any subsequent dependent `Repair` sessions (`parent_apply_session_id`), always
/// restoring the original `prior` state captured before the `Apply` session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Apply,
    Repair,
}

/// Lifecycle state of a journal session persisted atomically (`tmp` + `rename`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    InProgress,
    Applied,
    RolledBack,
    PartialFailed,
}

/// Target selector for `windust rollback`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackTarget {
    /// Revert the latest active `Apply` session plus any dependent `Repair` sessions.
    Last,
    /// Revert a specific journal session by ID (and any dependent `Repair` sessions if it is an `Apply`).
    Session(String),
    /// Revert all active sessions in strict LIFO order.
    All,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_format_parses_and_serializes() {
        assert_eq!("toml".parse::<ExportFormat>().unwrap(), ExportFormat::Toml);
        assert_eq!(
            "ps1".parse::<ExportFormat>().unwrap(),
            ExportFormat::PowerShell
        );
        assert_eq!(
            "PowerShell".parse::<ExportFormat>().unwrap(),
            ExportFormat::PowerShell
        );
        assert!("bat".parse::<ExportFormat>().is_err());
        assert_eq!(ExportFormat::Toml.default_extension(), "toml");
        assert_eq!(ExportFormat::PowerShell.default_extension(), "ps1");
    }
}
