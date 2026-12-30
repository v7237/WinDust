use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Current supported schema version for `catalog.toml` and `profile.toml`.
pub const SCHEMA_VERSION: u32 = 1;

fn default_rank() -> u8 {
    1
}

/// Root catalog structure loaded from embedded or external `catalog.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema_version: u32,
    #[serde(default)]
    pub apps: Vec<AppEntry>,
    #[serde(default)]
    pub profiles: Vec<ProfileDef>,
}

impl Catalog {
    /// Looks up an application entry by its unique kebab-case identifier.
    #[must_use]
    pub fn find_app(&self, id: &str) -> Option<&AppEntry> {
        self.apps.iter().find(|app| app.id == id)
    }

    /// Looks up a built-in profile definition by its unique identifier.
    #[must_use]
    pub fn find_profile(&self, id: &str) -> Option<&ProfileDef> {
        self.profiles.iter().find(|profile| profile.id == id)
    }
}

/// Stability tier separating battle-tested tools from bleeding-edge Rust apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tier {
    Stable,
    Experimental,
}

/// Functional Windows bottleneck category for grouping apps in CLI, TUI, and GUI views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppCategory {
    FileManager,
    #[serde(alias = "viewer")]
    PhotoViewer,
    #[serde(alias = "system")]
    TaskManager,
    #[serde(alias = "search")]
    SearchLauncher,
    #[serde(alias = "shell")]
    ContextMenu,
    PdfViewer,
    #[serde(alias = "media")]
    MediaPlayer,
    Archive,
    Screenshot,
    Clipboard,
    Calculator,
    Editor,
    #[serde(alias = "cleanup")]
    StorageCleaner,
    #[serde(alias = "network")]
    NetworkFirewall,
    PackageManager,
    TerminalShell,
    WindowManager,
    #[serde(alias = "utility")]
    HardwareUtility,
}

impl AppCategory {
    /// All application categories in curated presentation order.
    pub const ALL: &'static [Self] = &[
        Self::FileManager,
        Self::PhotoViewer,
        Self::TaskManager,
        Self::SearchLauncher,
        Self::ContextMenu,
        Self::PdfViewer,
        Self::MediaPlayer,
        Self::Archive,
        Self::Screenshot,
        Self::Clipboard,
        Self::Calculator,
        Self::Editor,
        Self::StorageCleaner,
        Self::NetworkFirewall,
        Self::PackageManager,
        Self::TerminalShell,
        Self::WindowManager,
        Self::HardwareUtility,
    ];

    /// Canonical kebab-case string identifier for serialization and filtering.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FileManager => "file-manager",
            Self::PhotoViewer => "photo-viewer",
            Self::TaskManager => "task-manager",
            Self::SearchLauncher => "search-launcher",
            Self::ContextMenu => "context-menu",
            Self::PdfViewer => "pdf-viewer",
            Self::MediaPlayer => "media-player",
            Self::Archive => "archive",
            Self::Screenshot => "screenshot",
            Self::Clipboard => "clipboard",
            Self::Calculator => "calculator",
            Self::Editor => "editor",
            Self::StorageCleaner => "storage-cleaner",
            Self::NetworkFirewall => "network-firewall",
            Self::PackageManager => "package-manager",
            Self::TerminalShell => "terminal-shell",
            Self::WindowManager => "window-manager",
            Self::HardwareUtility => "hardware-utility",
        }
    }

    /// Human-readable display title for section headers and filter chips.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::FileManager => "File Manager",
            Self::PhotoViewer => "Photo Viewer",
            Self::TaskManager => "Task Manager",
            Self::SearchLauncher => "Search & Launcher",
            Self::ContextMenu => "Context Menu & Shell",
            Self::PdfViewer => "PDF & Document Viewer",
            Self::MediaPlayer => "Media Player",
            Self::Archive => "Archive Manager",
            Self::Screenshot => "Screenshot & Capture",
            Self::Clipboard => "Clipboard Manager",
            Self::Calculator => "Calculator",
            Self::Editor => "Text & Code Editor",
            Self::StorageCleaner => "Storage & Duplicate Cleaner",
            Self::NetworkFirewall => "Network & Firewall",
            Self::PackageManager => "Uninstaller & Package Manager",
            Self::TerminalShell => "Terminal Emulator",
            Self::WindowManager => "Window Tiling",
            Self::HardwareUtility => "Utilities & Hardware",
        }
    }

    /// Short description of the Windows built-in component this category replaces or augments.
    #[must_use]
    pub const fn replaces_label(self) -> &'static str {
        match self {
            Self::FileManager => "Replaces File Explorer (companion)",
            Self::PhotoViewer => "Replaces Windows Photos",
            Self::TaskManager => "Replaces Task Manager",
            Self::SearchLauncher => "Replaces Windows Search & Start",
            Self::ContextMenu => "Replaces Windows 11 Context Menu",
            Self::PdfViewer => "Replaces Microsoft Edge PDF",
            Self::MediaPlayer => "Replaces Windows Media Player",
            Self::Archive => "Replaces Windows Compressed Folders",
            Self::Screenshot => "Replaces Snipping Tool",
            Self::Clipboard => "Replaces Windows Clipboard History",
            Self::Calculator => "Replaces Windows Calculator",
            Self::Editor => "Replaces Windows Notepad",
            Self::StorageCleaner => "Replaces Storage Sense & Disk Cleanup",
            Self::NetworkFirewall => "Replaces Windows Firewall UI",
            Self::PackageManager => "Replaces Apps & Features / Store",
            Self::TerminalShell => "Replaces Windows Console / Terminal",
            Self::WindowManager => "Enhances Windows Snap Layouts",
            Self::HardwareUtility => "Replaces Explorer Copy & OEM Suites",
        }
    }
}

