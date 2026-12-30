use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use windust_catalog::TweakId;

use crate::traits::{RegHive, RegValue, RegistryKeySpec, RegistryPolicyEntry, ServiceStartType};

/// Registry path for Google Chrome enterprise policies (`Just the Browser`).
pub const CHROME_POLICY_PATH: &str = r"SOFTWARE\Policies\Google\Chrome";

/// Registry path for Microsoft Edge enterprise policies (`Just the Browser`).
pub const EDGE_POLICY_PATH: &str = r"SOFTWARE\Policies\Microsoft\Edge";

/// Registry path for Brave enterprise policies (`Just the Browser`).
pub const BRAVE_POLICY_PATH: &str = r"SOFTWARE\Policies\BraveSoftware\Brave";

/// Registry path for Mozilla Firefox enterprise policies (`Just the Browser`).
pub const FIREFOX_POLICY_PATH: &str = r"SOFTWARE\Policies\Mozilla\Firefox";

/// Registry path for official Windows Update for Business (WUfB) deferral policies.
pub const WINDOWS_UPDATE_POLICY_PATH: &str = r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";

/// Explicit allowlist of official WUfB deferral value names permitted under
/// `HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate`.
///
/// Safety invariant: `NoAutoUpdate`, `DisableWindowsUpdateAccess`, `AUOptions`, and any
/// key disabling Windows Update MUST NEVER be added here.
pub const WUFB_ALLOWED_VALUE_NAMES: &[&str] = &[
    "ProductVersion",
    "TargetReleaseVersion",
    "TargetReleaseVersionInfo",
    "DeferFeatureUpdates",
    "DeferFeatureUpdatesPeriodInDays",
    "DeferQualityUpdates",
    "DeferQualityUpdatesPeriodInDays",
    "ExcludeWUDriversInQualityUpdate",
];

/// Returns `true` only if `entry` writes to the exact official WUfB deferral allowlist
/// under `HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate`.
#[must_use]
pub fn is_allowed_wufb_entry(entry: &RegistryPolicyEntry) -> bool {
    entry.key.hive == RegHive::Hklm
        && entry
            .key
            .path
            .eq_ignore_ascii_case(WINDOWS_UPDATE_POLICY_PATH)
        && WUFB_ALLOWED_VALUE_NAMES
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&entry.key.name))
}

/// Generates the explicit official Windows Update for Business (WUfB) *Security-Only*
/// deferral policy entries pinned to the installed Windows 11 `display_version` (e.g. `"24H2"` / `"25H2"`).
///
/// Never disables Windows Update or stops `wuauserv`; all entries are 100% reversible via WAL.
#[must_use]
pub fn wufb_security_only_entries(
    display_version: &str,
    defer_feature_days: u32,
    defer_quality_days: u32,
) -> Vec<RegistryPolicyEntry> {
    let target_release = display_version.trim();
    vec![
        string_policy(
            RegHive::Hklm,
            WINDOWS_UPDATE_POLICY_PATH,
            "ProductVersion",
            "Windows 11",
            "Pin WUfB target product to Windows 11",
        ),
        dword_policy(
            RegHive::Hklm,
            WINDOWS_UPDATE_POLICY_PATH,
            "TargetReleaseVersion",
            1,
            "Enable WUfB target release version lock",
        ),
        string_policy(
            RegHive::Hklm,
            WINDOWS_UPDATE_POLICY_PATH,
            "TargetReleaseVersionInfo",
            target_release,
            "Pin WUfB target release to the currently installed Windows 11 DisplayVersion",
        ),
        dword_policy(
            RegHive::Hklm,
            WINDOWS_UPDATE_POLICY_PATH,
            "DeferFeatureUpdates",
            1,
            "Enable WUfB feature update deferral",
        ),
        dword_policy(
            RegHive::Hklm,
            WINDOWS_UPDATE_POLICY_PATH,
            "DeferFeatureUpdatesPeriodInDays",
            defer_feature_days,
            "Defer major feature updates in days while keeping monthly security updates",
        ),
        dword_policy(
            RegHive::Hklm,
            WINDOWS_UPDATE_POLICY_PATH,
            "DeferQualityUpdates",
            1,
            "Enable WUfB quality update deferral",
        ),
        dword_policy(
            RegHive::Hklm,
            WINDOWS_UPDATE_POLICY_PATH,
            "DeferQualityUpdatesPeriodInDays",
            defer_quality_days,
            "Defer monthly quality updates briefly before installation",
        ),
    ]
}

/// Functional category grouping granular Windows 11 optimizations in CLI and GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationCategory {
    PrivacyTelemetry,
    AiCopilot,
    ShellExplorer,
    PerformanceGaming,
    Services,
    BrowserHardening,
    Network,
    ScheduledTasks,
    WindowsUpdatePolicy,
    Tier1AppxDebloat,
    Tier1OptionalFeatures,
}

impl OptimizationCategory {
    /// All optimization categories in canonical display order.
    pub const ALL: &'static [Self] = &[
        Self::PrivacyTelemetry,
        Self::AiCopilot,
        Self::ShellExplorer,
        Self::PerformanceGaming,
        Self::Services,
        Self::BrowserHardening,
        Self::Network,
        Self::ScheduledTasks,
        Self::WindowsUpdatePolicy,
        Self::Tier1AppxDebloat,
        Self::Tier1OptionalFeatures,
    ];

    /// Canonical snake_case identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PrivacyTelemetry => "privacy_telemetry",
            Self::AiCopilot => "ai_copilot",
            Self::ShellExplorer => "shell_explorer",
            Self::PerformanceGaming => "performance_gaming",
            Self::Services => "services",
            Self::BrowserHardening => "browser_hardening",
            Self::Network => "network",
            Self::ScheduledTasks => "scheduled_tasks",
            Self::WindowsUpdatePolicy => "windows_update_policy",
            Self::Tier1AppxDebloat => "tier1_appx_debloat",
            Self::Tier1OptionalFeatures => "tier1_optional_features",
        }
    }

    /// Clean human-readable category title (ASCII/plain text, zero emojis).
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::PrivacyTelemetry => "Privacy & Telemetry",
            Self::AiCopilot => "AI, Copilot & Recall",
            Self::ShellExplorer => "Shell & Explorer UX",
            Self::PerformanceGaming => "Performance & Gaming",
            Self::Services => "Safe Services",
            Self::BrowserHardening => "Browser Hardening",
            Self::Network => "Network & Updates UX",
            Self::ScheduledTasks => "Scheduled Telemetry Tasks",
            Self::WindowsUpdatePolicy => "Windows Update Policy (WUfB)",
            Self::Tier1AppxDebloat => "Tier 1: Appx Bloatware Removal",
            Self::Tier1OptionalFeatures => "Tier 1: Windows Optional Features",
        }
    }

    /// Concise summary of what optimizations in this category target.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::PrivacyTelemetry => {
                "Reduce diagnostic telemetry, ad tracking, and background feedback prompts."
            }
            Self::AiCopilot => {
                "Disable Windows Copilot, Recall snapshots, Bing web search, and Spotlight clutter."
            }
            Self::ShellExplorer => {
                "Clean up Start, Taskbar, and File Explorer defaults without patching explorer.exe."
            }
            Self::PerformanceGaming => {
                "Cut background overhead, disable GameDVR capture, and tune responsiveness."
            }
            Self::Services => {
                "Reversibly disable non-essential Windows background services via SCM."
            }
            Self::BrowserHardening => {
                "Apply official Just the Browser enterprise policies for Chrome, Edge, Brave, and Firefox."
            }
            Self::Network => {
                "Disable P2P Delivery Optimization and network throttling while keeping Windows Update intact."
            }
            Self::ScheduledTasks => {
                "Reversibly disable Windows telemetry and CEIP scheduled tasks without ever deleting them."
            }
            Self::WindowsUpdatePolicy => {
                "Configure official Windows Update for Business security-only deferral policies without disabling Windows Update."
            }
            Self::Tier1AppxDebloat => {
                "Explicit opt-in removal of consumer Appx packages (rollback restores online via Microsoft Store or WinGet)."
            }
            Self::Tier1OptionalFeatures => {
                "Explicit opt-in DISM management of WSL2, Windows Sandbox, and Hyper-V (may require a reboot)."
            }
        }
    }
}

/// Risk/preference classification separating default-safe policies from opt-in preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationSafety {
    /// Safe for general Windows 11 machines and included in default presets.
    Safe,
    /// Advanced or personal-preference tweak enabled explicitly by the user or power profiles.
    OptIn,
}

/// Reversibility tier strictly separating offline-reversible Tier 0 tweaks from explicit opt-in Tier 1 actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationTier {
    /// 100% offline reversible via registry, SCM, or task enable/disable.
    #[default]
    Tier0,
    /// Explicit opt-in only (`--allow-tier1` / reinforced GUI modal): Appx removal (online Store/WinGet restore)
    /// or Windows Optional Features (may require reboot).
    Tier1,
}

