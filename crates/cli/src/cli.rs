use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use windust_core::i18n::{Lang, detect_system_lang};
use windust_core::{
    AppPresetId, ExportFormat, RollbackTarget, UnattendConfig, UnattendWindustSource,
};
use windust_winops::{DnsPreset, DriftGuardTrigger, MaintenanceTaskId, PowerSchemePreset};

/// Default built-in profile used when neither `--profile` nor `--profile-file` is provided.
pub const DEFAULT_PROFILE: &str = "stable";

/// Default profile embedded into generated `autounattend.xml` files.
pub const DEFAULT_UNATTEND_PROFILE: &str = "safe-debloat";

/// Default output filename for `windust unattend generate`.
pub const DEFAULT_UNATTEND_OUTPUT: &str = "autounattend.xml";

/// WinDust — Transactional, reversible Windows 11 optimizer and native app integrator.
///
/// Run `windust` with no subcommand to launch the interactive 4-tab TUI.
#[derive(Debug, Parser)]
#[command(name = "windust", version, about, long_about = None)]
pub struct Cli {
    /// Output language override (`en` or `es`). Auto-detects system locale when omitted.
    #[arg(long, global = true, value_name = "LANG")]
    pub lang: Option<Lang>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

impl Cli {
    /// Resolves the active language from `--lang` or read-only system locale detection.
    #[must_use]
    pub fn resolved_lang(&self) -> Lang {
        self.lang.unwrap_or_else(detect_system_lang)
    }
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Compute and display an execution plan without making any changes.
    Plan(PlanArgs),
    /// Transactionally apply a profile with pre-flight checks, prefetch + SHA-256, and atomic journal.
    Apply(ApplyArgs),
    /// Revert applied sessions cleanly in LIFO order.
    Rollback(RollbackArgs),
    /// Show system inspection status, active sessions, and managed applications.
    Status(StatusArgs),
    /// Detect and optionally repair configuration drift against active journal sessions.
    Doctor(DoctorArgs),
    /// Export a profile as a portable `profile.toml` or plain auditable PowerShell (`.ps1`) script.
    Export(ExportArgs),
    /// Inspect catalog trust status or explicitly sync a signed catalog over HTTPS.
    Catalog(CatalogArgs),
    /// Upgrade WinDust-managed applications safely (SHA-256 atomic swap for portables; WinGet exact upgrade).
    Upgrade(UpgradeArgs),
    /// Manage the optional `\WinDust\DriftGuard` scheduled task (notify-only by default; `--auto-fix` opt-in).
    DriftGuard(DriftGuardArgs),
    /// List or run non-destructive 1-click Windows maintenance tasks (`dism`, `sfc`, `net-reset`, `wu-cache`, `store-winget`).
    Maintain(MaintainArgs),
    /// Generate standalone Windows 11 `autounattend.xml` files (never modifies ISO/WIM images).
    Unattend(UnattendArgs),
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct PlanArgs {
    /// Built-in profile ID (`safe-debloat`, `stable`, `performance`, `rust-edge`).
    #[arg(long, conflicts_with = "profile_file")]
    pub profile: Option<String>,

    /// Path to a custom `profile.toml` exported by `windust export`.
    #[arg(long, value_name = "PATH", conflicts_with = "profile")]
    pub profile_file: Option<PathBuf>,

    /// Optional external `catalog.toml` path (subject to the same strict SHA-256 validation).
    #[arg(long, value_name = "PATH")]
    pub catalog: Option<PathBuf>,

    /// Explicitly opt in to Tier 1 optimizations (Appx debloat and Windows Optional Features).
    #[arg(long)]
    pub allow_tier1: bool,

    /// Optional Windows power scheme preset (`balanced`, `high-performance`, `ultimate-performance`, `power-saver`).
    #[arg(long, value_name = "SCHEME")]
    pub power_scheme: Option<PowerSchemePreset>,

    /// Optional reversible DNS preset (`cloudflare`, `cloudflare-security`, `quad9`, `mullvad`, `nextdns`, `adguard`, `google`, `dhcp`).
    #[arg(long, value_name = "PRESET")]
    pub dns: Option<DnsPreset>,

    /// Repeatable app cohesion preset (`sumatrapdf`, `mpv`, `everything`, `windows-terminal`, `nilesoft-shell`, `zed`).
    #[arg(long = "preset", value_name = "PRESET")]
    pub presets: Vec<AppPresetId>,

    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct ApplyArgs {
    /// Built-in profile ID (`safe-debloat`, `stable`, `performance`, `rust-edge`).
    #[arg(long, conflicts_with = "profile_file")]
    pub profile: Option<String>,

    /// Path to a custom `profile.toml` exported by `windust export`.
    #[arg(long, value_name = "PATH", conflicts_with = "profile")]
    pub profile_file: Option<PathBuf>,

    /// Optional external `catalog.toml` path (subject to the same strict SHA-256 validation).
    #[arg(long, value_name = "PATH")]
    pub catalog: Option<PathBuf>,

    /// Preview every change without modifying the OS or writing a journal.
    #[arg(long)]
    pub dry_run: bool,

    /// Keep already-applied steps in `PartialFailed` state instead of auto-rolling back on error.
    #[arg(long)]
    pub keep_partial: bool,

    /// Skip best-effort Windows System Restore Point creation.
    #[arg(long)]
    pub skip_restore_point: bool,

    /// Allow `apply` to proceed even if Windows reports a pending reboot.
    #[arg(long)]
    pub force_pending_reboot: bool,

    /// Explicitly opt in to Tier 1 optimizations (Appx debloat and Windows Optional Features).
    #[arg(long)]
    pub allow_tier1: bool,

    /// Optional Windows power scheme preset (`balanced`, `high-performance`, `ultimate-performance`, `power-saver`).
    #[arg(long, value_name = "SCHEME")]
    pub power_scheme: Option<PowerSchemePreset>,

    /// Optional reversible DNS preset (`cloudflare`, `cloudflare-security`, `quad9`, `mullvad`, `nextdns`, `adguard`, `google`, `dhcp`).
    #[arg(long, value_name = "PRESET")]
    pub dns: Option<DnsPreset>,

    /// Repeatable app cohesion preset (`sumatrapdf`, `mpv`, `everything`, `windows-terminal`, `nilesoft-shell`, `zed`).
    #[arg(long = "preset", value_name = "PRESET")]
    pub presets: Vec<AppPresetId>,

    /// Disable all interactive prompts (never prompts for confirmation or `ms-settings:defaultapps`).
    #[arg(long)]
    pub non_interactive: bool,

    /// Auto-confirm the apply prompt without waiting for interactive `[y/N]` input.
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct RollbackArgs {
    /// Revert the latest active `Apply` session together with any dependent `Repair` sessions.
    #[arg(long, conflicts_with_all = ["session", "all"])]
    pub last: bool,

    /// Revert a specific journal session ID (plus any dependent `Repair` sessions).
    #[arg(long, value_name = "ID", conflicts_with_all = ["last", "all"])]
    pub session: Option<String>,

    /// Revert all active sessions in strict LIFO order.
    #[arg(long, conflicts_with_all = ["last", "session"])]
    pub all: bool,

    /// Preview rollback operations without modifying the OS or journal.
    #[arg(long)]
    pub dry_run: bool,

    /// Skip interactive confirmation prompt.
    #[arg(short = 'y', long)]
    pub yes: bool,
}

impl RollbackArgs {
    /// Resolves the mutually exclusive CLI flags into a `RollbackTarget` (defaults to `Last`).
    #[must_use]
    pub fn target(&self) -> RollbackTarget {
        if self.all {
            RollbackTarget::All
        } else if let Some(ref id) = self.session {
            RollbackTarget::Session(id.clone())
        } else {
            RollbackTarget::Last
        }
    }
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct StatusArgs {
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct DoctorArgs {
    /// Repair detected drift transactionally in a new `Repair` journal session.
    #[arg(long)]
    pub fix: bool,

    /// Preview drift repairs without modifying the OS or writing a journal.
    #[arg(long)]
    pub dry_run: bool,

    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct ExportArgs {
    /// Destination path for the exported file (pass `-` to write to stdout).
    #[arg(short = 'o', long, value_name = "FILE")]
    pub output: PathBuf,

    /// Built-in profile ID to export (defaults to `stable`).
    #[arg(long, conflicts_with = "profile_file")]
    pub profile: Option<String>,

    /// Path to a custom `profile.toml` exported by `windust export`.
    #[arg(long, value_name = "PATH", conflicts_with = "profile")]
    pub profile_file: Option<PathBuf>,

    /// Output format: `toml` (default portable profile) or `ps1` (plain auditable PowerShell script).
    #[arg(long, value_name = "FORMAT", default_value = "toml")]
    pub format: ExportFormat,

    /// Optional external `catalog.toml` path.
    #[arg(long, value_name = "PATH")]
    pub catalog: Option<PathBuf>,

    /// Explicitly opt in to Tier 1 optimizations when exporting PowerShell scripts.
    #[arg(long)]
    pub allow_tier1: bool,

    /// Optional Windows power scheme preset to include in PowerShell export.
    #[arg(long, value_name = "SCHEME")]
    pub power_scheme: Option<PowerSchemePreset>,

    /// Optional reversible DNS preset to include in PowerShell export.
    #[arg(long, value_name = "PRESET")]
    pub dns: Option<DnsPreset>,

    /// Repeatable app cohesion preset to include in PowerShell export.
    #[arg(long = "preset", value_name = "PRESET")]
    pub presets: Vec<AppPresetId>,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct CatalogArgs {
    #[command(subcommand)]
    pub command: CatalogCommands,
}

#[derive(Debug, Subcommand, Clone, PartialEq, Eq)]
pub enum CatalogCommands {
    /// Show active catalog trust state (`Embedded` vs `SignedCache`), cache paths, and counts (zero network).
    Status(CatalogStatusArgs),
    /// Explicitly download and Ed25519-verify a remote catalog into the local cache.
    Sync(CatalogSyncArgs),
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct CatalogStatusArgs {
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct CatalogSyncArgs {
    /// Optional HTTPS catalog URL (must be on `github.com` or `raw.githubusercontent.com`).
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,

    /// Optional HTTPS detached Ed25519 signature URL (defaults to `<url>.sig` when `--url` is set).
    #[arg(long, value_name = "URL")]
    pub sig_url: Option<String>,

    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct UpgradeArgs {
    /// Preview available upgrades without downloading or modifying any application.
    #[arg(long)]
    pub dry_run: bool,

    /// Restrict upgrade check/execution to a single managed application ID.
    #[arg(long, value_name = "ID")]
    pub app: Option<String>,

    /// Optional external `catalog.toml` path (otherwise uses `Catalog::load_best`).
    #[arg(long, value_name = "PATH")]
    pub catalog: Option<PathBuf>,

    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct DriftGuardArgs {
    #[command(subcommand)]
    pub command: DriftGuardCommands,
}

#[derive(Debug, Subcommand, Clone, PartialEq, Eq)]
pub enum DriftGuardCommands {
    /// Install or update `\WinDust\DriftGuard` (defaults to notify/diagnostic-only; `--auto-fix` is opt-in).
    Install(DriftGuardInstallArgs),
    /// Remove the `\WinDust\DriftGuard` scheduled task and local metadata.
    Remove(DriftGuardRemoveArgs),
    /// Query current `\WinDust\DriftGuard` task status (read-only, zero mutations).
    Status(DriftGuardStatusArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum CliDriftGuardTrigger {
    /// Trigger at user logon.
    #[default]
    Logon,
    /// Trigger after Windows Update installs an update (Event ID 19).
    #[value(name = "windows-update", alias = "windows_update")]
    WindowsUpdate,
    /// Trigger both at user logon and after Windows Update (Event ID 19).
    Both,
}

impl From<CliDriftGuardTrigger> for DriftGuardTrigger {
    fn from(trigger: CliDriftGuardTrigger) -> Self {
        match trigger {
            CliDriftGuardTrigger::Logon => Self::Logon,
            CliDriftGuardTrigger::WindowsUpdate => Self::WindowsUpdate,
            CliDriftGuardTrigger::Both => Self::Both,
        }
    }
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct DriftGuardInstallArgs {
    /// Opt in to automatically running `windust doctor --fix` when drift is detected (default: notify-only).
    #[arg(long)]
    pub auto_fix: bool,

    /// Schedule trigger for `\WinDust\DriftGuard` (`logon`, `windows-update`, or `both`).
    #[arg(long, value_enum, default_value_t = CliDriftGuardTrigger::Logon)]
    pub trigger: CliDriftGuardTrigger,

    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct DriftGuardRemoveArgs {
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct DriftGuardStatusArgs {
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum MaintainAction {
    /// List all available non-destructive 1-click maintenance tasks.
    List,
    /// Repair Windows component store corruption via DISM /RestoreHealth.
    Dism,
    /// Scan and repair protected Windows system files via SFC /scannow.
    Sfc,
    /// Flush DNS cache and reset Winsock and TCP/IP stack (reboot recommended).
    #[value(name = "net-reset")]
    NetReset,
    /// Non-destructively rename SoftwareDistribution & catroot2 to .bak and restart wuauserv/bits.
    #[value(name = "wu-cache")]
    WuCache,
    /// Reset WinGet sources and refresh Microsoft Store package cache.
    #[value(name = "store-winget")]
    StoreWinget,
}

impl MaintainAction {
    /// Maps a runnable maintenance action to its [`MaintenanceTaskId`], or `None` for `list`.
    #[must_use]
    pub const fn task_id(self) -> Option<MaintenanceTaskId> {
        match self {
            Self::List => None,
            Self::Dism => Some(MaintenanceTaskId::DismRestoreHealth),
            Self::Sfc => Some(MaintenanceTaskId::SfcScanNow),
            Self::NetReset => Some(MaintenanceTaskId::NetworkReset),
            Self::WuCache => Some(MaintenanceTaskId::WindowsUpdateCacheReset),
            Self::StoreWinget => Some(MaintenanceTaskId::StoreAndWingetRepair),
        }
    }
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct MaintainArgs {
    /// Maintenance action (`list`, `dism`, `sfc`, `net-reset`, `wu-cache`, `store-winget`).
    #[arg(value_enum)]
    pub action: MaintainAction,

    /// Preview the maintenance action without invoking OS commands or requiring Admin.
    #[arg(long)]
    pub dry_run: bool,

    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct UnattendArgs {
    #[command(subcommand)]
    pub command: UnattendCommands,
}

#[derive(Debug, Subcommand, Clone, PartialEq, Eq)]
pub enum UnattendCommands {
    /// Generate a standalone Windows 11 `autounattend.xml` file for USB installation media.
    Generate(UnattendGenerateArgs),
}

#[derive(Debug, Args, Clone, PartialEq, Eq)]
pub struct UnattendGenerateArgs {
    /// Built-in WinDust profile applied on first logon (default: `safe-debloat`).
    #[arg(long, default_value = DEFAULT_UNATTEND_PROFILE, value_name = "NAME")]
    pub profile: String,

    /// Output path for `autounattend.xml` (default: `autounattend.xml`; pass `-` for stdout).
    #[arg(short = 'o', long, default_value = DEFAULT_UNATTEND_OUTPUT, value_name = "PATH")]
    pub output: PathBuf,

    /// Local Windows administrator account name created during OOBE.
    #[arg(long, default_value = "User", value_name = "NAME")]
    pub username: String,

    /// Computer hostname (`1..=15` ASCII letters, digits, or hyphens).
    #[arg(long, default_value = "WINDUST-PC", value_name = "NAME")]
    pub computer_name: String,

    /// BCP-47 Windows UI language tag (e.g. `en-US`, `es-ES`).
    #[arg(long, default_value = "en-US", value_name = "TAG")]
    pub ui_language: String,

    /// Windows keyboard / input locale tag (e.g. `en-US`, `es-ES`, `0409:00000409`).
    #[arg(long, default_value = "en-US", value_name = "TAG")]
    pub input_locale: String,

    /// Windows Time Zone ID (e.g. `UTC`, `Eastern Standard Time`, `Romance Standard Time`).
    #[arg(long, default_value = "UTC", value_name = "TZ")]
    pub time_zone: String,

    /// Opt-in LabConfig hardware bypasses for VMs / legacy hardware (`BypassTPMCheck`, etc.).
    #[arg(long)]
    pub bypass_hw_checks: bool,

    /// Optional HTTPS GitHub Releases URL for `windust.exe` (must be paired with `--windust-sha256`).
    #[arg(
        long,
        value_name = "URL",
        requires = "windust_sha256",
        conflicts_with = "no_windust"
    )]
    pub windust_url: Option<String>,

    /// Expected 64-character hex SHA-256 digest for `--windust-url`.
    #[arg(
        long,
        value_name = "HEX64",
        requires = "windust_url",
        conflicts_with = "no_windust"
    )]
    pub windust_sha256: Option<String>,

    /// Do not schedule any WinDust first-logon bootstrap command (OOBE/local account only).
    #[arg(long, conflicts_with_all = ["windust_url", "windust_sha256"])]
    pub no_windust: bool,

    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

impl UnattendGenerateArgs {
    /// Converts CLI flags into a validated-ready [`UnattendConfig`].
    pub fn to_config(&self) -> Result<UnattendConfig, String> {
        let windust_source = if self.no_windust {
            UnattendWindustSource::None
        } else {
            match (&self.windust_url, &self.windust_sha256) {
                (Some(url), Some(sha256)) => UnattendWindustSource::Sha256Url {
                    url: url.clone(),
                    sha256: sha256.clone(),
                    profile_id: Some(self.profile.clone()),
                },
                (Some(_), None) | (None, Some(_)) => {
                    return Err(
                        "--windust-url and --windust-sha256 must be supplied together".to_owned(),
                    );
                }
                (None, None) => UnattendWindustSource::EmbeddedProfile {
                    profile_id: self.profile.clone(),
                },
            }
        };

        Ok(UnattendConfig {
            username: self.username.clone(),
            display_name: None,
            password: None,
            ui_language: self.ui_language.clone(),
            input_locale: self.input_locale.clone(),
            time_zone: self.time_zone.clone(),
            computer_name: self.computer_name.clone(),
            bypass_hw_checks: self.bypass_hw_checks,
            windust_source,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_subcommand_launches_tui() {
        let cli = Cli::try_parse_from(["windust"]).expect("bare windust should parse");
        assert!(cli.command.is_none());
        assert!(cli.lang.is_none());
    }

    #[test]
    fn parses_global_lang_flag_before_or_after_subcommand() {
        let es_before = Cli::try_parse_from(["windust", "--lang", "es", "status"])
            .expect("--lang es before subcommand");
        assert_eq!(es_before.lang, Some(Lang::Es));
        assert_eq!(es_before.resolved_lang(), Lang::Es);

        let en_after = Cli::try_parse_from(["windust", "status", "--lang", "en"])
            .expect("--lang en after subcommand");
        assert_eq!(en_after.lang, Some(Lang::En));
        assert_eq!(en_after.resolved_lang(), Lang::En);

        assert!(Cli::try_parse_from(["windust", "--lang", "fr", "status"]).is_err());
    }

    #[test]
    fn parses_plan_with_profile_catalog_and_json() {
        let cli = Cli::try_parse_from([
            "windust",
            "plan",
            "--profile",
            "rust-edge",
            "--catalog",
            "custom.toml",
            "--json",
        ])
        .expect("plan args should parse");

        match cli.command {
            Some(Commands::Plan(args)) => {
                assert_eq!(args.profile.as_deref(), Some("rust-edge"));
                assert!(args.profile_file.is_none());
                assert_eq!(args.catalog, Some(PathBuf::from("custom.toml")));
                assert!(args.power_scheme.is_none());
                assert!(args.dns.is_none());
                assert!(args.presets.is_empty());
                assert!(args.json);
            }
            other => panic!("expected Plan, got {other:?}"),
        }
    }

    #[test]
    fn parses_power_scheme_dns_and_repeatable_presets_on_plan_apply_export() {
        let plan = Cli::try_parse_from([
            "windust",
            "plan",
            "--profile",
            "stable",
            "--power-scheme",
            "high-performance",
            "--dns",
            "cloudflare",
            "--preset",
            "sumatrapdf",
            "--preset",
            "mpv",
            "--preset",
            "windows-terminal",
        ])
        .expect("plan with v0.4 flags should parse");
        match plan.command {
            Some(Commands::Plan(args)) => {
                assert_eq!(args.power_scheme, Some(PowerSchemePreset::HighPerformance));
                assert_eq!(args.dns, Some(DnsPreset::Cloudflare));
                assert_eq!(
                    args.presets,
                    vec![
                        AppPresetId::SumatraPdf,
                        AppPresetId::Mpv,
                        AppPresetId::WindowsTerminal
                    ]
                );
            }
            other => panic!("expected Plan, got {other:?}"),
        }

        let apply = Cli::try_parse_from([
            "windust",
            "apply",
            "--profile",
            "safe-debloat",
            "--power-scheme",
            "ultimate-performance",
            "--dns",
            "quad9",
            "--preset",
            "everything",
            "--dry-run",
        ])
        .expect("apply with v0.4 flags should parse");
        match apply.command {
            Some(Commands::Apply(args)) => {
                assert_eq!(
                    args.power_scheme,
                    Some(PowerSchemePreset::UltimatePerformance)
                );
                assert_eq!(args.dns, Some(DnsPreset::Quad9));
                assert_eq!(args.presets, vec![AppPresetId::Everything]);
                assert!(args.dry_run);
            }
            other => panic!("expected Apply, got {other:?}"),
        }

        let export = Cli::try_parse_from([
            "windust",
            "export",
            "-o",
            "out.ps1",
            "--format",
            "ps1",
            "--power-scheme",
            "power-saver",
            "--dns",
            "dhcp",
            "--preset",
            "mpv",
            "--preset",
            "zed",
        ])
        .expect("export with v0.4 flags should parse");
        match export.command {
            Some(Commands::Export(args)) => {
                assert_eq!(args.power_scheme, Some(PowerSchemePreset::PowerSaver));
                assert_eq!(args.dns, Some(DnsPreset::Dhcp));
                assert_eq!(args.presets, vec![AppPresetId::Mpv, AppPresetId::Zed]);
                assert_eq!(args.format, ExportFormat::PowerShell);
            }
            other => panic!("expected Export, got {other:?}"),
        }

        assert!(Cli::try_parse_from(["windust", "plan", "--power-scheme", "turbo"]).is_err());
        assert!(Cli::try_parse_from(["windust", "plan", "--dns", "invalid"]).is_err());
        assert!(Cli::try_parse_from(["windust", "plan", "--preset", "unknown"]).is_err());
    }

    #[test]
    fn parses_unattend_generate_defaults_online_and_no_windust() {
        let def = Cli::try_parse_from(["windust", "unattend", "generate"])
            .expect("default unattend generate should parse");
        match def.command {
            Some(Commands::Unattend(UnattendArgs {
                command: UnattendCommands::Generate(args),
            })) => {
                assert_eq!(args.profile, "safe-debloat");
                assert_eq!(args.output, PathBuf::from("autounattend.xml"));
                assert_eq!(args.username, "User");
                assert_eq!(args.computer_name, "WINDUST-PC");
                assert_eq!(args.ui_language, "en-US");
                assert_eq!(args.input_locale, "en-US");
                assert_eq!(args.time_zone, "UTC");
                assert!(!args.bypass_hw_checks);
                assert!(!args.no_windust);
                assert!(!args.json);
                let cfg = args.to_config().unwrap();
                assert_eq!(
                    cfg.windust_source,
                    UnattendWindustSource::EmbeddedProfile {
                        profile_id: "safe-debloat".to_owned()
                    }
                );
            }
            other => panic!("expected Unattend Generate, got {other:?}"),
        }

        let sha = "a".repeat(64);
        let online = Cli::try_parse_from([
            "windust",
            "unattend",
            "generate",
            "--profile",
            "stable",
            "--output",
            "custom.xml",
            "--username",
            "Alex",
            "--computer-name",
            "DEV-BOX",
            "--ui-language",
            "es-ES",
            "--input-locale",
            "es-ES",
            "--time-zone",
            "Romance Standard Time",
            "--bypass-hw-checks",
            "--windust-url",
            "https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe",
            "--windust-sha256",
            &sha,
            "--json",
        ])
        .expect("online unattend generate should parse");
        match online.command {
            Some(Commands::Unattend(UnattendArgs {
                command: UnattendCommands::Generate(args),
            })) => {
                assert_eq!(args.profile, "stable");
                assert_eq!(args.output, PathBuf::from("custom.xml"));
                assert_eq!(args.username, "Alex");
                assert_eq!(args.computer_name, "DEV-BOX");
                assert_eq!(args.ui_language, "es-ES");
                assert_eq!(args.input_locale, "es-ES");
                assert_eq!(args.time_zone, "Romance Standard Time");
                assert!(args.bypass_hw_checks);
                assert!(args.json);
                let cfg = args.to_config().unwrap();
                assert_eq!(
                    cfg.windust_source,
                    UnattendWindustSource::Sha256Url {
                        url:
                            "https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe"
                                .to_owned(),
                        sha256: sha,
                        profile_id: Some("stable".to_owned()),
                    }
                );
            }
            other => panic!("expected Unattend Generate, got {other:?}"),
        }

        let no_wd = Cli::try_parse_from(["windust", "unattend", "generate", "--no-windust"])
            .expect("--no-windust should parse");
        match no_wd.command {
            Some(Commands::Unattend(UnattendArgs {
                command: UnattendCommands::Generate(args),
            })) => {
                assert_eq!(
                    args.to_config().unwrap().windust_source,
                    UnattendWindustSource::None
                );
            }
            other => panic!("expected Unattend Generate, got {other:?}"),
        }

        // URL without SHA-256 or conflicting with --no-windust must fail
        assert!(
            Cli::try_parse_from([
                "windust",
                "unattend",
                "generate",
                "--windust-url",
                "https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe"
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "windust",
                "unattend",
                "generate",
                "--no-windust",
                "--windust-url",
                "https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe",
                "--windust-sha256",
                &"b".repeat(64)
            ])
            .is_err()
        );
    }

    #[test]
    fn plan_rejects_both_profile_and_profile_file() {
        let err = Cli::try_parse_from([
            "windust",
            "plan",
            "--profile",
            "stable",
            "--profile-file",
            "my.toml",
        ]);
        assert!(err.is_err());
    }

    #[test]
    fn parses_apply_with_all_flags() {
        let cli = Cli::try_parse_from([
            "windust",
            "apply",
            "--profile-file",
            "profile.toml",
            "--catalog",
            "cat.toml",
            "--dry-run",
            "--keep-partial",
            "--skip-restore-point",
            "--force-pending-reboot",
            "--non-interactive",
            "--yes",
        ])
        .expect("apply args should parse");

        match cli.command {
            Some(Commands::Apply(args)) => {
                assert!(args.profile.is_none());
                assert_eq!(args.profile_file, Some(PathBuf::from("profile.toml")));
                assert_eq!(args.catalog, Some(PathBuf::from("cat.toml")));
                assert!(args.dry_run);
                assert!(args.keep_partial);
                assert!(args.skip_restore_point);
                assert!(args.force_pending_reboot);
                assert!(args.non_interactive);
                assert!(args.yes);
            }
            other => panic!("expected Apply, got {other:?}"),
        }
    }

    #[test]
    fn parses_rollback_targets_and_rejects_conflicts() {
        let cli_last = Cli::try_parse_from(["windust", "rollback", "--last", "--dry-run", "--yes"])
            .expect("rollback --last should parse");
        match cli_last.command {
            Some(Commands::Rollback(args)) => {
                assert_eq!(args.target(), RollbackTarget::Last);
                assert!(args.dry_run);
                assert!(args.yes);
            }
            other => panic!("expected Rollback, got {other:?}"),
        }

        let cli_session = Cli::try_parse_from(["windust", "rollback", "--session", "sess-123"])
            .expect("rollback --session should parse");
        match cli_session.command {
            Some(Commands::Rollback(args)) => {
                assert_eq!(
                    args.target(),
                    RollbackTarget::Session("sess-123".to_owned())
                );
            }
            other => panic!("expected Rollback, got {other:?}"),
        }

        let cli_all =
            Cli::try_parse_from(["windust", "rollback", "--all"]).expect("rollback --all");
        match cli_all.command {
            Some(Commands::Rollback(args)) => {
                assert_eq!(args.target(), RollbackTarget::All);
            }
            other => panic!("expected Rollback, got {other:?}"),
        }

        assert!(Cli::try_parse_from(["windust", "rollback", "--last", "--all"]).is_err());
        assert!(Cli::try_parse_from(["windust", "rollback", "--session", "abc", "--all"]).is_err());
    }

    #[test]
    fn parses_status_doctor_and_export() {
        let status = Cli::try_parse_from(["windust", "status", "--json"]).expect("status");
        assert!(matches!(
            status.command,
            Some(Commands::Status(StatusArgs { json: true }))
        ));

        let doctor = Cli::try_parse_from(["windust", "doctor", "--fix", "--dry-run", "--json"])
            .expect("doc");
        assert!(matches!(
            doctor.command,
            Some(Commands::Doctor(DoctorArgs {
                fix: true,
                dry_run: true,
                json: true
            }))
        ));

        let export = Cli::try_parse_from([
            "windust",
            "export",
            "--output",
            "out.toml",
            "--profile",
            "safe-debloat",
            "--catalog",
            "c.toml",
        ])
        .expect("export");
        match export.command {
            Some(Commands::Export(args)) => {
                assert_eq!(args.output, PathBuf::from("out.toml"));
                assert_eq!(args.profile.as_deref(), Some("safe-debloat"));
                assert!(args.profile_file.is_none());
                assert_eq!(args.format, ExportFormat::Toml);
                assert_eq!(args.catalog, Some(PathBuf::from("c.toml")));
            }
            other => panic!("expected Export, got {other:?}"),
        }
    }

    #[test]
    fn parses_export_formats_and_profile_file() {
        let ps1 = Cli::try_parse_from([
            "windust",
            "export",
            "--output",
            "apply.ps1",
            "--profile",
            "stable",
            "--format",
            "ps1",
        ])
        .expect("export --format ps1 should parse");
        match ps1.command {
            Some(Commands::Export(args)) => {
                assert_eq!(args.output, PathBuf::from("apply.ps1"));
                assert_eq!(args.profile.as_deref(), Some("stable"));
                assert!(args.profile_file.is_none());
                assert_eq!(args.format, ExportFormat::PowerShell);
            }
            other => panic!("expected Export, got {other:?}"),
        }

        let ps1_from_file = Cli::try_parse_from([
            "windust",
            "export",
            "-o",
            "-",
            "--profile-file",
            "custom.toml",
            "--format",
            "ps1",
        ])
        .expect("export --profile-file --format ps1 should parse");
        match ps1_from_file.command {
            Some(Commands::Export(args)) => {
                assert_eq!(args.output, PathBuf::from("-"));
                assert!(args.profile.is_none());
                assert_eq!(args.profile_file, Some(PathBuf::from("custom.toml")));
                assert_eq!(args.format, ExportFormat::PowerShell);
            }
            other => panic!("expected Export, got {other:?}"),
        }

        assert!(
            Cli::try_parse_from([
                "windust",
                "export",
                "-o",
                "out.ps1",
                "--profile",
                "stable",
                "--profile-file",
                "custom.toml",
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from(["windust", "export", "-o", "out.bat", "--format", "bat"]).is_err()
        );
    }

    #[test]
    fn parses_catalog_status_and_sync() {
        let status = Cli::try_parse_from(["windust", "catalog", "status", "--json"])
            .expect("catalog status should parse");
        assert!(matches!(
            status.command,
            Some(Commands::Catalog(CatalogArgs {
                command: CatalogCommands::Status(CatalogStatusArgs { json: true })
            }))
        ));

        let sync = Cli::try_parse_from([
            "windust",
            "catalog",
            "sync",
            "--url",
            "https://raw.githubusercontent.com/v7237/WinDust/main/crates/catalog/catalog.toml",
            "--sig-url",
            "https://raw.githubusercontent.com/v7237/WinDust/main/crates/catalog/catalog.toml.sig",
            "--json",
        ])
        .expect("catalog sync should parse");
        match sync.command {
            Some(Commands::Catalog(CatalogArgs {
                command: CatalogCommands::Sync(args),
            })) => {
                assert_eq!(
                    args.url.as_deref(),
                    Some(
                        "https://raw.githubusercontent.com/v7237/WinDust/main/crates/catalog/catalog.toml"
                    )
                );
                assert_eq!(
                    args.sig_url.as_deref(),
                    Some(
                        "https://raw.githubusercontent.com/v7237/WinDust/main/crates/catalog/catalog.toml.sig"
                    )
                );
                assert!(args.json);
            }
            other => panic!("expected Catalog Sync, got {other:?}"),
        }
    }

    #[test]
    fn parses_allow_tier1_on_plan_apply_and_export() {
        let plan = Cli::try_parse_from(["windust", "plan", "--profile", "stable", "--allow-tier1"])
            .expect("plan --allow-tier1 should parse");
        match plan.command {
            Some(Commands::Plan(args)) => assert!(args.allow_tier1),
            other => panic!("expected Plan, got {other:?}"),
        }

        let apply = Cli::try_parse_from([
            "windust",
            "apply",
            "--profile-file",
            "tier1.toml",
            "--allow-tier1",
            "--dry-run",
        ])
        .expect("apply --allow-tier1 should parse");
        match apply.command {
            Some(Commands::Apply(args)) => {
                assert!(args.allow_tier1);
                assert!(args.dry_run);
            }
            other => panic!("expected Apply, got {other:?}"),
        }

        let export = Cli::try_parse_from([
            "windust",
            "export",
            "-o",
            "tier1.ps1",
            "--profile-file",
            "tier1.toml",
            "--format",
            "ps1",
            "--allow-tier1",
        ])
        .expect("export --allow-tier1 should parse");
        match export.command {
            Some(Commands::Export(args)) => {
                assert!(args.allow_tier1);
                assert_eq!(args.format, ExportFormat::PowerShell);
            }
            other => panic!("expected Export, got {other:?}"),
        }
    }

    #[test]
    fn parses_upgrade_drift_guard_and_maintain_commands() {
        let upgrade = Cli::try_parse_from([
            "windust",
            "upgrade",
            "--dry-run",
            "--app",
            "krokiet",
            "--catalog",
            "custom.toml",
            "--json",
        ])
        .expect("upgrade should parse");
        match upgrade.command {
            Some(Commands::Upgrade(args)) => {
                assert!(args.dry_run);
                assert_eq!(args.app.as_deref(), Some("krokiet"));
                assert_eq!(args.catalog, Some(PathBuf::from("custom.toml")));
                assert!(args.json);
            }
            other => panic!("expected Upgrade, got {other:?}"),
        }

        // Default drift-guard install must keep auto_fix = false and trigger = Logon
        let dg_default = Cli::try_parse_from(["windust", "drift-guard", "install"])
            .expect("drift-guard install should parse");
        match dg_default.command {
            Some(Commands::DriftGuard(DriftGuardArgs {
                command: DriftGuardCommands::Install(args),
            })) => {
                assert!(!args.auto_fix);
                assert_eq!(args.trigger, CliDriftGuardTrigger::Logon);
                assert!(!args.json);
            }
            other => panic!("expected DriftGuard Install, got {other:?}"),
        }

        let dg_autofix = Cli::try_parse_from([
            "windust",
            "drift-guard",
            "install",
            "--auto-fix",
            "--trigger",
            "windows-update",
            "--json",
        ])
        .expect("drift-guard install --auto-fix should parse");
        match dg_autofix.command {
            Some(Commands::DriftGuard(DriftGuardArgs {
                command: DriftGuardCommands::Install(args),
            })) => {
                assert!(args.auto_fix);
                assert_eq!(args.trigger, CliDriftGuardTrigger::WindowsUpdate);
                assert!(args.json);
            }
            other => panic!("expected DriftGuard Install, got {other:?}"),
        }

        let dg_status = Cli::try_parse_from(["windust", "drift-guard", "status", "--json"])
            .expect("drift-guard status should parse");
        assert!(matches!(
            dg_status.command,
            Some(Commands::DriftGuard(DriftGuardArgs {
                command: DriftGuardCommands::Status(DriftGuardStatusArgs { json: true })
            }))
        ));

        let dg_remove = Cli::try_parse_from(["windust", "drift-guard", "remove", "--json"])
            .expect("drift-guard remove should parse");
        assert!(matches!(
            dg_remove.command,
            Some(Commands::DriftGuard(DriftGuardArgs {
                command: DriftGuardCommands::Remove(DriftGuardRemoveArgs { json: true })
            }))
        ));

        for (slug, expected) in [
            ("list", MaintainAction::List),
            ("dism", MaintainAction::Dism),
            ("sfc", MaintainAction::Sfc),
            ("net-reset", MaintainAction::NetReset),
            ("wu-cache", MaintainAction::WuCache),
            ("store-winget", MaintainAction::StoreWinget),
        ] {
            let parsed = Cli::try_parse_from(["windust", "maintain", slug, "--dry-run", "--json"])
                .unwrap_or_else(|e| panic!("maintain {slug} should parse: {e}"));
            match parsed.command {
                Some(Commands::Maintain(args)) => {
                    assert_eq!(args.action, expected);
                    assert!(args.dry_run);
                    assert!(args.json);
                }
                other => panic!("expected Maintain({expected:?}), got {other:?}"),
            }
        }
    }
}
