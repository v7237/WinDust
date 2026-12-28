use windust_catalog::TweakId;

use crate::traits::{RegHive, RegValue, RegistryKeySpec, RegistryPolicyEntry};

/// Registry path for Google Chrome enterprise policies (`Just the Browser`).
pub const CHROME_POLICY_PATH: &str = r"SOFTWARE\Policies\Google\Chrome";

/// Registry path for Microsoft Edge enterprise policies (`Just the Browser`).
pub const EDGE_POLICY_PATH: &str = r"SOFTWARE\Policies\Microsoft\Edge";

/// Registry path for Brave enterprise policies (`Just the Browser`).
pub const BRAVE_POLICY_PATH: &str = r"SOFTWARE\Policies\BraveSoftware\Brave";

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

/// Returns the deterministic, 100% reversible Registry policy entries for the given tweak.
///
/// Safety invariants:
/// - Only official Windows 11 / browser enterprise GPO policies are emitted.
/// - NEVER touches Windows Defender, SmartScreen, Windows Firewall, or Windows Update.
/// - Non-policy tweaks (`WSearchDisable`, `IfeoTaskmgr`) return an empty list.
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
    fn policies_never_touch_security_or_windows_update() {
        let forbidden_fragments = [
            "defender",
            "smartscreen",
            "firewall",
            "windowsupdate",
            "windows update",
            "userchoice",
            "explorer.exe",
        ];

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
                let path_lower = entry.key.path.to_ascii_lowercase();
                let name_lower = entry.key.name.to_ascii_lowercase();
                for forbidden in forbidden_fragments {
                    assert!(
                        !path_lower.contains(forbidden) && !name_lower.contains(forbidden),
                        "policy {:?} illegally touches forbidden area '{forbidden}'",
                        entry.key
                    );
                }
            }
        }
    }
}