/// Concrete reversible system operation carried out by an `OptimizationItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptimizationAction {
    /// One or more reversible Registry values recorded with exact prior state in the WAL journal.
    Registry(Vec<RegistryPolicyEntry>),
    /// Reversible SCM service start-type and running-state change.
    Service {
        service_name: &'static str,
        desired_start_type: ServiceStartType,
        desired_running: bool,
        /// Optional app ID required to be present or planned before this service may be modified.
        requires_app: Option<&'static str>,
    },
    /// Reversible enable/disable toggle on a built-in Windows Scheduled Task (NEVER deleted).
    ScheduledTask {
        task_path: &'static str,
        desired_enabled: bool,
    },
    /// Dynamic Windows Update for Business (WUfB) security-only deferral policy resolved against
    /// the machine's live `DisplayVersion` during planning.
    WufbSecurityOnly {
        defer_feature_days: u32,
        defer_quality_days: u32,
    },
    /// Tier 1 opt-in removal of a consumer Appx package (restored online via Microsoft Store/WinGet).
    AppxDebloat {
        package_name: &'static str,
        package_family_name: &'static str,
        store_id: &'static str,
        remove_provisioned: bool,
    },
    /// Tier 1 opt-in Windows Optional Feature toggle via DISM (`/NoRestart`).
    OptionalFeature {
        feature_names: &'static [&'static str],
        desired_enabled: bool,
    },
}

/// Individually selectable, 100% reversible Windows 11 optimization entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptimizationItem {
    pub id: &'static str,
    pub category: OptimizationCategory,
    pub title: &'static str,
    pub description: &'static str,
    pub impact: &'static str,
    pub safety: OptimizationSafety,
    pub legacy_tweak: Option<TweakId>,
    pub action: OptimizationAction,
}

impl OptimizationItem {
    /// Returns the reversibility tier (`Tier0` offline-reversible vs `Tier1` explicit opt-in).
    #[must_use]
    pub const fn tier(&self) -> OptimizationTier {
        match self.category {
            OptimizationCategory::Tier1AppxDebloat
            | OptimizationCategory::Tier1OptionalFeatures => OptimizationTier::Tier1,
            _ => OptimizationTier::Tier0,
        }
    }

    /// Returns `true` if applying this optimization requires Administrator (UAC) privileges.
    #[must_use]
    pub fn requires_admin(&self) -> bool {
        match &self.action {
            OptimizationAction::Registry(entries) => {
                entries.iter().any(|entry| entry.key.hive == RegHive::Hklm)
            }
            OptimizationAction::Service { .. }
            | OptimizationAction::ScheduledTask { .. }
            | OptimizationAction::WufbSecurityOnly { .. }
            | OptimizationAction::OptionalFeature { .. } => true,
            OptimizationAction::AppxDebloat {
                remove_provisioned, ..
            } => *remove_provisioned,
        }
    }
}

fn dword_policy(
    hive: RegHive,
    path: &str,
    name: &str,
    value: u32,
    description: &str,
) -> RegistryPolicyEntry {
    RegistryPolicyEntry {
        key: RegistryKeySpec {
            hive,
            path: path.to_owned(),
            name: name.to_owned(),
        },
        desired: RegValue::Dword(value),
        description: description.to_owned(),
    }
}

fn string_policy(
    hive: RegHive,
    path: &str,
    name: &str,
    value: &str,
    description: &str,
) -> RegistryPolicyEntry {
    RegistryPolicyEntry {
        key: RegistryKeySpec {
            hive,
            path: path.to_owned(),
            name: name.to_owned(),
        },
        desired: RegValue::String(value.to_owned()),
        description: description.to_owned(),
    }
}

/// Returns the complete catalog of verified, 100% reversible Windows 11 optimizations.
///
/// Safety invariants:
/// - Only official Windows 11 / browser enterprise policies and safe reversible SCM services.
/// - NEVER touches Windows Defender, SmartScreen, Windows Firewall, Windows Update disabling,
///   `UserChoice`, `explorer.exe`, or Appx package removal.
#[must_use]
pub fn all_optimizations() -> &'static [OptimizationItem] {
    static CATALOG: OnceLock<Vec<OptimizationItem>> = OnceLock::new();
    CATALOG.get_or_init(build_all_optimizations).as_slice()
}

/// Looks up a single optimization by its canonical snake_case `id`.
#[must_use]
pub fn find_optimization(id: &str) -> Option<OptimizationItem> {
    all_optimizations()
        .iter()
        .find(|item| item.id == id)
        .cloned()
}

/// Returns all optimizations belonging to `category` in canonical order.
#[must_use]
pub fn optimizations_by_category(category: OptimizationCategory) -> Vec<OptimizationItem> {
    all_optimizations()
        .iter()
        .filter(|item| item.category == category)
        .cloned()
        .collect()
}

/// Expands a legacy coarse-grained `TweakId` into its corresponding granular optimization IDs.
#[must_use]
pub fn optimization_ids_for_tweak(tweak: TweakId) -> Vec<&'static str> {
    all_optimizations()
        .iter()
        .filter(|item| item.legacy_tweak == Some(tweak))
        .map(|item| item.id)
        .collect()
}

/// Returns all `OptimizationTier::Tier0` + `OptimizationSafety::Safe` optimization IDs
/// that have no app prerequisite (safe to apply standalone even in app-free profiles such as `safe-debloat`).
///
/// Safety invariant: NEVER includes any `OptimizationTier::Tier1` optimization.
#[must_use]
pub fn default_safe_optimization_ids() -> Vec<&'static str> {
    all_optimizations()
        .iter()
        .filter(|item| {
            item.tier() == OptimizationTier::Tier0
                && item.safety == OptimizationSafety::Safe
                && !matches!(
                    item.action,
                    OptimizationAction::Service {
                        requires_app: Some(_),
                        ..
                    }
                )
        })
        .map(|item| item.id)
        .collect()
}

/// Returns the deterministic, 100% reversible Registry policy entries for the given legacy tweak.
///
/// Preserves exact backward compatibility for `Win11Debloat` (8 entries),
/// `JustTheBrowserChrome` (13 entries), `JustTheBrowserEdge` (8 entries), and
/// `JustTheBrowserBrave` (6 entries). Non-policy tweaks (`WSearchDisable`, `IfeoTaskmgr`)
/// return an empty list.
#[must_use]
pub fn policies_for_tweak(tweak: TweakId) -> Vec<RegistryPolicyEntry> {
    match tweak {
        TweakId::JustTheBrowserChrome => chrome_policies(),
        TweakId::JustTheBrowserEdge => edge_policies(),
        TweakId::JustTheBrowserBrave => brave_policies(),
        TweakId::Win11Debloat => win11_debloat_policies(),
        TweakId::WSearchDisable | TweakId::IfeoTaskmgr => Vec::new(),
    }
}

/// Returns `true` if applying the registry policies for `tweak` writes to `HKLM`.
#[must_use]
pub fn tweak_policies_require_admin(tweak: TweakId) -> bool {
    policies_for_tweak(tweak)
        .iter()
        .any(|entry| entry.key.hive == RegHive::Hklm)
}

fn build_all_optimizations() -> Vec<OptimizationItem> {
    let mut items = Vec::with_capacity(71);
    items.extend(privacy_telemetry_items());
    items.extend(ai_copilot_items());
    items.extend(shell_explorer_items());
    items.extend(performance_gaming_items());
    items.extend(service_items());
    items.extend(browser_hardening_items());
    items.extend(network_items());
    items.extend(scheduled_task_items());
    items.extend(windows_update_policy_items());
    items.extend(tier1_appx_debloat_items());
    items.extend(tier1_optional_feature_items());
    items
}

