use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;
use windust_catalog::AppEntry;

/// Strict allowlist of executables permitted for IFEO `Debugger` redirection in MVP v0.1.
/// `explorer.exe` and any other Windows shell binary MUST NEVER be added here.
pub const ALLOWED_IFEO_TARGETS: &[&str] = &["taskmgr.exe"];

/// Hard upper bound for any single downloaded GitHub release artifact (250 MiB).
pub const MAX_DOWNLOAD_BYTES: u64 = 250 * 1024 * 1024;

/// WinGet exit code `0x8A15002B` (`APPINSTALLER_CLI_ERROR_UPDATE_NOT_APPLICABLE` /
/// package already installed with no applicable upgrade). Must NOT be treated as a failure.
pub const WINGET_EXIT_ALREADY_INSTALLED_OR_NO_UPGRADE: i32 = -1_978_335_189;

/// Strict Task Scheduler namespace prefix for WinDust-owned tasks (e.g. `\WinDust\DriftGuard`).
/// Deletion/creation operations MUST reject any task path outside this prefix.
pub const WINDUST_TASK_NAMESPACE: &str = r"\WinDust\";

/// Returns `true` if `task_path` belongs strictly to WinDust's own Task Scheduler namespace
/// (`\WinDust\<name>`) with no path traversal segments.
#[must_use]
pub fn is_windust_owned_task(task_path: &str) -> bool {
    let trimmed = task_path.trim();
    if trimmed.len() <= WINDUST_TASK_NAMESPACE.len()
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\0')
    {
        return false;
    }
    trimmed
        .get(..WINDUST_TASK_NAMESPACE.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(WINDUST_TASK_NAMESPACE))
}

/// Checks whether a URL uses HTTPS and points strictly to `github.com` or `*.githubusercontent.com`.
/// Used both for initial URLs and redirect policy enforcement in `Downloader`.
#[must_use]
pub fn is_allowed_download_url(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_lower = host.to_ascii_lowercase();
    host_lower == "github.com" || host_lower.ends_with(".githubusercontent.com")
}

/// Quotes a Windows path with surrounding `"` characters for safe storage in
/// `IFEO\Debugger` and `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
/// Rejects empty paths, embedded quotes, NUL bytes, and CR/LF control characters.
pub fn quote_windows_path(path: &Path) -> Result<String, WinOpsError> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(WinOpsError::InvalidPath("path cannot be empty".to_owned()));
    }
    if trimmed.contains('"')
        || trimmed.contains('\0')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
    {
        return Err(WinOpsError::InvalidPath(format!(
            "path contains forbidden characters: {trimmed}"
        )));
    }
    Ok(format!("\"{trimmed}\""))
}

/// Formats a command line with a quoted executable path and optional arguments.
pub fn format_command_line(executable: &Path, args: &[String]) -> Result<String, WinOpsError> {
    let mut out = quote_windows_path(executable)?;
    for arg in args {
        if arg.contains('\0') || arg.contains('\r') || arg.contains('\n') {
            return Err(WinOpsError::InvalidPath(format!(
                "argument contains forbidden control characters: {arg}"
            )));
        }
        out.push(' ');
        if arg.contains(' ') && !(arg.starts_with('"') && arg.ends_with('"')) {
            if arg.contains('"') {
                return Err(WinOpsError::InvalidPath(format!(
                    "argument contains unescaped quote: {arg}"
                )));
            }
            out.push('"');
            out.push_str(arg);
            out.push('"');
        } else {
            out.push_str(arg);
        }
    }
    Ok(out)
}

/// Checks whether an executable name is in `ALLOWED_IFEO_TARGETS` (case-insensitive).
#[must_use]
pub fn is_allowed_ifeo_target(target_exe: &str) -> bool {
    ALLOWED_IFEO_TARGETS
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(target_exe))
}

/// Error type for all OS, registry, service, provider, and download operations.
#[derive(Debug, Error)]
pub enum WinOpsError {
    #[error("registry operation failed: {0}")]
    Registry(String),

    #[error("service operation failed: {0}")]
    Service(String),

    #[error("service '{0}' does not exist on this Windows installation")]
    ServiceNotFound(String),

    #[error("IFEO target '{0}' is not allowed (only taskmgr.exe is permitted)")]
    IfeoTargetNotAllowed(String),

    #[error("invalid path or command line: {0}")]
    InvalidPath(String),

    #[error("package provider '{0}' is unavailable")]
    ProviderUnavailable(String),

    #[error("package provider '{provider}' failed (exit code: {exit_code:?}): {stderr}")]
    ProviderCommandFailed {
        provider: String,
        exit_code: Option<i32>,
        stderr: String,
    },

    #[error("download rejected for '{url}': {reason}")]
    DownloadRejected { url: String, reason: String },