/// Curated application entry in `catalog.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub tier: Tier,
    pub category: AppCategory,
    pub homepage: String,
    pub license: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub github_repo: Option<String>,
    #[serde(default)]
    pub github_stars: Option<u32>,
    #[serde(default)]
    pub stack: String,
    /// Relative rank within [`Self::category`] (`1` = top pick).
    #[serde(default = "default_rank")]
    pub rank: u8,
    #[serde(default)]
    pub impact_note: String,
    #[serde(default)]
    pub replaces: Option<String>,
    #[serde(default)]
    pub winget: Option<WinGetSource>,
    #[serde(default)]
    pub github_release: Option<GitHubReleaseSource>,
    /// Whether installing this app warrants offering `ms-settings:defaultapps`
    /// at the end of an interactive `apply` (never forced, never in `--non-interactive`).
    #[serde(default)]
    pub suggests_default_apps: bool,
    #[serde(default)]
    pub autostart: Option<AutostartSpec>,
    /// Explicit opt-in IFEO capability. Only populate when the package ships an
    /// IFEO-aware launcher binary that handles receiving the target executable as `argv[1]`.
    #[serde(default)]
    pub ifeo: Option<IfeoCapability>,
}

/// Official WinGet package source (always executed with `--exact --source winget`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WinGetSource {
    pub id: String,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Strictly portable GitHub Releases source with mandatory 64-hex SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubReleaseSource {
    /// Repository in `owner/name` format.
    pub repo: String,
    /// Release tag (e.g. `v1.4.2`).
    pub tag: String,
    /// Direct download URL strictly under `https://github.com/<owner>/<name>/releases/download/`.
    pub url: String,
    /// Lowercase or uppercase 64-character hex SHA-256 digest (mandatory, never placeholder).
    pub sha256: String,
    /// Strictly portable packaging format (setup/NSIS installers are forbidden here).
    pub install_kind: InstallKind,
    /// Relative path to the main executable inside `%LOCALAPPDATA%\WinDust\apps\<id>`.
    pub executable: String,
}

/// Allowed portable asset formats for `github_release` entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    /// Single standalone portable `.exe` (never a setup/NSIS installer).
    PortableExe,
    /// Portable `.zip` archive extracted safely (Zip Slip checked) into the managed app dir.
    PortableZip,
}

/// Optional managed HKCU Run autostart specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutostartSpec {
    /// Registry value name under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
    pub run_value_name: String,
    /// Relative executable path inside the managed app directory (always quoted when written).
    pub relative_executable: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// Explicit IFEO launcher capability declared by an application entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IfeoCapability {
    /// Target executable name in the IFEO allowlist (MVP: `"taskmgr.exe"` only).
    pub target_exe: String,
    /// Relative path to the dedicated IFEO launcher binary (e.g. `"argus-taskmgr-launcher.exe"`).
    pub launcher_executable: String,
    /// Must be `true` to confirm the launcher safely handles `target_exe` passed as `argv[1]`.
    pub supports_argv1_passthrough: bool,
}

/// Reversible system integration and policy tweaks supported in MVP v0.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TweakId {
    Win11Debloat,
    JustTheBrowserChrome,
    JustTheBrowserEdge,
    JustTheBrowserBrave,
    WSearchDisable,
    IfeoTaskmgr,
}

impl TweakId {
    /// Canonical snake_case identifier for display, JSON output, and journals.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Win11Debloat => "win11_debloat",
            Self::JustTheBrowserChrome => "just_the_browser_chrome",
            Self::JustTheBrowserEdge => "just_the_browser_edge",
            Self::JustTheBrowserBrave => "just_the_browser_brave",
            Self::WSearchDisable => "wsearch_disable",
            Self::IfeoTaskmgr => "ifeo_taskmgr",
        }
    }
}

/// Built-in profile definition inside `catalog.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDef {
    pub id: String,
    pub name: String,
    pub description: String,
    pub tier: Tier,
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub tweaks: Vec<TweakId>,
    /// Granular reversible optimization IDs selected by this profile.
    #[serde(default)]
    pub optimizations: Vec<String>,
    /// Explicit opt-in app ID for `TweakId::IfeoTaskmgr`. Only valid if the
    /// referenced app declares a compatible `IfeoCapability`.
    #[serde(default)]
    pub ifeo_taskmgr_app: Option<String>,
}

/// Portable user selection exported via `windust export` and loaded via `apply --profile-file`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfileFile {
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub base_profile: Option<String>,
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub tweaks: Vec<TweakId>,
    /// Granular reversible optimization IDs exported/imported alongside legacy `tweaks`.
    #[serde(default)]
    pub optimizations: Vec<String>,
    #[serde(default)]
    pub ifeo_taskmgr_app: Option<String>,
}

/// Errors produced when loading, parsing, validating, or exporting catalogs/profiles.
#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("failed to read catalog or profile file: {0}")]
    Io(#[from] std::io::Error),

    #[error("failed to parse TOML: {0}")]
    TomlDeserialize(#[from] toml::de::Error),

    #[error("failed to serialize TOML: {0}")]
    TomlSerialize(#[from] toml::ser::Error),

    #[error("unsupported schema version {found}; expected {expected}")]
    UnsupportedSchemaVersion { found: u32, expected: u32 },

    #[error("validation failed:\n{0}")]
    Validation(String),

    #[error("catalog sync URL rejected: {0}")]
    SyncUrlRejected(String),

    #[error("catalog sync network error: {0}")]
    SyncNetwork(String),

    #[error("catalog sync payload from '{url}' exceeded maximum size of {max_bytes} bytes")]
    PayloadTooLarge { url: String, max_bytes: u64 },

    #[error("catalog signature verification failed: {0}")]
    SignatureVerification(String),
}