fn privacy_telemetry_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "privacy_telemetry_basic",
            category: OptimizationCategory::PrivacyTelemetry,
            title: "Set Diagnostic Telemetry to Required",
            description: "Limits Windows diagnostic data to the minimum official Basic/Required level while preserving Windows Update.",
            impact: "Lower background telemetry upload",
            safety: OptimizationSafety::Safe,
            legacy_tweak: Some(TweakId::Win11Debloat),
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                r"SOFTWARE\Policies\Microsoft\Windows\DataCollection",
                "AllowTelemetry",
                1,
                "Set diagnostic telemetry to Basic/Required (preserves Windows Update)",
            )]),
        },
        OptimizationItem {
            id: "privacy_advertising_id",
            category: OptimizationCategory::PrivacyTelemetry,
            title: "Disable Windows Advertising ID",
            description: "Stops apps from using the per-user Windows Advertising ID for cross-app ad tracking.",
            impact: "No cross-app ad profiling",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
                "Enabled",
                0,
                "Disable per-user Windows Advertising ID",
            )]),
        },
        OptimizationItem {
            id: "privacy_tailored_experiences",
            category: OptimizationCategory::PrivacyTelemetry,
            title: "Disable Tailored Experiences",
            description: "Prevents Windows from using diagnostic data to show personalized tips, ads, and recommendations.",
            impact: "Fewer promotional tips",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Privacy",
                "TailoredExperiencesWithDiagnosticDataEnabled",
                0,
                "Disable tailored experiences based on diagnostic data",
            )]),
        },
        OptimizationItem {
            id: "privacy_activity_history",
            category: OptimizationCategory::PrivacyTelemetry,
            title: "Disable Activity History Upload",
            description: "Stops publishing and uploading local activity history to Microsoft while keeping Win+V Clipboard History working.",
            impact: "Stops activity cloud sync",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\System",
                    "PublishUserActivities",
                    0,
                    "Disable publishing user activity history",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\System",
                    "UploadUserActivities",
                    0,
                    "Disable uploading user activity history to Microsoft",
                ),
            ]),
        },
        OptimizationItem {
            id: "privacy_feedback_frequency",
            category: OptimizationCategory::PrivacyTelemetry,
            title: "Disable Windows Feedback Prompts",
            description: "Sets Windows feedback prompt frequency to Never and suppresses feedback notifications.",
            impact: "Zero feedback popups",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Siuf\Rules",
                    "NumberOfSIUFInPeriod",
                    0,
                    "Set Windows feedback frequency to Never",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\DataCollection",
                    "DoNotShowFeedbackNotifications",
                    1,
                    "Disable Windows feedback notifications via policy",
                ),
            ]),
        },
        OptimizationItem {
            id: "privacy_error_reporting",
            category: OptimizationCategory::PrivacyTelemetry,
            title: "Disable Windows Error Reporting",
            description: "Turns off automatic crash dump submission via official Windows Error Reporting policy.",
            impact: "No background crash uploads",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                r"SOFTWARE\Policies\Microsoft\Windows\Windows Error Reporting",
                "Disabled",
                1,
                "Disable Windows Error Reporting via official policy",
            )]),
        },
        OptimizationItem {
            id: "privacy_input_typing_telemetry",
            category: OptimizationCategory::PrivacyTelemetry,
            title: "Disable Input & Typing Telemetry",
            description: "Disables inking, typing personalization collection, contact harvesting, and online speech recognition telemetry.",
            impact: "Keeps typing and speech local",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Input\TIPC",
                    "Enabled",
                    0,
                    "Disable typing insights telemetry",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\InputPersonalization",
                    "RestrictImplicitInkCollection",
                    1,
                    "Restrict implicit ink collection",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\InputPersonalization",
                    "RestrictImplicitTextCollection",
                    1,
                    "Restrict implicit text collection",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\InputPersonalization\TrainedDataStore",
                    "HarvestContacts",
                    0,
                    "Disable harvesting contacts for input personalization",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy",
                    "HasAccepted",
                    0,
                    "Opt out of online speech recognition telemetry",
                ),
            ]),
        },
        OptimizationItem {
            id: "privacy_app_launch_tracking",
            category: OptimizationCategory::PrivacyTelemetry,
            title: "Disable App Launch & Language Tracking",
            description: "Stops Windows from tracking app launches for Start suggestions and opts out of HTTP language list sharing.",
            impact: "Less local usage profiling",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "Start_TrackProgs",
                    0,
                    "Disable Start menu app launch tracking",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Control Panel\International\User Profile",
                    "HttpAcceptLanguageOptOut",
                    1,
                    "Opt out of sharing language list with websites",
                ),
            ]),
        },
        OptimizationItem {
            id: "privacy_location_diagnostics",
            category: OptimizationCategory::PrivacyTelemetry,
            title: "Disable Location & AppCompat Telemetry",
            description: "Disables Windows Location platform and Application Impact Telemetry via official machine policies.",
            impact: "Blocks location & app telemetry",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\LocationAndSensors",
                    "DisableLocation",
                    1,
                    "Disable Windows Location feature via policy",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\AppCompat",
                    "AITEnable",
                    0,
                    "Disable Application Impact Telemetry",
                ),
            ]),
        },
    ]
}

fn ai_copilot_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "ai_windows_copilot",
            category: OptimizationCategory::AiCopilot,
            title: "Disable Windows Copilot",
            description: "Turns off Windows Copilot integration via official HKCU policy.",
            impact: "Removes Copilot sidebar & prompts",
            safety: OptimizationSafety::Safe,
            legacy_tweak: Some(TweakId::Win11Debloat),
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Policies\Microsoft\Windows\WindowsCopilot",
                "TurnOffWindowsCopilot",
                1,
                "Turn off Windows Copilot via official policy",
            )]),
        },
        OptimizationItem {
            id: "ai_windows_recall",
            category: OptimizationCategory::AiCopilot,
            title: "Disable Windows Recall & Click to Do",
            description: "Disables AI data analysis, Recall snapshot capture, and Click to Do across HKLM and HKCU policies.",
            impact: "Blocks background screen snapshots",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Policies\Microsoft\Windows\WindowsAI",
                    "DisableAIDataAnalysis",
                    1,
                    "Disable Windows Recall AI data analysis (user policy)",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Policies\Microsoft\Windows\WindowsAI",
                    "DisableClickToDo",
                    1,
                    "Disable Windows Click to Do (user policy)",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
                    "DisableAIDataAnalysis",
                    1,
                    "Disable Windows Recall AI data analysis (machine policy)",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
                    "AllowRecallEnablement",
                    0,
                    "Disallow enabling Windows Recall",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
                    "TurnOffSavingSnapshots",
                    1,
                    "Turn off saving Recall snapshots",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
                    "DisableClickToDo",
                    1,
                    "Disable Windows Click to Do (machine policy)",
                ),
            ]),
        },
        OptimizationItem {
            id: "ai_bing_web_search",
            category: OptimizationCategory::AiCopilot,
            title: "Disable Bing Web Search in Start",
            description: "Stops Start search from sending keystrokes to Bing and disables legacy Cortana search policies.",
            impact: "Faster local-only Start search",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Policies\Microsoft\Windows\Explorer",
                    "DisableSearchBoxSuggestions",
                    1,
                    "Disable Bing web suggestions in Start Search box",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\Windows Search",
                    "AllowCortana",
                    0,
                    "Disable Cortana integration in Windows Search",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\Windows Search",
                    "CortanaConsent",
                    0,
                    "Disable Cortana consent policy",
                ),
            ]),
        },
        OptimizationItem {
            id: "ai_search_highlights",
            category: OptimizationCategory::AiCopilot,
            title: "Disable Search Highlights",
            description: "Removes rotating web illustrations and trending news cards from the taskbar search box.",
            impact: "Cleaner, lighter search box",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\SearchSettings",
                "IsDynamicSearchBoxEnabled",
                0,
                "Disable dynamic Search Highlights in taskbar",
            )]),
        },
        OptimizationItem {
            id: "ai_lockscreen_tips_spotlight",
            category: OptimizationCategory::AiCopilot,
            title: "Disable Lock Screen Tips & Spotlight Ads",
            description: "Hides fun facts, tips, and promotional Spotlight overlay cards on the Windows 11 lock screen.",
            impact: "Distraction-free lock screen",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
                    "SubscribedContent-338387Enabled",
                    0,
                    "Disable lock screen tips and tricks",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
                    "RotatingLockScreenOverlayEnabled",
                    0,
                    "Disable Spotlight lock screen text overlays",
                ),
            ]),
        },
    ]
}