    #[error("download for '{url}' exceeded maximum allowed size of {max_bytes} bytes")]
    DownloadTooLarge { url: String, max_bytes: u64 },

    #[error("SHA-256 mismatch: expected {expected}, got {actual}")]
    Sha256Mismatch { expected: String, actual: String },

    #[error("unsafe zip entry detected (Zip Slip): {0}")]
    ZipSlipDetected(String),

    #[error("access denied: {0}")]
    AccessDenied(String),

    #[error("scheduled task operation failed: {0}")]
    ScheduledTask(String),

    #[error("task path '{0}' is outside the allowed \\WinDust\\ namespace")]
    TaskNamespaceViolation(String),

    #[error("Appx package operation failed: {0}")]
    Appx(String),

    #[error("Windows Optional Feature operation failed: {0}")]
    OptionalFeature(String),

    #[error("maintenance task failed: {0}")]
    Maintenance(String),

    #[error("file is locked by a running process: {0}")]
    FileLocked(String),

    #[error("power scheme operation failed: {0}")]
    Power(String),

    #[error("DNS configuration operation failed: {0}")]
    Dns(String),

    #[error("file backup/restore operation failed: {0}")]
    FileBackup(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(String),
}

/// Supported Windows Registry root hives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RegHive {
    Hklm,
    Hkcu,
}

/// Supported Registry value types for reversible policies, IFEO, and autostart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum RegValue {
    Dword(u32),
    String(String),
    ExpandString(String),
}

/// Fully qualified Registry value location.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegistryKeySpec {
    pub hive: RegHive,
    pub path: String,
    pub name: String,
}

/// Declarative Registry policy entry (used by `win11_debloat` and `Just the Browser`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryPolicyEntry {
    pub key: RegistryKeySpec,
    pub desired: RegValue,
    pub description: String,
}

/// Windows Service start configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStartType {
    Automatic,
    Manual,
    Disabled,
    Boot,
    System,
    Unknown(u32),
}

/// Snapshot of a Windows Service's startup configuration and runtime status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceState {
    pub start_type: ServiceStartType,
    pub running: bool,
}

/// Result of probing whether an application is already present before `apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum InstallProbe {
    NotInstalled,
    /// Detected as installed by the user prior to WinDust; MUST NEVER be uninstalled on rollback.
    Preexisting {
        executable_path: Option<PathBuf>,
    },
    /// Already installed and tracked inside WinDust's managed directory.
    ManagedByWinDust {
        install_dir: PathBuf,
        executable_path: PathBuf,
    },
}

/// Metadata recorded in the journal for an installed package so rollback can cleanly undo it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledArtifact {
    /// Provider name (e.g. `"winget"`, `"github_release"`, future `"scoop"`).
    pub provider: String,
    #[serde(default)]
    pub winget_id: Option<String>,
    #[serde(default)]
    pub install_dir: Option<PathBuf>,
    #[serde(default)]
    pub executable_path: Option<PathBuf>,
    /// True if WinGet returned `0x8A15002B` or the package was already present at install time.
    #[serde(default)]
    pub already_present_at_install_time: bool,
}

/// Verified artifact downloaded during the prefetch phase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedFile {
    pub path: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
}

/// Result of inspecting standard Windows pending-reboot registry indicators.
///
/// Separates blocking servicing/update indicators (`CBS\RebootPending`,
/// `WindowsUpdate\Auto Update\RebootRequired`) in `blocking_reasons` from advisory
/// `PendingFileRenameOperations` entries in `warning_reasons`, while preserving
/// `pending` and combined `reasons` for backward compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRebootStatus {
    pub pending: bool,
    pub reasons: Vec<String>,
    #[serde(default)]
    pub blocking_reasons: Vec<String>,
    #[serde(default)]
    pub warning_reasons: Vec<String>,
}

impl PendingRebootStatus {
    /// Returns a clean status with no pending-reboot indicators.
    #[must_use]
    pub fn none() -> Self {
        Self {
            pending: false,
            reasons: Vec::new(),
            blocking_reasons: Vec::new(),
            warning_reasons: Vec::new(),
        }
    }

    /// Builds a `PendingRebootStatus` from blocking (CBS / Windows Update) and
    /// warning-only (`PendingFileRenameOperations`) reasons.
    #[must_use]
    pub fn from_split(blocking_reasons: Vec<String>, warning_reasons: Vec<String>) -> Self {
        let mut reasons = Vec::with_capacity(blocking_reasons.len() + warning_reasons.len());
        reasons.extend(blocking_reasons.iter().cloned());
        reasons.extend(warning_reasons.iter().cloned());
        let pending = !reasons.is_empty();
        Self {
            pending,
            reasons,
            blocking_reasons,
            warning_reasons,
        }
    }

