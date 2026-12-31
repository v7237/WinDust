use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use windust_winops::is_allowed_download_url;

/// Shared UI/CLI language selector for WinDust i18n (v0.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Es,
}

impl Lang {
    pub const ALL: &'static [Self] = &[Self::En, Self::Es];

    /// Canonical BCP-47 short code (`"en"` or `"es"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
        }
    }

    /// Human-readable language label for CLI flags and GUI switchers.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Es => "Espanol",
        }
    }

    /// Switches between English and Spanish.
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::En => Self::Es,
            Self::Es => Self::En,
        }
    }

    /// Best-effort read-only language detection from `WINDUST_LANG` or `LANG` environment variables,
    /// defaulting safely to [`Lang::En`].
    #[must_use]
    pub fn detect_from_env() -> Self {
        for var in ["WINDUST_LANG", "LANG", "LC_ALL"] {
            if let Ok(raw) = std::env::var(var)
                && let Ok(parsed) = raw.parse::<Self>()
            {
                return parsed;
            }
        }
        Self::En
    }
}

impl FromStr for Lang {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let normalized = s.trim().to_ascii_lowercase();
        let primary = normalized.split(['-', '_', '.']).next().unwrap_or_default();
        match primary {
            "en" | "english" => Ok(Self::En),
            "es" | "spanish" | "espanol" | "español" => Ok(Self::Es),
            _ => Err(format!(
                "unsupported language '{s}' (expected 'en' or 'es')"
            )),
        }
    }
}

/// Curated application configuration presets applied reversibly with mandatory user backups (v0.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppPresetId {
    SumatraPdf,
    Mpv,
    Everything,
    WindowsTerminal,
    NilesoftShell,
    Zed,
}

impl AppPresetId {
    pub const ALL: &'static [Self] = &[
        Self::SumatraPdf,
        Self::Mpv,
        Self::Everything,
        Self::WindowsTerminal,
        Self::NilesoftShell,
        Self::Zed,
    ];

    /// The four flagship v0.4 cohesion combos surfaced prominently in CLI and GUI.
    pub const STAR_COMBOS: &'static [Self] = &[
        Self::SumatraPdf,
        Self::Mpv,
        Self::Everything,
        Self::WindowsTerminal,
    ];

    /// Canonical kebab-case preset identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SumatraPdf => "sumatrapdf",
            Self::Mpv => "mpv",
            Self::Everything => "everything",
            Self::WindowsTerminal => "windows-terminal",
            Self::NilesoftShell => "nilesoft-shell",
            Self::Zed => "zed",
        }
    }

    /// Corresponding catalog application ID (or built-in target ID for Windows Terminal).
    #[must_use]
    pub const fn app_id(self) -> &'static str {
        match self {
            Self::SumatraPdf => "sumatrapdf",
            Self::Mpv => "mpv",
            Self::Everything => "everything",
            Self::WindowsTerminal => "windows-terminal",
            Self::NilesoftShell => "nilesoft-shell",
            Self::Zed => "zed",
        }
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::SumatraPdf => "SumatraPDF (Dark Theme)",
            Self::Mpv => "mpv (Hardware Decode + gpu-next)",
            Self::Everything => "Everything + Flux Launcher (IPC & Tray)",
            Self::WindowsTerminal => "Windows Terminal (Clean Dark Profile)",
            Self::NilesoftShell => "Nilesoft Shell (Clean Modern Context Menu)",
            Self::Zed => "Zed (Telemetry Off + Clean Dark Defaults)",
        }
    }

    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::SumatraPdf => {
                "Minimal dark reader theme and fast startup settings for SumatraPDF."
            }
            Self::Mpv => {
                "Hardware video decoding (hwdec=auto-safe) with modern vo=gpu-next renderer."
            }
            Self::Everything => {
                "Background tray + IPC readiness for instant Everything + Flux Launcher queries."
            }
            Self::WindowsTerminal => {
                "Minimal dark Windows Terminal profile with clean defaults and instant startup."
            }
            Self::NilesoftShell => {
                "Minimal dark theme configuration for Nilesoft Shell context menus."
            }
            Self::Zed => {
                "Privacy-first Zed settings (telemetry disabled, clean dark theme, format on save)."
            }
        }
    }
}

impl FromStr for AppPresetId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sumatrapdf" | "sumatra" | "sumatra-pdf" => Ok(Self::SumatraPdf),
            "mpv" => Ok(Self::Mpv),
            "everything" | "everything-flux" | "everything_flux" => Ok(Self::Everything),
            "windows-terminal" | "windows_terminal" | "wt" => Ok(Self::WindowsTerminal),
            "nilesoft-shell" | "nilesoft_shell" | "nilesoft" => Ok(Self::NilesoftShell),
            "zed" => Ok(Self::Zed),
            other => Err(format!("unsupported app preset '{other}'")),
        }
    }
}