fn shell_explorer_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "shell_widgets_off",
            category: OptimizationCategory::ShellExplorer,
            title: "Disable Windows 11 Widgets",
            description: "Disables the Widgets board and News & Interests background feed via official Dsh policy.",
            impact: "Stops Edge WebView2 widget feed",
            safety: OptimizationSafety::Safe,
            legacy_tweak: Some(TweakId::Win11Debloat),
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                r"SOFTWARE\Policies\Microsoft\Dsh",
                "AllowNewsAndInterests",
                0,
                "Disable Windows 11 Widgets / News and Interests",
            )]),
        },
        OptimizationItem {
            id: "shell_start_ads_suggestions",
            category: OptimizationCategory::ShellExplorer,
            title: "Disable Start Ads & Consumer Features",
            description: "Disables Windows consumer app promotions, soft-landing tips, and Start menu suggested content.",
            impact: "No promoted apps in Start",
            safety: OptimizationSafety::Safe,
            legacy_tweak: Some(TweakId::Win11Debloat),
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\CloudContent",
                    "DisableWindowsConsumerFeatures",
                    1,
                    "Disable Windows consumer promotional app suggestions",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\CloudContent",
                    "DisableSoftLanding",
                    1,
                    "Disable Windows tips and soft-landing notifications",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
                    "SubscribedContent-338388Enabled",
                    0,
                    "Disable Start menu app suggestions",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
                    "SubscribedContent-338389Enabled",
                    0,
                    "Disable Windows tips and suggestions in Start",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
                    "SystemPaneSuggestionsEnabled",
                    0,
                    "Disable Start menu system pane suggestions",
                ),
            ]),
        },
        OptimizationItem {
            id: "shell_silent_apps_sync_ads",
            category: OptimizationCategory::ShellExplorer,
            title: "Disable Silent App Installs & Sync Ads",
            description: "Blocks silent promotional app installs, OneDrive Explorer banners, Iris recommendations, and post-update OOBE nags.",
            impact: "Stops silent bloatware & nagging",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
                    "SilentInstalledAppsEnabled",
                    0,
                    "Disable silent installation of promoted apps",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
                    "SubscribedContent-310093Enabled",
                    0,
                    "Disable Windows Welcome Experience suggestions",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "Start_IrisRecommendations",
                    0,
                    "Disable Start menu Iris recommendations",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "ShowSyncProviderNotifications",
                    0,
                    "Disable sync provider ad banners in File Explorer",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement",
                    "ScoobeSystemSettingEnabled",
                    0,
                    "Disable 'Finish setting up your device' prompts",
                ),
            ]),
        },
        OptimizationItem {
            id: "shell_show_file_extensions",
            category: OptimizationCategory::ShellExplorer,
            title: "Show File Extensions in Explorer",
            description: "Always displays known file extensions in File Explorer to improve clarity and prevent spoofed extensions.",
            impact: "Safer & clearer file browsing",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "HideFileExt",
                0,
                "Show known file extensions in File Explorer",
            )]),
        },
        OptimizationItem {
            id: "shell_explorer_this_pc",
            category: OptimizationCategory::ShellExplorer,
            title: "Open File Explorer to This PC",
            description: "Changes File Explorer default launch target from Home/Quick Access to This PC.",
            impact: "Instant drive overview on launch",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "LaunchTo",
                1,
                "Launch File Explorer to This PC (1 = This PC)",
            )]),
        },
        OptimizationItem {
            id: "shell_classic_context_menu",
            category: OptimizationCategory::ShellExplorer,
            title: "Restore Classic Right-Click Context Menu",
            description: "Restores the full Win32 right-click menu via HKCU CLSID override without patching explorer.exe (takes effect after sign-out/Explorer restart).",
            impact: "No extra 'Show more options' click",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                string_policy(
                    RegHive::Hkcu,
                    r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32",
                    "",
                    "",
                    "Enable classic Windows 10 context menu CLSID override",
                ),
                string_policy(
                    RegHive::Hkcu,
                    r"Software\Classes\CLSID\{51668040-5e31-4023-bbe3-149163bd80f1}\InprocServer32",
                    "",
                    "",
                    "Enable 24H2+ companion classic context menu CLSID override",
                ),
            ]),
        },
        OptimizationItem {
            id: "shell_menu_show_delay",
            category: OptimizationCategory::ShellExplorer,
            title: "Reduce Menu Show Delay (20ms)",
            description: "Lowers the Win32 submenu hover delay from 400ms to 20ms for snappier desktop menus.",
            impact: "20x snappier submenus",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![string_policy(
                RegHive::Hkcu,
                r"Control Panel\Desktop",
                "MenuShowDelay",
                "20",
                "Set submenu display delay to 20ms",
            )]),
        },
        OptimizationItem {
            id: "shell_disable_sticky_keys_nag",
            category: OptimizationCategory::ShellExplorer,
            title: "Disable Sticky Keys Shortcut Nag",
            description: "Prevents pressing Shift five times from interrupting full-screen apps or games with the Sticky Keys prompt.",
            impact: "No accidental Shift-key popups",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![string_policy(
                RegHive::Hkcu,
                r"Control Panel\Accessibility\StickyKeys",
                "Flags",
                "506",
                "Disable Sticky Keys hotkey activation prompt",
            )]),
        },
        OptimizationItem {
            id: "shell_disable_aero_shake",
            category: OptimizationCategory::ShellExplorer,
            title: "Disable Aero Shake Minimize",
            description: "Prevents shaking a dragged window from minimizing every other open window.",
            impact: "No accidental window minimize",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "DisallowShaking",
                1,
                "Disable Aero Shake window minimization",
            )]),
        },
        OptimizationItem {
            id: "shell_disable_snap_assist",
            category: OptimizationCategory::ShellExplorer,
            title: "Disable Snap Assist Suggestions",
            description: "Disables automatic Snap Assist layout prompts when snapping windows to screen edges.",
            impact: "Cleaner manual window snapping",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "SnapAssist",
                0,
                "Disable Snap Assist window suggestions",
            )]),
        },
        OptimizationItem {
            id: "shell_taskbar_chat_off",
            category: OptimizationCategory::ShellExplorer,
            title: "Hide Taskbar Chat / Meet Now",
            description: "Hides the built-in Teams Chat / Meet Now button from the Windows 11 taskbar.",
            impact: "Cleaner taskbar",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "TaskbarMn",
                0,
                "Hide Taskbar Chat / Meet Now icon",
            )]),
        },
        OptimizationItem {
            id: "shell_explorer_compact_mode",
            category: OptimizationCategory::ShellExplorer,
            title: "Enable File Explorer Compact Mode",
            description: "Tightens vertical spacing between File Explorer rows to show more files per screen.",
            impact: "Higher file-list density",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                "UseCompactMode",
                1,
                "Enable File Explorer compact spacing",
            )]),
        },
        OptimizationItem {
            id: "shell_taskbar_end_task",
            category: OptimizationCategory::ShellExplorer,
            title: "Enable End Task on Taskbar Right-Click",
            description: "Adds the official Windows 11 'End task' action to taskbar right-click menus for hung apps.",
            impact: "1-click kill for frozen apps",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarDeveloperSettings",
                "TaskbarEndTask",
                1,
                "Enable End Task option in taskbar context menu",
            )]),
        },
    ]
}

fn performance_gaming_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "perf_disable_gamedvr",
            category: OptimizationCategory::PerformanceGaming,
            title: "Disable Xbox GameDVR Background Capture",
            description: "Turns off background screen recording hooks in GameConfigStore, GameDVR, and HKLM policy.",
            impact: "Lower frame-time spikes & GPU overhead",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"System\GameConfigStore",
                    "GameDVR_Enabled",
                    0,
                    "Disable GameDVR in GameConfigStore",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\GameDVR",
                    "AppCaptureEnabled",
                    0,
                    "Disable background app capture",
                ),
                dword_policy(
                    RegHive::Hklm,
                    r"SOFTWARE\Policies\Microsoft\Windows\GameDVR",
                    "AllowGameDVR",
                    0,
                    "Disable Windows GameDVR via policy",
                ),
            ]),
        },
        OptimizationItem {
            id: "perf_enable_game_mode",
            category: OptimizationCategory::PerformanceGaming,
            title: "Enable Windows Game Mode",
            description: "Ensures Windows Game Mode prioritizes active games and suppresses background update restarts while gaming.",
            impact: "More consistent frame pacing",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hkcu,
                r"Software\Microsoft\GameBar",
                "AutoGameModeEnabled",
                1,
                "Enable Windows Game Mode",
            )]),
        },
        OptimizationItem {
            id: "perf_enable_hags",
            category: OptimizationCategory::PerformanceGaming,
            title: "Enable Hardware-Accelerated GPU Scheduling",
            description: "Sets HwSchMode=2 so supported GPUs manage their own VRAM scheduling (reboot required).",
            impact: "Lower GPU scheduling latency",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers",
                "HwSchMode",
                2,
                "Enable Hardware-Accelerated GPU Scheduling (HAGS)",
            )]),
        },
        OptimizationItem {
            id: "perf_disable_background_apps",
            category: OptimizationCategory::PerformanceGaming,
            title: "Disable UWP Background Apps Globally",
            description: "Stops Microsoft Store / UWP apps from waking up and consuming RAM or CPU in the background.",
            impact: "Lower idle RAM & battery drain",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\BackgroundAccessApplications",
                    "GlobalUserDisabled",
                    1,
                    "Disable background execution for UWP apps globally",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\Search",
                    "BackgroundAppGlobalToggle",
                    0,
                    "Disable Search background app toggle",
                ),
            ]),
        },
        OptimizationItem {
            id: "perf_disable_fast_startup",
            category: OptimizationCategory::PerformanceGaming,
            title: "Disable Windows Fast Startup (Hiberboot)",
            description: "Forces clean kernel shutdowns instead of hybrid hibernation, preventing stale drivers and dual-boot NTFS locks.",
            impact: "Cleaner cold boots & dual-boot safety",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                r"SYSTEM\CurrentControlSet\Control\Session Manager\Power",
                "HiberbootEnabled",
                0,
                "Disable Windows Fast Startup (Hiberboot)",
            )]),
        },
        OptimizationItem {
            id: "perf_disable_mouse_acceleration",
            category: OptimizationCategory::PerformanceGaming,
            title: "Disable Mouse Acceleration (Raw 1:1)",
            description: "Turns off Enhance Pointer Precision for predictable 1:1 mouse movement in desktop and FPS games.",
            impact: "Consistent 1:1 pointer precision",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                string_policy(
                    RegHive::Hkcu,
                    r"Control Panel\Mouse",
                    "MouseSpeed",
                    "0",
                    "Disable mouse acceleration curve",
                ),
                string_policy(
                    RegHive::Hkcu,
                    r"Control Panel\Mouse",
                    "MouseThreshold1",
                    "0",
                    "Clear mouse acceleration threshold 1",
                ),
                string_policy(
                    RegHive::Hkcu,
                    r"Control Panel\Mouse",
                    "MouseThreshold2",
                    "0",
                    "Clear mouse acceleration threshold 2",
                ),
            ]),
        },
        OptimizationItem {
            id: "perf_visual_effects_snappy",
            category: OptimizationCategory::PerformanceGaming,
            title: "Snappy Visual Effects (Keep ClearType)",
            description: "Disables slow window/taskbar animations and listview shadows while keeping ClearType font smoothing crisp.",
            impact: "Instant window transitions",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects",
                    "VisualFXSetting",
                    3,
                    "Switch Visual Effects to custom preset",
                ),
                string_policy(
                    RegHive::Hkcu,
                    r"Control Panel\Desktop\WindowMetrics",
                    "MinAnimate",
                    "0",
                    "Disable window minimize/maximize animation",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "TaskbarAnimations",
                    0,
                    "Disable taskbar animations",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "ListviewAlphaSelect",
                    0,
                    "Disable translucent selection rectangle",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "ListviewShadow",
                    0,
                    "Disable desktop icon drop shadows",
                ),
                string_policy(
                    RegHive::Hkcu,
                    r"Control Panel\Desktop",
                    "FontSmoothing",
                    "2",
                    "Keep font smoothing enabled",
                ),
                dword_policy(
                    RegHive::Hkcu,
                    r"Control Panel\Desktop",
                    "FontSmoothingType",
                    2,
                    "Keep ClearType font smoothing active",
                ),
            ]),
        },
        OptimizationItem {
            id: "perf_foreground_priority",
            category: OptimizationCategory::PerformanceGaming,
            title: "Prioritize Foreground App Responsiveness",
            description: "Sets Win32PrioritySeparation to 0x26 (short variable quantum with foreground boost) for snappier interactive apps.",
            impact: "Tighter foreground CPU scheduling",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                r"SYSTEM\CurrentControlSet\Control\PriorityControl",
                "Win32PrioritySeparation",
                0x26,
                "Set Win32PrioritySeparation to 0x26 for foreground responsiveness",
            )]),
        },
    ]
}