    /// Returns `true` when at least one blocking servicing/Windows Update reboot
    /// indicator (`CBS\RebootPending` or `WindowsUpdate\Auto Update\RebootRequired`) is present.
    #[must_use]
    pub fn has_blocking_reboot(&self) -> bool {
        !self.blocking_reasons.is_empty()
    }
}

/// Outcome of a best-effort Windows System Restore Point creation.
/// Intentionally NOT a `Result` so a cooldown/disabled-VSS condition is logged as a warning
/// and can never abort an `apply` or trigger auto-rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RestorePointOutcome {
    Created { description: String },
    SkippedBestEffort { reason: String },
}

/// Detected Windows 11 edition (`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\EditionID`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "edition", content = "raw", rename_all = "snake_case")]
pub enum WindowsEdition {
    Home,
    Pro,
    Enterprise,
    Education,
    Other(String),
}

impl WindowsEdition {
    /// Parses a raw Windows `EditionID` string (e.g. `"Core"`, `"Professional"`, `"Enterprise"`).
    #[must_use]
    pub fn from_edition_id(raw: &str) -> Self {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("core") || lower.contains("home") {
            Self::Home
        } else if lower.starts_with("professional") || lower == "pro" {
            Self::Pro
        } else if lower.starts_with("enterprise") || lower.starts_with("iotenterprise") {
            Self::Enterprise
        } else if lower.starts_with("education") {
            Self::Education
        } else {
            Self::Other(trimmed.to_owned())
        }
    }

    /// Returns `true` if this edition honors Windows Update for Business (WUfB) deferral policies.
    #[must_use]
    pub const fn supports_wufb(&self) -> bool {
        matches!(self, Self::Pro | Self::Enterprise | Self::Education)
    }

    /// Returns `true` if this edition supports Windows Sandbox and Hyper-V optional features.
    #[must_use]
    pub const fn supports_sandbox_and_hyperv(&self) -> bool {
        matches!(self, Self::Pro | Self::Enterprise | Self::Education)
    }

    /// Returns `true` if this edition supports WSL2 (available on Home, Pro, Enterprise, and Education).
    #[must_use]
    pub const fn supports_wsl2(&self) -> bool {
        !matches!(self, Self::Other(_))
    }

    /// Concise display label for pre-flight messages and UI badges.
    #[must_use]
    pub fn display_label(&self) -> &str {
        match self {
            Self::Home => "Windows 11 Home",
            Self::Pro => "Windows 11 Pro",
            Self::Enterprise => "Windows 11 Enterprise",
            Self::Education => "Windows 11 Education",
            Self::Other(raw) if !raw.is_empty() => raw.as_str(),
            Self::Other(_) => "Windows 11 (Unknown Edition)",
        }
    }
}

/// Snapshot of a Windows Scheduled Task's existence and enabled state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskState {
    pub exists: bool,
    pub enabled: bool,
}

impl TaskState {
    #[must_use]
    pub const fn not_present() -> Self {
        Self {
            exists: false,
            enabled: false,
        }
    }
}

/// Trigger schedule for the optional `\WinDust\DriftGuard` scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftGuardTrigger {
    #[default]
    Logon,
    WindowsUpdate,
    Both,
}

impl DriftGuardTrigger {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Logon => "logon",
            Self::WindowsUpdate => "windows_update",
            Self::Both => "both",
        }
    }
}

/// Specification for creating or updating a WinDust-owned scheduled task under `\WinDust\`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledTaskSpec {
    pub task_path: String,
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub trigger: DriftGuardTrigger,
    pub run_elevated: bool,
}

/// Abstraction over Windows Task Scheduler (`schtasks /XML` with UTF-16 LE/UTF-8 decoding).
///
/// Invariant: System tasks are NEVER deleted (only disabled/enabled with `prior_enabled` saved);
/// creation/deletion is strictly restricted to `\WinDust\`.
pub trait TaskSchedulerOps: Send + Sync {
    fn query_task(&self, task_path: &str) -> Result<TaskState, WinOpsError>;
    fn set_task_enabled(&self, task_path: &str, enabled: bool) -> Result<(), WinOpsError>;
    fn create_or_update_windust_task(&self, spec: &ScheduledTaskSpec) -> Result<(), WinOpsError>;
    fn delete_windust_task(&self, task_path: &str) -> Result<(), WinOpsError>;
}

/// Tier 1 Appx / Provisioned package state snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppxPackageState {
    pub installed_for_user: bool,
    pub provisioned: bool,
    #[serde(default)]
    pub package_full_name: Option<String>,
}

impl AppxPackageState {
    #[must_use]
    pub const fn absent() -> Self {
        Self {
            installed_for_user: false,
            provisioned: false,
            package_full_name: None,
        }
    }

    #[must_use]
    pub const fn is_present(&self) -> bool {
        self.installed_for_user || self.provisioned
    }
}