/// Outcome of applying a single reversible application preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPresetApplyResult {
    pub preset: AppPresetId,
    pub config_path: PathBuf,
    pub existed_before: bool,
    #[serde(default)]
    pub backup_path: Option<PathBuf>,
    /// True when a preexisting user config file was backed up and replaced (must surface warning).
    pub warning_overwrote_existing: bool,
}

/// How the generated `autounattend.xml` bootstraps WinDust on first logon (never mutates ISO/WIM).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum UnattendWindustSource {
    /// Invoke a local USB/offline copy of `windust.exe` with a built-in profile ID.
    EmbeddedProfile { profile_id: String },
    /// Fetch a pinned `windust.exe` from an HTTPS GitHub URL verified with a 64-hex SHA-256 hash
    /// and run the selected profile (defaults to `"safe-debloat"` when `None`).
    Sha256Url {
        url: String,
        sha256: String,
        #[serde(default)]
        profile_id: Option<String>,
    },
    /// Do not schedule any WinDust post-install command.
    None,
}

/// Safe, validated specification for generating a standalone Windows 11 `autounattend.xml`
/// (placed on installation media by the user; WinDust NEVER modifies or builds ISO/WIM images).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnattendConfig {
    /// Local Windows administrator account name created during OOBE.
    pub username: String,
    /// Optional human-readable full name for the local account.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Optional local account password (leave `None` for passwordless local VM/test account).
    #[serde(default)]
    pub password: Option<String>,
    /// BCP-47 Windows UI language tag (e.g. `"en-US"`, `"es-ES"`).
    pub ui_language: String,
    /// Keyboard/input locale tag (e.g. `"en-US"`, `"0409:00000409"`, `"es-ES"`).
    pub input_locale: String,
    /// Windows Time Zone ID (e.g. `"UTC"`, `"Eastern Standard Time"`, `"SA Pacific Standard Time"`).
    pub time_zone: String,
    /// NetBIOS/DNS host name (`1..=15` ASCII alphanumeric or `-`, not starting/ending with `-`).
    pub computer_name: String,
    /// Opt-in LabConfig registry bypasses for VM / legacy hardware testing (`BypassTPMCheck`, etc.).
    #[serde(default)]
    pub bypass_hw_checks: bool,
    /// Optional WinDust FirstLogon bootstrap source (embedded profile or SHA-256 verified URL).
    pub windust_source: UnattendWindustSource,
}

impl Default for UnattendConfig {
    fn default() -> Self {
        Self {
            username: "User".to_owned(),
            display_name: None,
            password: None,
            ui_language: "en-US".to_owned(),
            input_locale: "en-US".to_owned(),
            time_zone: "UTC".to_owned(),
            computer_name: "WINDUST-PC".to_owned(),
            bypass_hw_checks: false,
            windust_source: UnattendWindustSource::EmbeddedProfile {
                profile_id: "safe-debloat".to_owned(),
            },
        }
    }
}