fn service_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "svc_wsearch_disable",
            category: OptimizationCategory::Services,
            title: "Disable Windows Search Indexer (WSearch)",
            description: "Stops and disables WSearch disk indexing; strictly gated on having Everything installed or planned.",
            impact: "Eliminates background disk thrashing",
            safety: OptimizationSafety::Safe,
            legacy_tweak: Some(TweakId::WSearchDisable),
            action: OptimizationAction::Service {
                service_name: "WSearch",
                desired_start_type: ServiceStartType::Disabled,
                desired_running: false,
                requires_app: Some("everything"),
            },
        },
        OptimizationItem {
            id: "svc_diagtrack_disable",
            category: OptimizationCategory::Services,
            title: "Disable Connected User Experiences (DiagTrack)",
            description: "Stops and disables the Windows diagnostic telemetry collection service (100% reversible via SCM).",
            impact: "Stops telemetry daemon CPU/RAM",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Service {
                service_name: "DiagTrack",
                desired_start_type: ServiceStartType::Disabled,
                desired_running: false,
                requires_app: None,
            },
        },
        OptimizationItem {
            id: "svc_wersvc_disable",
            category: OptimizationCategory::Services,
            title: "Disable Error Reporting Service (WerSvc)",
            description: "Disables the Windows Error Reporting service so crashed apps do not spawn background dump uploads.",
            impact: "No crash-report service wakes",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Service {
                service_name: "WerSvc",
                desired_start_type: ServiceStartType::Disabled,
                desired_running: false,
                requires_app: None,
            },
        },
        OptimizationItem {
            id: "svc_mapsbroker_disable",
            category: OptimizationCategory::Services,
            title: "Disable Downloaded Maps Manager (MapsBroker)",
            description: "Disables background offline map downloads and periodic map update checks.",
            impact: "Removes unused background service",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Service {
                service_name: "MapsBroker",
                desired_start_type: ServiceStartType::Disabled,
                desired_running: false,
                requires_app: None,
            },
        },
        OptimizationItem {
            id: "svc_sysmain_disable",
            category: OptimizationCategory::Services,
            title: "Disable SysMain / Superfetch (SSD Opt-In)",
            description: "Stops Superfetch background disk prefetching on fast NVMe/SSD systems to reduce background I/O spikes.",
            impact: "Lower idle SSD read/write activity",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Service {
                service_name: "SysMain",
                desired_start_type: ServiceStartType::Disabled,
                desired_running: false,
                requires_app: None,
            },
        },
        OptimizationItem {
            id: "svc_fax_disable",
            category: OptimizationCategory::Services,
            title: "Disable Legacy Fax Service (Fax)",
            description: "Disables the legacy Windows Fax service on machines without fax modem hardware.",
            impact: "Reduces idle service surface",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Service {
                service_name: "Fax",
                desired_start_type: ServiceStartType::Disabled,
                desired_running: false,
                requires_app: None,
            },
        },
        OptimizationItem {
            id: "svc_remoteregistry_disable",
            category: OptimizationCategory::Services,
            title: "Disable Remote Registry Service",
            description: "Hardens the workstation by ensuring the RemoteRegistry service cannot be started over the network.",
            impact: "Smaller network attack surface",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Service {
                service_name: "RemoteRegistry",
                desired_start_type: ServiceStartType::Disabled,
                desired_running: false,
                requires_app: None,
            },
        },
    ]
}

fn browser_hardening_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "browser_chrome_jtb",
            category: OptimizationCategory::BrowserHardening,
            title: "Just the Browser: Google Chrome",
            description: "Applies 13 official Chrome enterprise policies disabling AI Mode, Gemini, local GenAI models, Shopping List, and promotions.",
            impact: "Removes Chrome AI & promo bloat",
            safety: OptimizationSafety::Safe,
            legacy_tweak: Some(TweakId::JustTheBrowserChrome),
            action: OptimizationAction::Registry(chrome_policies()),
        },
        OptimizationItem {
            id: "browser_edge_jtb",
            category: OptimizationCategory::BrowserHardening,
            title: "Just the Browser: Microsoft Edge",
            description: "Applies 8 official Edge enterprise policies disabling Sidebar/Copilot hub, Shopping Assistant, Spotlight, Collections, and recommendations.",
            impact: "Strips Edge sidebar & upsells",
            safety: OptimizationSafety::Safe,
            legacy_tweak: Some(TweakId::JustTheBrowserEdge),
            action: OptimizationAction::Registry(edge_policies()),
        },
        OptimizationItem {
            id: "browser_brave_jtb",
            category: OptimizationCategory::BrowserHardening,
            title: "Just the Browser: Brave",
            description: "Applies 6 official Brave enterprise policies disabling Rewards, Wallet, VPN upsells, Leo AI Chat, and promotions.",
            impact: "Clean privacy-first Brave UI",
            safety: OptimizationSafety::Safe,
            legacy_tweak: Some(TweakId::JustTheBrowserBrave),
            action: OptimizationAction::Registry(brave_policies()),
        },
        OptimizationItem {
            id: "browser_firefox_jtb",
            category: OptimizationCategory::BrowserHardening,
            title: "Just the Browser: Mozilla Firefox",
            description: "Applies 9 official Firefox enterprise policies disabling telemetry, Pocket, Studies, and sponsored home tiles while keeping security updates active.",
            impact: "Zero telemetry & sponsored tiles",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(firefox_policies()),
        },
    ]
}

fn network_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "net_delivery_optimization_off",
            category: OptimizationCategory::Network,
            title: "Disable P2P Delivery Optimization",
            description: "Sets DODownloadMode=0 (HTTP only) to stop peer-to-peer update uploads while keeping Windows Update working normally.",
            impact: "No surprise P2P upload saturation",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                r"SOFTWARE\Policies\Microsoft\Windows\DeliveryOptimization",
                "DODownloadMode",
                0,
                "Disable Delivery Optimization P2P sharing (HTTP-only downloads)",
            )]),
        },
        OptimizationItem {
            id: "net_disable_throttling",
            category: OptimizationCategory::Network,
            title: "Disable Multimedia Network Throttling",
            description: "Sets NetworkThrottlingIndex to 0xFFFFFFFF to prevent Windows from throttling non-multimedia packets during audio/video playback.",
            impact: "More stable gaming & LAN latency",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile",
                "NetworkThrottlingIndex",
                0xFFFF_FFFF,
                "Disable multimedia network packet throttling",
            )]),
        },
        OptimizationItem {
            id: "net_disable_wifi_sense",
            category: OptimizationCategory::Network,
            title: "Disable Wi-Fi Sense Auto-Connect",
            description: "Disables automatic connection to suggested OEM/consumer open hotspots via WcmSvc configuration.",
            impact: "Prevents unwanted hotspot joins",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                r"SOFTWARE\Microsoft\WcmSvc\wifinetworkmanager\config",
                "AutoConnectAllowedOEM",
                0,
                "Disable Wi-Fi Sense OEM hotspot auto-connect",
            )]),
        },
    ]
}

