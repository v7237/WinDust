use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Current supported schema version for `catalog.toml` and `profile.toml`.
pub const SCHEMA_VERSION: u32 = 1;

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

/// Functional category for grouping apps in CLI output and the ratatui TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppCategory {
    Shell,
    Search,
    System,
    Network,
    Cleanup,
    Utility,
    Editor,
    Viewer,
    Media,
    Archive,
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
}