/// Tier 1 abstraction over Appx/Provisioned package removal and online Microsoft Store/WinGet restore.
pub trait AppxOps: Send + Sync {
    fn query_appx(&self, package_name: &str) -> Result<AppxPackageState, WinOpsError>;
    fn remove_appx(&self, package_name: &str, remove_provisioned: bool) -> Result<(), WinOpsError>;
    fn restore_appx_online(&self, store_id: &str) -> Result<(), WinOpsError>;
}

/// State of a Windows Optional Feature (WSL2, Windows Sandbox, Hyper-V).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionalFeatureState {
    Enabled,
    Disabled,
    EnablePending,
    DisablePending,
    NotAvailable,
}

impl OptionalFeatureState {
    #[must_use]
    pub const fn is_enabled_or_pending(self) -> bool {
        matches!(self, Self::Enabled | Self::EnablePending)
    }
}

/// Outcome returned when toggling a Windows Optional Feature via DISM (`/NoRestart`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionalFeatureOutcome {
    pub changed: bool,
    pub reboot_required: bool,
}

/// Tier 1 abstraction over Windows Optional Features (`DISM /Online /Enable-Feature` / `/Disable-Feature`).
pub trait OptionalFeatureOps: Send + Sync {
    fn query_feature(&self, feature_name: &str) -> Result<OptionalFeatureState, WinOpsError>;
    fn set_feature_enabled(
        &self,
        feature_name: &str,
        enabled: bool,
    ) -> Result<OptionalFeatureOutcome, WinOpsError>;
}

/// Non-destructive 1-click Windows maintenance tasks (all invoked with `CREATE_NO_WINDOW`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaintenanceTaskId {
    DismRestoreHealth,
    SfcScanNow,
    NetworkReset,
    WindowsUpdateCacheReset,
    StoreAndWingetRepair,
}

impl MaintenanceTaskId {
    pub const ALL: &'static [Self] = &[
        Self::DismRestoreHealth,
        Self::SfcScanNow,
        Self::NetworkReset,
        Self::WindowsUpdateCacheReset,
        Self::StoreAndWingetRepair,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DismRestoreHealth => "dism",
            Self::SfcScanNow => "sfc",
            Self::NetworkReset => "net-reset",
            Self::WindowsUpdateCacheReset => "wu-cache",
            Self::StoreAndWingetRepair => "store-winget",
        }
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::DismRestoreHealth => "DISM /RestoreHealth",
            Self::SfcScanNow => "SFC /scannow",
            Self::NetworkReset => "Network Stack Reset",
            Self::WindowsUpdateCacheReset => "Windows Update Cache Reset",
            Self::StoreAndWingetRepair => "Microsoft Store & WinGet Repair",
        }
    }

    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::DismRestoreHealth => {
                "Repair Windows component store corruption via DISM /Online /Cleanup-Image /RestoreHealth."
            }
            Self::SfcScanNow => "Scan and repair protected Windows system files via sfc /scannow.",
            Self::NetworkReset => {
                "Flush DNS cache and reset Winsock and TCP/IP stack (reboot recommended)."
            }
            Self::WindowsUpdateCacheReset => {
                "Stop wuauserv/bits, rename SoftwareDistribution & catroot2 to .bak.<timestamp>, and restart services."
            }
            Self::StoreAndWingetRepair => {
                "Reset WinGet sources and refresh Microsoft Store package cache."
            }
        }
    }

    #[must_use]
    pub const fn requires_admin(self) -> bool {
        !matches!(self, Self::StoreAndWingetRepair)
    }

    #[must_use]
    pub const fn reboot_recommended(self) -> bool {
        matches!(self, Self::NetworkReset)
    }
}

/// Streaming log line emitted by `MaintenanceRunner`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceLogEvent {
    pub task: MaintenanceTaskId,
    pub line: String,
    pub is_stderr: bool,
}

/// Final outcome of a maintenance task execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceResult {
    pub task: MaintenanceTaskId,
    pub succeeded: bool,
    pub exit_code: Option<i32>,
    pub reboot_recommended: bool,
    pub summary: String,
}

/// Streaming runner for 1-click maintenance tasks (invoked with `CREATE_NO_WINDOW`).
pub trait MaintenanceRunner: Send + Sync {
    fn run_maintenance(
        &self,
        task: MaintenanceTaskId,
        cancel: &AtomicBool,
        on_log: &mut dyn FnMut(MaintenanceLogEvent),
    ) -> Result<MaintenanceResult, WinOpsError>;
}

/// Standard Windows Balanced power scheme GUID.
pub const POWER_SCHEME_BALANCED_GUID: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
/// Standard Windows High Performance power scheme GUID.
pub const POWER_SCHEME_HIGH_PERFORMANCE_GUID: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
/// Standard Windows Power Saver power scheme GUID.
pub const POWER_SCHEME_POWER_SAVER_GUID: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";
/// Standard Windows Ultimate Performance power scheme GUID.
pub const POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";

