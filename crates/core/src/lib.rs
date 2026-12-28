use serde::{Deserialize, Serialize};

pub use windust_catalog as catalog;
pub use windust_winops as winops;

pub mod doctor;
pub mod engine;
pub mod error;
pub mod journal;
pub mod paths;
pub mod planner;
pub mod prefetch;
pub mod preflight;

pub use doctor::{DoctorFixReport, DoctorReport, DriftItem, fix_drift, run_doctor};
pub use engine::{
    ApplyOptions, ApplyReport, Engine, ManagedAppStatus, RollbackActionSummary, RollbackReport,
    SessionSummary, StatusReport,
};
pub use error::CoreError;
pub use journal::{JOURNAL_SCHEMA_VERSION, JournalEntry, JournalSession, JournalStore};
pub use paths::{WINDUST_HOME_ENV, WinDustPaths};
pub use planner::{ExecutionPlan, PlanOptions, PlanSource, PlanStep, ResolvedProvider, build_plan};
pub use prefetch::{PrefetchResult, compute_file_sha256, prefetch_apps, prefetch_plan_artifacts};
pub use preflight::{
    CheckSeverity, DEFAULT_MIN_FREE_DISK_BYTES, MIN_WINDOWS_BUILD, PreflightCheck,
    PreflightOptions, PreflightReport, run_preflight, uac_blocking_report,
};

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