fn scheduled_task_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "task_compat_appraiser",
            category: OptimizationCategory::ScheduledTasks,
            title: "Disable Compatibility Appraiser Task",
            description: "Disables the background Microsoft Compatibility Appraiser telemetry scan without deleting the task.",
            impact: "Eliminates periodic telemetry disk spikes",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::ScheduledTask {
                task_path: r"\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser",
                desired_enabled: false,
            },
        },
        OptimizationItem {
            id: "task_program_data_updater",
            category: OptimizationCategory::ScheduledTasks,
            title: "Disable ProgramDataUpdater Task",
            description: "Disables the Application Experience ProgramDataUpdater telemetry collection task.",
            impact: "Reduces app telemetry collection",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::ScheduledTask {
                task_path: r"\Microsoft\Windows\Application Experience\ProgramDataUpdater",
                desired_enabled: false,
            },
        },
        OptimizationItem {
            id: "task_ceip_consolidator",
            category: OptimizationCategory::ScheduledTasks,
            title: "Disable CEIP Consolidator Task",
            description: "Disables the Customer Experience Improvement Program Consolidator task.",
            impact: "Stops periodic CEIP aggregation",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::ScheduledTask {
                task_path: r"\Microsoft\Windows\Customer Experience Improvement Program\Consolidator",
                desired_enabled: false,
            },
        },
        OptimizationItem {
            id: "task_ceip_usb",
            category: OptimizationCategory::ScheduledTasks,
            title: "Disable CEIP USB Telemetry Task",
            description: "Disables the Customer Experience Improvement Program UsbCeip hardware telemetry task.",
            impact: "Stops USB usage telemetry uploads",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::ScheduledTask {
                task_path: r"\Microsoft\Windows\Customer Experience Improvement Program\UsbCeip",
                desired_enabled: false,
            },
        },
        OptimizationItem {
            id: "task_feedback_dmclient",
            category: OptimizationCategory::ScheduledTasks,
            title: "Disable Feedback DmClient Task",
            description: "Disables the SIUF Feedback DmClient background diagnostic prompt task.",
            impact: "Stops scheduled feedback prompts",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::ScheduledTask {
                task_path: r"\Microsoft\Windows\Feedback\Siuf\DmClient",
                desired_enabled: false,
            },
        },
        OptimizationItem {
            id: "task_maps_updates",
            category: OptimizationCategory::ScheduledTasks,
            title: "Disable Offline Maps Update Task",
            description: "Disables the background Windows Maps automatic map-download scheduled task.",
            impact: "Prevents background offline map checks",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::ScheduledTask {
                task_path: r"\Microsoft\Windows\Maps\MapsUpdateTask",
                desired_enabled: false,
            },
        },
        OptimizationItem {
            id: "task_wer_queue",
            category: OptimizationCategory::ScheduledTasks,
            title: "Disable WER QueueReporting Task",
            description: "Disables the scheduled Windows Error Reporting QueueReporting upload task.",
            impact: "Stops scheduled crash report uploads",
            safety: OptimizationSafety::Safe,
            legacy_tweak: None,
            action: OptimizationAction::ScheduledTask {
                task_path: r"\Microsoft\Windows\Windows Error Reporting\QueueReporting",
                desired_enabled: false,
            },
        },
    ]
}

fn windows_update_policy_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "wu_security_only_wufb",
            category: OptimizationCategory::WindowsUpdatePolicy,
            title: "WUfB Security-Only Deferral Policy",
            description: "Applies official Windows Update for Business policies (Pro/Enterprise/Education): pins TargetReleaseVersion to your current DisplayVersion, defers feature updates by 365 days and quality updates by 4 days without disabling Windows Update.",
            impact: "Keeps security updates while deferring feature churn",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::WufbSecurityOnly {
                defer_feature_days: 365,
                defer_quality_days: 4,
            },
        },
        OptimizationItem {
            id: "wu_exclude_drivers",
            category: OptimizationCategory::WindowsUpdatePolicy,
            title: "Exclude Drivers from Quality Updates",
            description: "Sets official WUfB ExcludeWUDriversInQualityUpdate policy so Windows Update quality updates do not overwrite manually installed GPU or chipset drivers.",
            impact: "Prevents surprise driver rollbacks",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::Registry(vec![dword_policy(
                RegHive::Hklm,
                WINDOWS_UPDATE_POLICY_PATH,
                "ExcludeWUDriversInQualityUpdate",
                1,
                "Exclude drivers from Windows Update quality updates via official WUfB policy",
            )]),
        },
    ]
}

fn tier1_appx_debloat_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "appx_clipchamp",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Clipchamp Video Editor",
            description: "Removes preinstalled Microsoft Clipchamp Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes preinstalled consumer video editor",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "Clipchamp.Clipchamp",
                package_family_name: "Clipchamp.Clipchamp_yxz26nhyzhsrt",
                store_id: "9P1J8S7CCWWT",
                remove_provisioned: true,
            },
        },
        OptimizationItem {
            id: "appx_bing_news",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Microsoft Bing News",
            description: "Removes Microsoft News Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes Bing News consumer app",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "Microsoft.BingNews",
                package_family_name: "Microsoft.BingNews_8wekyb3d8bbwe",
                store_id: "9WZDNCRFHVFW",
                remove_provisioned: true,
            },
        },
        OptimizationItem {
            id: "appx_bing_weather",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Microsoft Bing Weather",
            description: "Removes MSN Weather Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes Bing Weather consumer app",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "Microsoft.BingWeather",
                package_family_name: "Microsoft.BingWeather_8wekyb3d8bbwe",
                store_id: "9WZDNCRFJ3Q2",
                remove_provisioned: true,
            },
        },
        OptimizationItem {
            id: "appx_solitaire",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Microsoft Solitaire Collection",
            description: "Removes Microsoft Solitaire Collection Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes preinstalled game bloat",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "Microsoft.MicrosoftSolitaireCollection",
                package_family_name: "Microsoft.MicrosoftSolitaireCollection_8wekyb3d8bbwe",
                store_id: "9WZDNCRFHWD2",
                remove_provisioned: true,
            },
        },
        OptimizationItem {
            id: "appx_todos",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Microsoft To Do",
            description: "Removes Microsoft To Do Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes preinstalled To Do app",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "Microsoft.Todos",
                package_family_name: "Microsoft.Todos_8wekyb3d8bbwe",
                store_id: "9NBLGGH5R558",
                remove_provisioned: true,
            },
        },
        OptimizationItem {
            id: "appx_feedback_hub",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Windows Feedback Hub",
            description: "Removes Windows Feedback Hub Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes Feedback Hub consumer app",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "Microsoft.WindowsFeedbackHub",
                package_family_name: "Microsoft.WindowsFeedbackHub_8wekyb3d8bbwe",
                store_id: "9NBLGGH4R32N",
                remove_provisioned: true,
            },
        },
        OptimizationItem {
            id: "appx_power_automate",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Power Automate Desktop",
            description: "Removes Power Automate Desktop Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes unused Power Automate runtime",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "Microsoft.PowerAutomateDesktop",
                package_family_name: "Microsoft.PowerAutomateDesktop_8wekyb3d8bbwe",
                store_id: "9NFTCH6J7FHV",
                remove_provisioned: true,
            },
        },
        OptimizationItem {
            id: "appx_outlook_new",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Outlook for Windows (New)",
            description: "Removes the preinstalled WebView2 Outlook for Windows Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes web-wrapped Outlook app",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "Microsoft.OutlookForWindows",
                package_family_name: "Microsoft.OutlookForWindows_8wekyb3d8bbwe",
                store_id: "9NRX63209R7B",
                remove_provisioned: true,
            },
        },
        OptimizationItem {
            id: "appx_teams_consumer",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Microsoft Teams (Consumer)",
            description: "Removes preinstalled Microsoft Teams consumer chat Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes consumer Teams chat app",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "MicrosoftTeams",
                package_family_name: "MicrosoftTeams_8wekyb3d8bbwe",
                store_id: "XP8BT8DW290MPQ",
                remove_provisioned: true,
            },
        },
        OptimizationItem {
            id: "appx_get_help_tips",
            category: OptimizationCategory::Tier1AppxDebloat,
            title: "Remove Microsoft Tips (Get Started)",
            description: "Removes preinstalled Microsoft Tips / Get Started Appx and provisioned package. Rollback restores online via Microsoft Store/WinGet.",
            impact: "Removes Windows Tips promotional app",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::AppxDebloat {
                package_name: "Microsoft.Getstarted",
                package_family_name: "Microsoft.Getstarted_8wekyb3d8bbwe",
                store_id: "9WZDNCRFHJ8P",
                remove_provisioned: true,
            },
        },
    ]
}

fn tier1_optional_feature_items() -> Vec<OptimizationItem> {
    vec![
        OptimizationItem {
            id: "feature_wsl2",
            category: OptimizationCategory::Tier1OptionalFeatures,
            title: "Enable Windows Subsystem for Linux (WSL2)",
            description: "Enables Microsoft-Windows-Subsystem-Linux and VirtualMachinePlatform via DISM (/NoRestart). Available on Windows 11 Home, Pro, Enterprise, and Education.",
            impact: "Enables Linux kernel & containers (reboot required)",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::OptionalFeature {
                feature_names: &[
                    "Microsoft-Windows-Subsystem-Linux",
                    "VirtualMachinePlatform",
                ],
                desired_enabled: true,
            },
        },
        OptimizationItem {
            id: "feature_windows_sandbox",
            category: OptimizationCategory::Tier1OptionalFeatures,
            title: "Enable Windows Sandbox",
            description: "Enables Containers-DisposableClientVM via DISM (/NoRestart) for disposable isolated desktop sessions (requires Windows 11 Pro/Enterprise/Education).",
            impact: "Lightweight disposable VM (reboot required)",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::OptionalFeature {
                feature_names: &["Containers-DisposableClientVM"],
                desired_enabled: true,
            },
        },
        OptimizationItem {
            id: "feature_hyper_v",
            category: OptimizationCategory::Tier1OptionalFeatures,
            title: "Enable Hyper-V Platform & Tools",
            description: "Enables Microsoft-Hyper-V-All via DISM (/NoRestart) for native Type-1 virtualization (requires Windows 11 Pro/Enterprise/Education).",
            impact: "Full Hyper-V virtualization (reboot required)",
            safety: OptimizationSafety::OptIn,
            legacy_tweak: None,
            action: OptimizationAction::OptionalFeature {
                feature_names: &["Microsoft-Hyper-V-All"],
                desired_enabled: true,
            },
        },
    ]
}