/// Built-in Windows power plan presets supported by WinDust (v0.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PowerSchemePreset {
    Balanced,
    HighPerformance,
    UltimatePerformance,
    PowerSaver,
}

impl PowerSchemePreset {
    pub const ALL: &'static [Self] = &[
        Self::Balanced,
        Self::HighPerformance,
        Self::UltimatePerformance,
        Self::PowerSaver,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::HighPerformance => "high-performance",
            Self::UltimatePerformance => "ultimate-performance",
            Self::PowerSaver => "power-saver",
        }
    }

    #[must_use]
    pub const fn guid(self) -> &'static str {
        match self {
            Self::Balanced => POWER_SCHEME_BALANCED_GUID,
            Self::HighPerformance => POWER_SCHEME_HIGH_PERFORMANCE_GUID,
            Self::UltimatePerformance => POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID,
            Self::PowerSaver => POWER_SCHEME_POWER_SAVER_GUID,
        }
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::HighPerformance => "High Performance",
            Self::UltimatePerformance => "Ultimate Performance",
            Self::PowerSaver => "Power Saver",
        }
    }

    /// Returns `true` when this preset may increase power draw / reduce battery life on laptops.
    #[must_use]
    pub const fn warns_on_battery(self) -> bool {
        matches!(self, Self::HighPerformance | Self::UltimatePerformance)
    }
}

impl FromStr for PowerSchemePreset {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "balanced" | POWER_SCHEME_BALANCED_GUID => Ok(Self::Balanced),
            "high-performance"
            | "high_performance"
            | "high"
            | POWER_SCHEME_HIGH_PERFORMANCE_GUID => Ok(Self::HighPerformance),
            "ultimate-performance"
            | "ultimate_performance"
            | "ultimate"
            | POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID => Ok(Self::UltimatePerformance),
            "power-saver" | "power_saver" | "saver" | POWER_SCHEME_POWER_SAVER_GUID => {
                Ok(Self::PowerSaver)
            }
            other => Err(format!("unsupported power scheme preset '{other}'")),
        }
    }
}

/// Abstraction over Windows Power Schemes (`powercfg`) and battery presence (`GetSystemPowerStatus`).
pub trait PowerOps: Send + Sync {
    /// Returns the currently active Windows power scheme GUID (lowercase canonical format).
    fn active_power_scheme(&self) -> Result<String, WinOpsError>;
    /// Activates the power scheme identified by `guid`.
    fn set_power_scheme(&self, guid: &str) -> Result<(), WinOpsError>;
    /// Returns `true` if the host has a system battery (laptop/tablet) via `GetSystemPowerStatus`.
    fn is_on_battery_device(&self) -> Result<bool, WinOpsError>;
}

/// Preserved or active DNS configuration for a Windows network interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsConfig {
    pub interface_name: String,
    /// `true` when the interface obtains DNS servers automatically via DHCP.
    pub is_dhcp: bool,
    /// Ordered static DNS server addresses when `is_dhcp == false` (empty when DHCP).
    #[serde(default)]
    pub servers: Vec<String>,
}

impl DnsConfig {
    #[must_use]
    pub fn dhcp(interface_name: impl Into<String>) -> Self {
        Self {
            interface_name: interface_name.into(),
            is_dhcp: true,
            servers: Vec::new(),
        }
    }

    #[must_use]
    pub fn static_servers(interface_name: impl Into<String>, servers: Vec<String>) -> Self {
        Self {
            interface_name: interface_name.into(),
            is_dhcp: false,
            servers,
        }
    }
}

/// Curated DNS presets supported by WinDust (v0.4), always reversible via saved [`DnsConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DnsPreset {
    Cloudflare,
    CloudflareSecurity,
    Quad9,
    Mullvad,
    NextDns,
    AdGuard,
    Google,
    Dhcp,
}

