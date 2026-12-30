use thiserror::Error;
use windust_catalog::CatalogError;
use windust_winops::WinOpsError;

use crate::preflight::PreflightReport;

/// Top-level error type for all `windust-core` planning, pre-flight, prefetch,
/// transactional execution, rollback, journal, and doctor operations.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("journal JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("catalog error: {0}")]
    Catalog(#[from] CatalogError),

    #[error("Windows operation error: {0}")]
    WinOps(#[from] WinOpsError),

    #[error("invalid execution plan: {0}")]
    InvalidPlan(String),

    #[error("pre-flight check failed:\n{}", format_blocking_checks(.0))]
    PreflightBlocked(Box<PreflightReport>),

    #[error("prefetch failed for app '{app_id}': {source}")]
    PrefetchFailed {
        app_id: String,
        #[source]
        source: WinOpsError,
    },

    #[error("journal schema version {found} is unsupported (expected {expected})")]
    UnsupportedJournalSchema { found: u32, expected: u32 },

    #[error("invalid journal session ID '{0}'")]
    InvalidSessionId(String),

    #[error("journal session '{0}' not found")]
    SessionNotFound(String),

    #[error("no active journal sessions found to roll back")]
    NoActiveSessions,

    #[error(
        "apply failed at step '{step}' (session {session_id}, auto_rolled_back={auto_rolled_back}): {error}"
    )]
    ApplyFailed {
        step: String,
        error: String,
        auto_rolled_back: bool,
        rollback_errors: Vec<String>,
        session_id: String,
    },

    #[error("rollback failed for session '{session_id}': {}", errors.join("; "))]
    RollbackFailed {
        session_id: String,
        errors: Vec<String>,
    },

    #[error("could not resolve WinDust home directory: {0}")]
    HomeResolution(String),

    #[error("Tier 1 optimization requires explicit opt-in (--allow-tier1): {0}")]
    Tier1NotAllowed(String),

    #[error("unsupported Windows edition for this operation: {0}")]
    EditionUnsupported(String),

    #[error("maintenance task '{0}' was cancelled")]
    MaintenanceCancelled(String),
}

fn format_blocking_checks(report: &PreflightReport) -> String {
    let lines: Vec<String> = report
        .blocking_checks()
        .into_iter()
        .map(|check| format!("  - [{}] {}: {}", check.id, check.title, check.message))
        .collect();
    if lines.is_empty() {
        "  - unknown blocking pre-flight error".to_owned()
    } else {
        lines.join("\n")
    }
}