fn chrome_policies() -> Vec<RegistryPolicyEntry> {
    vec![
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "AIModeSettings",
            1,
            "Disable Chrome AI Mode in Search",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "GeminiSettings",
            1,
            "Disable Chrome Gemini integration",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "GenAILocalFoundationalModelSettings",
            1,
            "Disable local on-device GenAI foundational model downloads in Chrome",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "HelpMeWriteSettings",
            2,
            "Disable Chrome Help Me Write",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "HelpMeReadSettings",
            2,
            "Disable Chrome Help Me Read",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "HistorySearchSettings",
            2,
            "Disable Chrome AI History Search",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "TabCompareSettings",
            2,
            "Disable Chrome AI Tab Compare",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "DevToolsGenAiSettings",
            2,
            "Disable Chrome DevTools GenAI features",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "CreateThemesSettings",
            2,
            "Disable Chrome AI Create Themes",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "SearchContentSharingSettings",
            1,
            "Disable Chrome Search content sharing",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "ShoppingListEnabled",
            0,
            "Disable Chrome Shopping List",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "PromotionsEnabled",
            0,
            "Disable Chrome promotional popups and tips",
        ),
        dword_policy(
            RegHive::Hklm,
            CHROME_POLICY_PATH,
            "DefaultBrowserSettingEnabled",
            0,
            "Disable Chrome default-browser prompt",
        ),
    ]
}

fn edge_policies() -> Vec<RegistryPolicyEntry> {
    vec![
        dword_policy(
            RegHive::Hklm,
            EDGE_POLICY_PATH,
            "HideFirstRunExperience",
            1,
            "Hide Microsoft Edge first-run experience",
        ),
        dword_policy(
            RegHive::Hklm,
            EDGE_POLICY_PATH,
            "HubsSidebarEnabled",
            0,
            "Disable Microsoft Edge Sidebar / Copilot hub",
        ),
        dword_policy(
            RegHive::Hklm,
            EDGE_POLICY_PATH,
            "ShoppingAssistantEnabled",
            0,
            "Disable Microsoft Edge Shopping Assistant",
        ),
        dword_policy(
            RegHive::Hklm,
            EDGE_POLICY_PATH,
            "ShowPDFDefaultRecommendationsEnabled",
            0,
            "Disable Microsoft Edge PDF default recommendations",
        ),
        dword_policy(
            RegHive::Hklm,
            EDGE_POLICY_PATH,
            "ShowRecommendationsEnabled",
            0,
            "Disable Microsoft Edge recommendations",
        ),
        dword_policy(
            RegHive::Hklm,
            EDGE_POLICY_PATH,
            "SpotlightExperiencesAndRecommendationsEnabled",
            0,
            "Disable Microsoft Edge Spotlight experiences and recommendations",
        ),
        dword_policy(
            RegHive::Hklm,
            EDGE_POLICY_PATH,
            "EdgeCollectionsEnabled",
            0,
            "Disable Microsoft Edge Collections",
        ),
        dword_policy(
            RegHive::Hklm,
            EDGE_POLICY_PATH,
            "DefaultBrowserSettingEnabled",
            0,
            "Disable Microsoft Edge default-browser prompt",
        ),
    ]
}

fn brave_policies() -> Vec<RegistryPolicyEntry> {
    vec![
        dword_policy(
            RegHive::Hklm,
            BRAVE_POLICY_PATH,
            "BraveRewardsDisabled",
            1,
            "Disable Brave Rewards",
        ),
        dword_policy(
            RegHive::Hklm,
            BRAVE_POLICY_PATH,
            "BraveWalletDisabled",
            1,
            "Disable Brave Wallet",
        ),
        dword_policy(
            RegHive::Hklm,
            BRAVE_POLICY_PATH,
            "BraveVPNDisabled",
            1,
            "Disable Brave VPN",
        ),
        dword_policy(
            RegHive::Hklm,
            BRAVE_POLICY_PATH,
            "BraveAIChatEnabled",
            0,
            "Disable Brave Leo AI Chat",
        ),
        dword_policy(
            RegHive::Hklm,
            BRAVE_POLICY_PATH,
            "PromotionsEnabled",
            0,
            "Disable Brave promotions",
        ),
        dword_policy(
            RegHive::Hklm,
            BRAVE_POLICY_PATH,
            "DefaultBrowserSettingEnabled",
            0,
            "Disable Brave default-browser prompt",
        ),
    ]
}

fn firefox_policies() -> Vec<RegistryPolicyEntry> {
    const FIREFOX_HOME_PATH: &str = r"SOFTWARE\Policies\Mozilla\Firefox\FirefoxHome";
    vec![
        dword_policy(
            RegHive::Hklm,
            FIREFOX_POLICY_PATH,
            "DisableTelemetry",
            1,
            "Disable Mozilla Firefox telemetry",
        ),
        dword_policy(
            RegHive::Hklm,
            FIREFOX_POLICY_PATH,
            "DisablePocket",
            1,
            "Disable Firefox Pocket integration",
        ),
        dword_policy(
            RegHive::Hklm,
            FIREFOX_POLICY_PATH,
            "DisableFirefoxStudies",
            1,
            "Disable Firefox Normandy studies",
        ),
        dword_policy(
            RegHive::Hklm,
            FIREFOX_POLICY_PATH,
            "DontCheckDefaultBrowser",
            1,
            "Disable Firefox default-browser prompt",
        ),
        string_policy(
            RegHive::Hklm,
            FIREFOX_POLICY_PATH,
            "OverrideFirstRunPage",
            "",
            "Skip Firefox first-run promotional page",
        ),
        dword_policy(
            RegHive::Hklm,
            FIREFOX_HOME_PATH,
            "Pocket",
            0,
            "Hide Pocket stories on Firefox Home",
        ),
        dword_policy(
            RegHive::Hklm,
            FIREFOX_HOME_PATH,
            "Snippets",
            0,
            "Hide promotional snippets on Firefox Home",
        ),
        dword_policy(
            RegHive::Hklm,
            FIREFOX_HOME_PATH,
            "SponsoredTopSites",
            0,
            "Hide sponsored top sites on Firefox Home",
        ),
        dword_policy(
            RegHive::Hklm,
            FIREFOX_HOME_PATH,
            "SponsoredPocket",
            0,
            "Hide sponsored Pocket recommendations on Firefox Home",
        ),
    ]
}