impl DnsPreset {
    pub const ALL: &'static [Self] = &[
        Self::Cloudflare,
        Self::CloudflareSecurity,
        Self::Quad9,
        Self::Mullvad,
        Self::NextDns,
        Self::AdGuard,
        Self::Google,
        Self::Dhcp,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
            Self::CloudflareSecurity => "cloudflare-security",
            Self::Quad9 => "quad9",
            Self::Mullvad => "mullvad",
            Self::NextDns => "nextdns",
            Self::AdGuard => "adguard",
            Self::Google => "google",
            Self::Dhcp => "dhcp",
        }
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Cloudflare => "Cloudflare (1.1.1.1)",
            Self::CloudflareSecurity => "Cloudflare Malware Blocking (1.1.1.2)",
            Self::Quad9 => "Quad9 Security (9.9.9.9)",
            Self::Mullvad => "Mullvad DNS (194.242.2.2)",
            Self::NextDns => "NextDNS (45.90.28.0)",
            Self::AdGuard => "AdGuard DNS (94.140.14.14)",
            Self::Google => "Google Public DNS (8.8.8.8)",
            Self::Dhcp => "Automatic (DHCP)",
        }
    }

    #[must_use]
    pub const fn ipv4_servers(self) -> &'static [&'static str] {
        match self {
            Self::Cloudflare => &["1.1.1.1", "1.0.0.1"],
            Self::CloudflareSecurity => &["1.1.1.2", "1.0.0.2"],
            Self::Quad9 => &["9.9.9.9", "149.112.112.112"],
            Self::Mullvad => &["194.242.2.2", "194.242.2.3"],
            Self::NextDns => &["45.90.28.0", "45.90.30.0"],
            Self::AdGuard => &["94.140.14.14", "94.140.15.15"],
            Self::Google => &["8.8.8.8", "8.8.4.4"],
            Self::Dhcp => &[],
        }
    }
}

impl FromStr for DnsPreset {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cloudflare" | "1.1.1.1" => Ok(Self::Cloudflare),
            "cloudflare-security" | "cloudflare_security" | "1.1.1.2" => {
                Ok(Self::CloudflareSecurity)
            }
            "quad9" | "9.9.9.9" => Ok(Self::Quad9),
            "mullvad" | "194.242.2.2" => Ok(Self::Mullvad),
            "nextdns" | "next-dns" | "45.90.28.0" => Ok(Self::NextDns),
            "adguard" | "94.140.14.14" => Ok(Self::AdGuard),
            "google" | "8.8.8.8" => Ok(Self::Google),
            "dhcp" | "auto" | "automatic" => Ok(Self::Dhcp),
            other => Err(format!("unsupported DNS preset '{other}'")),
        }
    }
}

/// Abstraction over active Windows interface DNS inspection, preset application, and rollback.
pub trait DnsOps: Send + Sync {
    /// Queries the primary active network interface and whether it uses DHCP or static DNS servers.
    fn query_active_dns(&self) -> Result<DnsConfig, WinOpsError>;
    /// Applies a [`DnsPreset`] to `interface`.
    fn set_dns(&self, interface: &str, preset: DnsPreset) -> Result<(), WinOpsError>;
    /// Restores the exact prior [`DnsConfig`] (either DHCP or original static DNS server list).
    fn restore_dns(&self, prior: &DnsConfig) -> Result<(), WinOpsError>;
}

/// Result of backing up an existing user configuration file prior to applying an app preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileBackupOutcome {
    pub existed_before: bool,
    #[serde(default)]
    pub backup_path: Option<PathBuf>,
}

/// Safe, reversible user configuration file backup and write abstraction for app presets (v0.4).
///
/// Invariant: Existing user configuration files MUST NEVER be overwritten without creating an
/// exact backup copy under `%LOCALAPPDATA%\WinDust\journal\backups\` first.
pub trait FileBackupOps: Send + Sync {
    fn file_exists(&self, path: &Path) -> Result<bool, WinOpsError>;
    fn read_file_bytes(&self, path: &Path) -> Result<Option<Vec<u8>>, WinOpsError>;
    /// Copies `target_path` verbatim to `backup_path` when `target_path` exists.
    fn backup_file(
        &self,
        target_path: &Path,
        backup_path: &Path,
    ) -> Result<FileBackupOutcome, WinOpsError>;
    /// Writes `contents` atomically to `target_path`, creating parent directories as needed.
    fn write_file_bytes(&self, target_path: &Path, contents: &[u8]) -> Result<(), WinOpsError>;
    /// Restores `target_path` from `backup_path` when `existed_before == true`,
    /// or deletes `target_path` when `existed_before == false`.
    fn restore_file(
        &self,
        target_path: &Path,
        backup_path: Option<&Path>,
        existed_before: bool,
    ) -> Result<(), WinOpsError>;
}

/// Outcome of upgrading a WinDust-managed package via `PackageProvider::upgrade`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum UpgradeOutcome {
    AlreadyUpToDate,
    Upgraded {
        #[serde(default)]
        previous_version: Option<String>,
        #[serde(default)]
        new_version: Option<String>,
        artifact: InstalledArtifact,
    },
}

/// Abstraction over Windows Registry reads and writes.
pub trait RegistryOps: Send + Sync {
    fn read_value(&self, key: &RegistryKeySpec) -> Result<Option<RegValue>, WinOpsError>;
    fn write_value(&self, key: &RegistryKeySpec, value: &RegValue) -> Result<(), WinOpsError>;
    fn delete_value(&self, key: &RegistryKeySpec) -> Result<(), WinOpsError>;
}

