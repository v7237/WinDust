use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windust_catalog::CatalogTrustState;
use windust_winops::{DriftGuardTrigger, MaintenanceTaskId};

/// Canonical Task Scheduler path for WinDust's optional Drift Guard task.
pub const DRIFT_GUARD_TASK_PATH: &str = r"\WinDust\DriftGuard";

/// Configuration for the optional lightweight `\WinDust\DriftGuard` scheduled task.
///
/// Invariant: Defaults to notify/diagnostic-only (`auto_fix = false`); auto-fix is strictly opt-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriftGuardConfig {
    /// When `false` (default), Drift Guard runs `windust doctor --json` and writes a diagnostic report
    /// without mutating the OS. When `true` (explicit opt-in), runs `windust doctor --fix`.
    #[serde(default)]
    pub auto_fix: bool,
    #[serde(default)]
    pub trigger: DriftGuardTrigger,
}

impl Default for DriftGuardConfig {
    fn default() -> Self {
        Self {
            auto_fix: false,
            trigger: DriftGuardTrigger::Logon,
        }
    }
}

/// Read-only status snapshot of the optional `\WinDust\DriftGuard` scheduled task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriftGuardStatus {
    pub enabled: bool,
    pub auto_fix: bool,
    pub task_path: String,
    pub last_report_path: PathBuf,
}

/// Options controlling `windust upgrade` across WinDust-managed applications.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UpgradeOptions {
    pub dry_run: bool,
    #[serde(default)]
    pub filter_app_id: Option<String>,
}

/// Per-application upgrade outcome recorded in [`UpgradeReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "detail", rename_all = "snake_case")]
pub enum UpgradeStatus {
    UpToDate,
    WouldUpgrade,
    Upgraded,
    SkippedPreexisting,
    Failed(String),
}

/// Individual managed application record in [`UpgradeReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeAppItem {
    pub app_id: String,
    pub app_name: String,
    pub provider: String,
    #[serde(default)]
    pub current_version: Option<String>,
    #[serde(default)]
    pub target_version: Option<String>,
    pub status: UpgradeStatus,
}

/// Structured report returned by `windust upgrade`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeReport {
    pub dry_run: bool,
    pub catalog_trust: CatalogTrustState,
    pub items: Vec<UpgradeAppItem>,
    pub warnings: Vec<String>,
}

/// Read-only descriptor for a 1-click maintenance task displayed in CLI and GUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceTaskInfo {
    pub id: MaintenanceTaskId,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub requires_admin: bool,
    pub reboot_recommended: bool,
}

impl MaintenanceTaskInfo {
    #[must_use]
    pub fn from_id(id: MaintenanceTaskId) -> Self {
        Self {
            id,
            slug: id.as_str().to_owned(),
            title: id.title().to_owned(),
            description: id.description().to_owned(),
            requires_admin: id.requires_admin(),
            reboot_recommended: id.reboot_recommended(),
        }
    }

    #[must_use]
    pub fn all() -> Vec<Self> {
        MaintenanceTaskId::ALL
            .iter()
            .copied()
            .map(Self::from_id)
            .collect()
    }
}