fn win11_debloat_policies() -> Vec<RegistryPolicyEntry> {
    vec![
        dword_policy(
            RegHive::Hklm,
            r"SOFTWARE\Policies\Microsoft\Dsh",
            "AllowNewsAndInterests",
            0,
            "Disable Windows 11 Widgets / News and Interests",
        ),
        dword_policy(
            RegHive::Hkcu,
            r"Software\Policies\Microsoft\Windows\WindowsCopilot",
            "TurnOffWindowsCopilot",
            1,
            "Turn off Windows Copilot via official policy",
        ),
        dword_policy(
            RegHive::Hklm,
            r"SOFTWARE\Policies\Microsoft\Windows\CloudContent",
            "DisableWindowsConsumerFeatures",
            1,
            "Disable Windows consumer promotional app suggestions",
        ),
        dword_policy(
            RegHive::Hklm,
            r"SOFTWARE\Policies\Microsoft\Windows\CloudContent",
            "DisableSoftLanding",
            1,
            "Disable Windows tips and soft-landing notifications",
        ),
        dword_policy(
            RegHive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SubscribedContent-338388Enabled",
            0,
            "Disable Start menu app suggestions",
        ),
        dword_policy(
            RegHive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SubscribedContent-338389Enabled",
            0,
            "Disable Windows tips and suggestions in Start",
        ),
        dword_policy(
            RegHive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
            "SystemPaneSuggestionsEnabled",
            0,
            "Disable Start menu system pane suggestions",
        ),
        dword_policy(
            RegHive::Hklm,
            r"SOFTWARE\Policies\Microsoft\Windows\DataCollection",
            "AllowTelemetry",
            1,
            "Set diagnostic telemetry to Basic/Required (preserves Windows Update)",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn chrome_policies_include_required_just_the_browser_keys() {
        let entries = policies_for_tweak(TweakId::JustTheBrowserChrome);
        assert_eq!(entries.len(), 13);

        let expected = [
            ("AIModeSettings", 1),
            ("GeminiSettings", 1),
            ("GenAILocalFoundationalModelSettings", 1),
            ("HelpMeWriteSettings", 2),
            ("HelpMeReadSettings", 2),
            ("HistorySearchSettings", 2),
            ("TabCompareSettings", 2),
            ("DevToolsGenAiSettings", 2),
            ("CreateThemesSettings", 2),
            ("SearchContentSharingSettings", 1),
            ("ShoppingListEnabled", 0),
            ("PromotionsEnabled", 0),
            ("DefaultBrowserSettingEnabled", 0),
        ];

        for (name, val) in expected {
            let found = entries
                .iter()
                .find(|e| e.key.name == name)
                .unwrap_or_else(|| panic!("missing Chrome policy {name}"));
            assert_eq!(found.key.hive, RegHive::Hklm);
            assert_eq!(found.key.path, CHROME_POLICY_PATH);
            assert_eq!(found.desired, RegValue::Dword(val));
        }
    }

    #[test]
    fn edge_and_brave_policies_match_spec() {
        let edge = policies_for_tweak(TweakId::JustTheBrowserEdge);
        assert_eq!(edge.len(), 8);
        assert!(
            edge.iter()
                .all(|e| e.key.hive == RegHive::Hklm && e.key.path == EDGE_POLICY_PATH)
        );

        let brave = policies_for_tweak(TweakId::JustTheBrowserBrave);
        assert_eq!(brave.len(), 6);
        assert!(
            brave
                .iter()
                .all(|e| e.key.hive == RegHive::Hklm && e.key.path == BRAVE_POLICY_PATH)
        );
    }

    #[test]
    fn granular_optimizations_are_unique_complete_and_cover_all_categories() {
        let all = all_optimizations();
        assert_eq!(all.len(), 71);

        let mut ids = HashSet::new();
        for item in all {
            assert!(!item.id.is_empty(), "empty optimization ID");
            assert!(
                ids.insert(item.id),
                "duplicate optimization ID '{}'",
                item.id
            );
            assert!(!item.title.trim().is_empty());
            assert!(!item.description.trim().is_empty());
            assert!(!item.impact.trim().is_empty());
            assert_eq!(find_optimization(item.id).as_ref(), Some(item));

            match &item.action {
                OptimizationAction::Registry(entries) => {
                    assert!(
                        !entries.is_empty(),
                        "registry optimization '{}' must have at least 1 entry",
                        item.id
                    );
                }
                OptimizationAction::ScheduledTask { task_path, .. } => {
                    assert!(
                        task_path.starts_with('\\'),
                        "scheduled task '{}' must use rooted path",
                        item.id
                    );
                }
                OptimizationAction::AppxDebloat {
                    package_name,
                    package_family_name,
                    store_id,
                    ..
                } => {
                    assert!(!package_name.trim().is_empty());
                    assert!(!package_family_name.trim().is_empty());
                    assert!(!store_id.trim().is_empty());
                    assert_eq!(item.tier(), OptimizationTier::Tier1);
                    assert_eq!(item.safety, OptimizationSafety::OptIn);
                }
                OptimizationAction::OptionalFeature { feature_names, .. } => {
                    assert!(!feature_names.is_empty());
                    assert_eq!(item.tier(), OptimizationTier::Tier1);
                    assert_eq!(item.safety, OptimizationSafety::OptIn);
                }
                OptimizationAction::WufbSecurityOnly {
                    defer_feature_days,
                    defer_quality_days,
                } => {
                    assert!(*defer_feature_days > 0);
                    assert!(*defer_quality_days > 0);
                    assert_eq!(item.tier(), OptimizationTier::Tier0);
                }
                OptimizationAction::Service { .. } => {}
            }
        }

        for category in OptimizationCategory::ALL {
            assert!(
                !optimizations_by_category(*category).is_empty(),
                "category {:?} has no optimizations",
                category
            );
        }

        // Legacy Win11Debloat expansion preserves exact 8 registry entries.
        let legacy_debloat_ids = optimization_ids_for_tweak(TweakId::Win11Debloat);
        assert_eq!(legacy_debloat_ids.len(), 4);
        let expanded_entries: Vec<RegistryPolicyEntry> = legacy_debloat_ids
            .iter()
            .filter_map(|id| find_optimization(id))
            .flat_map(|item| match item.action {
                OptimizationAction::Registry(entries) => entries,
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(
            expanded_entries.len(),
            policies_for_tweak(TweakId::Win11Debloat).len()
        );

        // Default safe IDs are strictly Tier 0 only and never include app-gated services or Tier 1.
        let safe_ids = default_safe_optimization_ids();
        assert!(!safe_ids.is_empty());
        assert!(!safe_ids.contains(&"svc_wsearch_disable"));
        assert!(safe_ids.contains(&"browser_firefox_jtb"));
        assert!(safe_ids.contains(&"svc_diagtrack_disable"));
        assert!(safe_ids.contains(&"task_compat_appraiser"));
        assert!(!safe_ids.contains(&"wu_security_only_wufb"));
        for id in &safe_ids {
            let item = find_optimization(id).expect("safe id must exist");
            assert_eq!(
                item.tier(),
                OptimizationTier::Tier0,
                "default_safe_optimization_ids must NEVER include Tier 1 item '{id}'"
            );
        }
    }

    #[test]
    fn policies_and_optimizations_never_touch_security_or_disable_windows_update() {
        let always_forbidden_fragments = [
            "defender",
            "smartscreen",
            "firewall",
            "userchoice",
            "explorer.exe",
            "disableappupdate",
            "noautoupdate",
            "disablewindowsupdateaccess",
            "auoptions",
        ];

        let check_entry = |origin: &str, entry: &RegistryPolicyEntry| {
            let path_lower = entry.key.path.to_ascii_lowercase();
            let name_lower = entry.key.name.to_ascii_lowercase();
            for forbidden in always_forbidden_fragments {
                assert!(
                    !path_lower.contains(forbidden) && !name_lower.contains(forbidden),
                    "{origin} policy {:?} illegally touches forbidden area '{forbidden}'",
                    entry.key
                );
            }
            if path_lower.contains("windowsupdate") || path_lower.contains("windows update") {
                assert!(
                    is_allowed_wufb_entry(entry),
                    "{origin} policy {:?} under WindowsUpdate is outside the explicit WUfB deferral allowlist",
                    entry.key
                );
            }
        };

        let all_tweaks = [
            TweakId::Win11Debloat,
            TweakId::JustTheBrowserChrome,
            TweakId::JustTheBrowserEdge,
            TweakId::JustTheBrowserBrave,
            TweakId::WSearchDisable,
            TweakId::IfeoTaskmgr,
        ];

        for tweak in all_tweaks {
            for entry in policies_for_tweak(tweak) {
                check_entry("legacy tweak", &entry);
            }
        }

        let forbidden_services = ["windefend", "mpssvc", "wuauserv", "securityhealthservice"];
        for item in all_optimizations() {
            match &item.action {
                OptimizationAction::Registry(entries) => {
                    for entry in entries {
                        check_entry(item.id, entry);
                    }
                }
                OptimizationAction::WufbSecurityOnly {
                    defer_feature_days,
                    defer_quality_days,
                } => {
                    for entry in
                        wufb_security_only_entries("25H2", *defer_feature_days, *defer_quality_days)
                    {
                        check_entry(item.id, &entry);
                    }
                }
                OptimizationAction::Service { service_name, .. } => {
                    let svc_lower = service_name.to_ascii_lowercase();
                    assert!(
                        !forbidden_services.contains(&svc_lower.as_str()),
                        "optimization '{}' illegally targets protected service '{service_name}'",
                        item.id
                    );
                }
                OptimizationAction::ScheduledTask { .. }
                | OptimizationAction::AppxDebloat { .. }
                | OptimizationAction::OptionalFeature { .. } => {}
            }
        }
    }

    #[test]
    fn wufb_allowlist_and_security_only_entries_match_contract() {
        let entries = wufb_security_only_entries("25H2", 365, 4);
        assert_eq!(entries.len(), 7);
        assert!(entries.iter().all(is_allowed_wufb_entry));

        let find = |name: &str| {
            entries
                .iter()
                .find(|e| e.key.name == name)
                .unwrap_or_else(|| panic!("missing WUfB key {name}"))
        };
        assert_eq!(
            find("ProductVersion").desired,
            RegValue::String("Windows 11".to_owned())
        );
        assert_eq!(find("TargetReleaseVersion").desired, RegValue::Dword(1));
        assert_eq!(
            find("TargetReleaseVersionInfo").desired,
            RegValue::String("25H2".to_owned())
        );
        assert_eq!(find("DeferFeatureUpdates").desired, RegValue::Dword(1));
        assert_eq!(
            find("DeferFeatureUpdatesPeriodInDays").desired,
            RegValue::Dword(365)
        );
        assert_eq!(find("DeferQualityUpdates").desired, RegValue::Dword(1));
        assert_eq!(
            find("DeferQualityUpdatesPeriodInDays").desired,
            RegValue::Dword(4)
        );

        // Forbidden Windows Update disabling keys must ALWAYS be rejected by the allowlist.
        for bad_name in ["NoAutoUpdate", "DisableWindowsUpdateAccess", "AUOptions"] {
            let bad = dword_policy(
                RegHive::Hklm,
                WINDOWS_UPDATE_POLICY_PATH,
                bad_name,
                1,
                "bad",
            );
            assert!(!is_allowed_wufb_entry(&bad));
        }
        let bad_subkey = dword_policy(
            RegHive::Hklm,
            r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
            "NoAutoUpdate",
            1,
            "bad",
        );
        assert!(!is_allowed_wufb_entry(&bad_subkey));
    }
}