/// Strictly escapes all five XML special characters (`&`, `<`, `>`, `"`, `'`) to prevent XML injection.
#[must_use]
pub fn escape_xml_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Validates an [`UnattendConfig`] against Windows naming rules and XML/command injection vectors.
pub fn validate_unattend_config(cfg: &UnattendConfig) -> Result<(), String> {
    let username = cfg.username.trim();
    if username.is_empty() || username.len() > 20 {
        return Err("username must be 1..=20 characters".to_owned());
    }
    if username.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '"' | '/'
                    | '\\'
                    | '['
                    | ']'
                    | ':'
                    | ';'
                    | '|'
                    | '='
                    | ','
                    | '+'
                    | '*'
                    | '?'
                    | '<'
                    | '>'
                    | '@'
            )
    }) || username.ends_with('.')
    {
        return Err(format!(
            "username '{username}' contains forbidden Windows account characters"
        ));
    }

    if let Some(display_name) = &cfg.display_name
        && display_name.chars().any(char::is_control)
    {
        return Err("display_name cannot contain control characters".to_owned());
    }

    if let Some(password) = &cfg.password
        && password
            .chars()
            .any(|c| c == '\0' || c == '\r' || c == '\n')
    {
        return Err("password cannot contain NUL or newline control characters".to_owned());
    }

    let computer = cfg.computer_name.trim();
    if computer.is_empty()
        || computer.len() > 15
        || computer.starts_with('-')
        || computer.ends_with('-')
        || !computer
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(format!(
            "computer_name '{computer}' must be 1..=15 ASCII letters, digits, or hyphens (no leading/trailing hyphen)"
        ));
    }

    let ui_lang = cfg.ui_language.trim();
    if ui_lang.is_empty()
        || ui_lang.len() > 35
        || !ui_lang
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(format!("invalid ui_language '{ui_lang}'"));
    }

    let input_locale = cfg.input_locale.trim();
    if input_locale.is_empty()
        || input_locale.len() > 64
        || !input_locale
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | ';'))
    {
        return Err(format!("invalid input_locale '{input_locale}'"));
    }

    let tz = cfg.time_zone.trim();
    if tz.is_empty()
        || tz.len() > 64
        || !tz.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')' | '+' | '/')
        })
    {
        return Err(format!("invalid time_zone '{tz}'"));
    }

    match &cfg.windust_source {
        UnattendWindustSource::EmbeddedProfile { profile_id } => {
            let trimmed = profile_id.trim();
            if trimmed.is_empty()
                || !trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            {
                return Err(format!("invalid embedded profile_id '{trimmed}'"));
            }
        }
        UnattendWindustSource::Sha256Url {
            url,
            sha256,
            profile_id,
        } => {
            if !is_allowed_download_url(url) {
                return Err(format!(
                    "windust_source URL '{url}' must be HTTPS on github.com or *.githubusercontent.com"
                ));
            }
            let digest = sha256.trim();
            if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(
                    "windust_source sha256 must be a valid 64-character hex digest".to_owned(),
                );
            }
            if let Some(pid) = profile_id {
                let trimmed = pid.trim();
                if trimmed.is_empty()
                    || !trimmed
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                {
                    return Err(format!("invalid windust_source profile_id '{trimmed}'"));
                }
            }
        }
        UnattendWindustSource::None => {}
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_parses_bcp47_and_toggles() {
        assert_eq!("en".parse::<Lang>().unwrap(), Lang::En);
        assert_eq!("en-US".parse::<Lang>().unwrap(), Lang::En);
        assert_eq!("es".parse::<Lang>().unwrap(), Lang::Es);
        assert_eq!("es-419".parse::<Lang>().unwrap(), Lang::Es);
        assert_eq!("es_ES.UTF-8".parse::<Lang>().unwrap(), Lang::Es);
        assert_eq!("español".parse::<Lang>().unwrap(), Lang::Es);
        assert!("fr".parse::<Lang>().is_err());
        assert_eq!(Lang::En.toggle(), Lang::Es);
        assert_eq!(Lang::Es.toggle(), Lang::En);
    }

    #[test]
    fn app_preset_id_round_trips() {
        for preset in AppPresetId::ALL {
            assert_eq!(preset.as_str().parse::<AppPresetId>().unwrap(), *preset);
            assert!(!preset.title().is_empty());
            assert!(!preset.description().is_empty());
        }
        assert!("unknown".parse::<AppPresetId>().is_err());
    }

    #[test]
    fn escape_xml_text_escapes_all_five_special_characters() {
        let raw = r#"<User name="O'Connor & Co">test</User>"#;
        assert_eq!(
            escape_xml_text(raw),
            "&lt;User name=&quot;O&apos;Connor &amp; Co&quot;&gt;test&lt;/User&gt;"
        );
    }

    #[test]
    fn validate_unattend_config_accepts_default_and_blocks_injection() {
        let valid = UnattendConfig::default();
        assert!(validate_unattend_config(&valid).is_ok());

        let mut bad_user = valid.clone();
        bad_user.username = "admin<script>".to_owned();
        assert!(validate_unattend_config(&bad_user).is_err());

        let mut bad_pc = valid.clone();
        bad_pc.computer_name = "TOO-LONG-WINDOWS-HOST".to_owned();
        assert!(validate_unattend_config(&bad_pc).is_err());

        let mut bad_url = valid.clone();
        bad_url.windust_source = UnattendWindustSource::Sha256Url {
            url: "http://evil.example/windust.exe".to_owned(),
            sha256: "a".repeat(64),
            profile_id: Some("stable".to_owned()),
        };
        assert!(validate_unattend_config(&bad_url).is_err());

        let mut bad_sha = valid;
        bad_sha.windust_source = UnattendWindustSource::Sha256Url {
            url: "https://github.com/v7237/WinDust/releases/download/v0.3.0/windust.exe".to_owned(),
            sha256: "not-a-sha".to_owned(),
            profile_id: None,
        };
        assert!(validate_unattend_config(&bad_sha).is_err());
    }
}