/// Abstraction over Windows Service Control Manager (SCM) operations.
pub trait ServiceOps: Send + Sync {
    fn query_service(&self, service_name: &str) -> Result<ServiceState, WinOpsError>;
    fn set_start_type(
        &self,
        service_name: &str,
        start_type: ServiceStartType,
    ) -> Result<(), WinOpsError>;
    fn stop_service(&self, service_name: &str) -> Result<(), WinOpsError>;
    fn start_service(&self, service_name: &str) -> Result<(), WinOpsError>;
}

/// Abstraction over managed HKCU Run autostart entries and WinDust Start Menu shortcuts.
pub trait AutostartOps: Send + Sync {
    fn read_run_entry(&self, value_name: &str) -> Result<Option<String>, WinOpsError>;
    fn write_run_entry(&self, value_name: &str, command_line: &str) -> Result<(), WinOpsError>;
    /// Writes an exact raw `HKCU\...\Run` command line without re-quoting, used by rollback
    /// to restore pre-existing unquoted entries with arguments byte-for-byte.
    fn write_raw_run_entry(
        &self,
        value_name: &str,
        raw_command_line: &str,
    ) -> Result<(), WinOpsError>;
    fn delete_run_entry(&self, value_name: &str) -> Result<(), WinOpsError>;
}

/// Extensible package provider contract (`winget`, `github_release`, and future `scoop` in v0.2).
pub trait PackageProvider: Send + Sync {
    /// Canonical provider name (e.g. `"winget"`, `"github_release"`).
    fn name(&self) -> &'static str;
    /// Returns true if this provider can handle the given catalog entry.
    fn supports_app(&self, app: &AppEntry) -> bool;
    /// Returns true if this provider is usable on the current machine (e.g. `winget` in PATH).
    fn is_available(&self) -> bool;
    /// Probes whether the application is absent, preexisting, or managed by WinDust.
    fn probe(&self, app: &AppEntry, apps_root: &Path) -> Result<InstallProbe, WinOpsError>;
    /// Installs the application using an optional pre-verified staged artifact from prefetch.
    fn install(
        &self,
        app: &AppEntry,
        apps_root: &Path,
        staged_artifact: Option<&DownloadedFile>,
    ) -> Result<InstalledArtifact, WinOpsError>;
    /// Uninstalls an application previously installed by WinDust (never called for preexisting apps).
    fn uninstall(&self, app: &AppEntry, artifact: &InstalledArtifact) -> Result<(), WinOpsError>;
    /// Upgrades a WinDust-managed application in-place (atomic `.new`/`.bak` swap for portables;
    /// `winget upgrade --exact --source winget` handling `0x8A15002B` for WinGet).
    fn upgrade(
        &self,
        _app: &AppEntry,
        _apps_root: &Path,
        _staged_artifact: Option<&DownloadedFile>,
    ) -> Result<UpgradeOutcome, WinOpsError> {
        Err(WinOpsError::ProviderUnavailable(format!(
            "upgrade not implemented for provider '{}'",
            self.name()
        )))
    }
}

/// Hardened artifact downloader used during the prefetch phase before any OS mutation.
pub trait Downloader: Send + Sync {
    /// Downloads `url` to `dest` enforcing HTTPS host allowlist, redirect allowlist,
    /// `max_bytes` limit, and exact 64-hex `expected_sha256` verification.
    fn download_and_verify(
        &self,
        url: &str,
        dest: &Path,
        expected_sha256: &str,
        max_bytes: u64,
    ) -> Result<DownloadedFile, WinOpsError>;
}

/// Read-only system inspector and non-mutating Windows helpers for pre-flight and UX.
pub trait SystemInspector: Send + Sync {
    fn windows_build(&self) -> Result<u32, WinOpsError>;
    fn windows_display_version(&self) -> Result<String, WinOpsError>;
    fn windows_edition(&self) -> Result<WindowsEdition, WinOpsError>;
    fn is_elevated(&self) -> Result<bool, WinOpsError>;
    fn free_disk_bytes(&self, path: &Path) -> Result<u64, WinOpsError>;
    fn has_pending_reboot(&self) -> Result<PendingRebootStatus, WinOpsError>;
    fn winget_available(&self) -> bool;
    fn path_exists(&self, path: &Path) -> bool;
    fn create_restore_point(&self, description: &str) -> RestorePointOutcome;
    fn open_default_apps_settings(&self) -> Result<(), WinOpsError>;
}

/// Unified backend facade injected into `windust-core` (`RealSystemBackend` or `MockSystemBackend`).
pub trait SystemBackend: Send + Sync {
    fn registry(&self) -> &dyn RegistryOps;
    fn services(&self) -> &dyn ServiceOps;
    fn autostart(&self) -> &dyn AutostartOps;
    fn tasks(&self) -> &dyn TaskSchedulerOps;
    fn appx(&self) -> &dyn AppxOps;
    fn optional_features(&self) -> &dyn OptionalFeatureOps;
    fn maintenance(&self) -> &dyn MaintenanceRunner;
    fn power(&self) -> &dyn PowerOps;
    fn dns(&self) -> &dyn DnsOps;
    fn file_backup(&self) -> &dyn FileBackupOps;
    fn downloader(&self) -> &dyn Downloader;
    fn inspector(&self) -> &dyn SystemInspector;
    fn provider(&self, name: &str) -> Option<&dyn PackageProvider>;
    fn providers(&self) -> Vec<&dyn PackageProvider>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_url_allowlist_enforces_https_and_github_hosts() {
        assert!(is_allowed_download_url(
            "https://github.com/Ray-lea/Argus/releases/download/v1.0.0/argus.zip"
        ));
        assert!(is_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset-123/asset.zip"
        ));
        assert!(!is_allowed_download_url(
            "http://github.com/Ray-lea/Argus/releases/download/v1.0.0/argus.zip"
        ));
        assert!(!is_allowed_download_url("https://evilgithub.com/asset.zip"));
        assert!(!is_allowed_download_url(
            "https://githubusercontent.com.evil.example/asset.zip"
        ));
    }

    #[test]
    fn quote_windows_path_handles_spaces_and_rejects_quotes() {
        let with_spaces =
            Path::new(r"C:\Users\Jane Doe\AppData\Local\WinDust\apps\argus\argus.exe");
        assert_eq!(
            quote_windows_path(with_spaces).unwrap(),
            r#""C:\Users\Jane Doe\AppData\Local\WinDust\apps\argus\argus.exe""#
        );

        let bad = Path::new(r#"C:\bad"path\app.exe"#);
        assert!(matches!(
            quote_windows_path(bad),
            Err(WinOpsError::InvalidPath(_))
        ));
    }

    #[test]
    fn ifeo_allowlist_blocks_explorer() {
        assert!(is_allowed_ifeo_target("taskmgr.exe"));
        assert!(is_allowed_ifeo_target("TaskMgr.EXE"));
        assert!(!is_allowed_ifeo_target("explorer.exe"));
        assert!(!is_allowed_ifeo_target("cmd.exe"));
    }

    #[test]
    fn windust_task_namespace_blocks_system_tasks_and_traversal() {
        assert!(is_windust_owned_task(r"\WinDust\DriftGuard"));
        assert!(is_windust_owned_task(r"\windust\DriftGuard"));
        assert!(!is_windust_owned_task(r"\WinDust\"));
        assert!(!is_windust_owned_task(r"\WinDust\..\Microsoft\Task"));
        assert!(!is_windust_owned_task(
            r"\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser"
        ));
    }

    #[test]
    fn windows_edition_capabilities_gate_home_correctly() {
        let home = WindowsEdition::from_edition_id("Core");
        assert_eq!(home, WindowsEdition::Home);
        assert!(!home.supports_wufb());
        assert!(!home.supports_sandbox_and_hyperv());
        assert!(home.supports_wsl2());

        let pro = WindowsEdition::from_edition_id("Professional");
        assert_eq!(pro, WindowsEdition::Pro);
        assert!(pro.supports_wufb());
        assert!(pro.supports_sandbox_and_hyperv());
        assert!(pro.supports_wsl2());

        let ent = WindowsEdition::from_edition_id("Enterprise");
        assert_eq!(ent, WindowsEdition::Enterprise);
        assert!(ent.supports_wufb());
        assert!(ent.supports_sandbox_and_hyperv());
        assert!(ent.supports_wsl2());
    }

    #[test]
    fn power_and_dns_presets_parse_and_expose_expected_metadata() {
        for preset in PowerSchemePreset::ALL {
            assert_eq!(
                preset.as_str().parse::<PowerSchemePreset>().unwrap(),
                *preset
            );
            assert_eq!(preset.guid().parse::<PowerSchemePreset>().unwrap(), *preset);
        }
        assert!(PowerSchemePreset::HighPerformance.warns_on_battery());
        assert!(PowerSchemePreset::UltimatePerformance.warns_on_battery());
        assert!(!PowerSchemePreset::Balanced.warns_on_battery());
        assert!("invalid".parse::<PowerSchemePreset>().is_err());

        for preset in DnsPreset::ALL {
            assert_eq!(preset.as_str().parse::<DnsPreset>().unwrap(), *preset);
        }
        assert_eq!(
            DnsPreset::Cloudflare.ipv4_servers(),
            &["1.1.1.1", "1.0.0.1"]
        );
        assert!(DnsPreset::Dhcp.ipv4_servers().is_empty());
        assert!("invalid".parse::<DnsPreset>().is_err());

        let dhcp = DnsConfig::dhcp("Wi-Fi");
        assert!(dhcp.is_dhcp);
        assert!(dhcp.servers.is_empty());
    }
}
