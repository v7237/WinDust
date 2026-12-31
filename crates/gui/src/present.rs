use windust_catalog::{AppEntry, CatalogTrustState, Tier};
use windust_core::{
    AppPresetId, CheckSeverity, DriftGuardStatus, DriftItem, Lang, LiveItemState, PlanStep,
    ResolvedProvider, SessionKind, SessionStatus, UpgradeStatus, i18n,
};
use windust_winops::{
    DnsPreset, DriftGuardTrigger, InstallProbe, OptimizationAction, OptimizationItem,
    OptimizationSafety, OptimizationTier, PowerSchemePreset, RegHive, RegValue, ServiceStartType,
    WINDOWS_UPDATE_POLICY_PATH,
};

use crate::theme::Tone;
use crate::worker::SystemSnapshot;

/// Formats the compact single-line system telemetry string for the top console masthead.
#[must_use]
pub fn format_system_telemetry_bar(system: &SystemSnapshot, trust: &CatalogTrustState) -> String {
    let edition = system
        .windows_edition
        .as_ref()
        .map(|e| e.display_label().replace("Windows 11 ", "W11 "))
        .unwrap_or_else(|| "W11".to_owned());
    let build = match (
        system.windows_display_version.as_deref(),
        system.windows_build,
    ) {
        (Some(ver), Some(b)) if !ver.is_empty() => format!("{ver}.{b}"),
        (_, Some(b)) => b.to_string(),
        _ => "--".to_owned(),
    };
    let priv_val = match system.elevated {
        Some(true) => "ADMIN",
        Some(false) => "USER",
        None => "--",
    };
    let winget_val = if system.winget_available { "OK" } else { "OFF" };
    let cat_val = match trust {
        CatalogTrustState::Embedded => "EMBEDDED".to_owned(),
        CatalogTrustState::SignedCache { key_id, .. } => format!("SIGNED({key_id})"),
    };
    format!("OS: {edition} {build} | PRIV: {priv_val} | WINGET: {winget_val} | CAT: {cat_val}")
}

/// Inline helper for GUI-specific bilingual strings paired with `windust_core::i18n`.
#[must_use]
pub const fn tr(lang: Lang, en: &'static str, es: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::Es => es,
    }
}

/// Concise label for optional Power Scheme presets in `Optimizations`.
#[must_use]
pub const fn format_power_scheme(scheme: Option<PowerSchemePreset>, lang: Lang) -> &'static str {
    match scheme {
        None => i18n::strings(lang).power_none,
        Some(preset) => i18n::power_scheme_label(preset, lang),
    }
}

/// Concise label for optional DNS presets in `Optimizations`.
#[must_use]
pub const fn format_dns_preset(preset: Option<DnsPreset>, lang: Lang) -> &'static str {
    match preset {
        None => i18n::strings(lang).dns_none,
        Some(p) => i18n::dns_preset_label(p, lang),
    }
}

/// Builds a concise, emoji-free hover tooltip explaining what an optimization changes and its reversibility.
#[allow(dead_code)]
#[must_use]
pub fn format_optimization_tooltip(item: &OptimizationItem, lang: Lang) -> String {
    let scope = match &item.action {
        OptimizationAction::Registry(entries) => match lang {
            Lang::En => format!(
                "Modifies {} Windows Registry policy value(s).",
                entries.len()
            ),
            Lang::Es => format!(
                "Modifica {} valor(es) de politica en el Registro de Windows.",
                entries.len()
            ),
        },
        OptimizationAction::Service { service_name, .. } => match lang {
            Lang::En => format!("Configures Windows service '{service_name}' via SCM."),
            Lang::Es => format!("Configura el servicio de Windows '{service_name}' via SCM."),
        },
        OptimizationAction::ScheduledTask { task_path, .. } => match lang {
            Lang::En => format!("Disables scheduled task '{task_path}' without deleting it."),
            Lang::Es => format!("Deshabilita la tarea programada '{task_path}' sin eliminarla."),
        },
        OptimizationAction::WufbSecurityOnly {
            defer_feature_days,
            defer_quality_days,
        } => match lang {
            Lang::En => format!(
                "Applies WUfB deferral policy (feature: {defer_feature_days}d, quality: {defer_quality_days}d). Security updates remain enabled."
            ),
            Lang::Es => format!(
                "Aplica politicas de diferimiento WUfB (funciones: {defer_feature_days}d, calidad: {defer_quality_days}d). Las actualizaciones de seguridad siguen activas."
            ),
        },
        OptimizationAction::AppxDebloat {
            package_name,
            store_id,
            ..
        } => match lang {
            Lang::En => format!("Removes Appx package '{package_name}' (StoreId: {store_id})."),
            Lang::Es => format!("Elimina el paquete Appx '{package_name}' (StoreId: {store_id})."),
        },
        OptimizationAction::OptionalFeature { feature_names, .. } => match lang {
            Lang::En => format!(
                "Configures DISM Optional Feature(s): {}.",
                feature_names.join(", ")
            ),
            Lang::Es => format!(
                "Configura funcion(es) opcional(es) via DISM: {}.",
                feature_names.join(", ")
            ),
        },
    };

    let reversibility = match &item.action {
        OptimizationAction::AppxDebloat { .. } => tr(
            lang,
            "Reversibility (Tier 1): restores online via Microsoft Store / WinGet using saved StoreId.",
            "Reversibilidad (Tier 1): se restaura en linea via Microsoft Store / WinGet con el StoreId guardado.",
        ),
        OptimizationAction::OptionalFeature { .. } => tr(
            lang,
            "Reversibility (Tier 1): reversible via Rollback (DISM); a Windows reboot may be required.",
            "Reversibilidad (Tier 1): reversible via Rollback (DISM); puede requerir reiniciar Windows.",
        ),
        _ => tr(
            lang,
            "Reversibility (Tier 0): 100% offline reversible via WAL journal Rollback.",
            "Reversibilidad (Tier 0): 100% reversible sin conexion mediante el diario WAL en Rollback.",
        ),
    };

    let (changes_lbl, impact_lbl) = match lang {
        Lang::En => ("Changes", "Impact"),
        Lang::Es => ("Cambios", "Impacto"),
    };

    format!(
        "{}\n{changes_lbl}: {scope}\n{impact_lbl}: {}\n{reversibility}",
        item.description, item.impact
    )
}

/// Short localized description for curated cohesion presets.
#[must_use]
pub const fn format_app_preset_desc(preset: AppPresetId, lang: Lang) -> &'static str {
    i18n::preset_description(preset, lang)
}

/// Short localized title for curated cohesion presets.
#[must_use]
pub const fn format_app_preset_title(preset: AppPresetId, lang: Lang) -> &'static str {
    i18n::preset_title(preset, lang)
}

/// Localized live-state badge tuple `(label, tone)`.
#[must_use]
pub const fn format_live_state_for(state: LiveItemState, lang: Lang) -> (&'static str, Tone) {
    let tone = match state {
        LiveItemState::WindowsDefault => Tone::Neutral,
        LiveItemState::WinDustApplied => Tone::Ok,
        LiveItemState::UserCustom => Tone::Warn,
        LiveItemState::Drifted => Tone::Error,
    };
    (i18n::live_state_label(state, lang), tone)
}

#[must_use]
pub const fn format_safety(safety: OptimizationSafety) -> (&'static str, Tone) {
    match safety {
        OptimizationSafety::Safe => ("SAFE", Tone::Ok),
        OptimizationSafety::OptIn => ("OPT-IN", Tone::Warn),
    }
}

#[must_use]
pub const fn format_optimization_tier(tier: OptimizationTier) -> (&'static str, Tone) {
    match tier {
        OptimizationTier::Tier0 => ("TIER 0", Tone::Ok),
        OptimizationTier::Tier1 => ("TIER 1", Tone::Warn),
    }
}

#[must_use]
pub const fn format_upgrade_status(status: &UpgradeStatus) -> (&'static str, Tone) {
    match status {
        UpgradeStatus::UpToDate => ("UP TO DATE", Tone::Ok),
        UpgradeStatus::Upgraded => ("UPGRADED", Tone::Accent),
        UpgradeStatus::WouldUpgrade => ("WOULD UPGRADE", Tone::Warn),
        UpgradeStatus::SkippedPreexisting => ("PREEXISTING", Tone::Neutral),
        UpgradeStatus::Failed(_) => ("FAILED", Tone::Error),
    }
}

#[must_use]
pub const fn format_drift_guard_trigger(trigger: DriftGuardTrigger) -> &'static str {
    match trigger {
        DriftGuardTrigger::Logon => "Logon",
        DriftGuardTrigger::WindowsUpdate => "Windows Update",
        DriftGuardTrigger::Both => "Both",
    }
}

#[must_use]
pub const fn format_drift_guard_status(status: Option<&DriftGuardStatus>) -> (&'static str, Tone) {
    match status {
        Some(s) if s.enabled && s.auto_fix => ("Active (Auto-Fix Opt-In)", Tone::Warn),
        Some(s) if s.enabled => ("Active (Notify-Only)", Tone::Ok),
        Some(_) => ("Inactive", Tone::Neutral),
        None => ("Unknown", Tone::Neutral),
    }
}

/// Returns `true` if `opt_id` requires Windows 11 Pro, Enterprise, or Education (gated on Home).
/// Note: `feature_wsl2` is intentionally NOT gated and remains selectable on Windows 11 Home.
#[must_use]
pub fn is_home_gated_optimization(opt_id: &str) -> bool {
    matches!(
        opt_id,
        "wu_security_only_wufb" | "feature_windows_sandbox" | "feature_hyper_v"
    )
}

#[must_use]
pub const fn format_live_state(state: LiveItemState) -> (&'static str, Tone) {
    match state {
        LiveItemState::WindowsDefault => ("DEFAULT", Tone::Neutral),
        LiveItemState::WinDustApplied => ("WINDUST", Tone::Ok),
        LiveItemState::UserCustom => ("CUSTOM", Tone::Warn),
        LiveItemState::Drifted => ("DRIFTED", Tone::Error),
    }
}

#[must_use]
pub fn format_catalog_trust(trust: &CatalogTrustState) -> (String, Tone) {
    match trust {
        CatalogTrustState::Embedded => ("Catalog: Embedded".to_owned(), Tone::Neutral),
        CatalogTrustState::SignedCache { key_id, .. } => {
            (format!("Catalog: Signed ({key_id})"), Tone::Ok)
        }
    }
}

#[must_use]
pub const fn format_tier(tier: Tier) -> (&'static str, Tone) {
    match tier {
        Tier::Stable => ("STABLE", Tone::Ok),
        Tier::Experimental => ("RUST-EDGE", Tone::Warn),
    }
}

#[allow(dead_code)]
#[must_use]
pub const fn format_app_sources(app: &AppEntry) -> &'static str {
    match (&app.winget, &app.github_release) {
        (Some(_), Some(_)) => "WinGet / GitHub SHA-256",
        (Some(_), None) => "WinGet",
        (None, Some(_)) => "GitHub SHA-256",
        (None, None) => "Unconfigured",
    }
}

#[must_use]
pub fn format_stars(stars: u32) -> String {
    if stars >= 100_000 {
        format!("{:.0}k", f64::from(stars) / 1_000.0)
    } else if stars >= 1_000 {
        format!("{:.1}k", f64::from(stars) / 1_000.0)
    } else {
        stars.to_string()
    }
}

#[allow(dead_code)]
#[must_use]
pub fn format_rank_badge(rank: u8) -> (String, Tone) {
    if rank <= 1 {
        ("#1 TOP PICK".to_owned(), Tone::Accent)
    } else {
        (format!("#{rank}"), Tone::Neutral)
    }
}

#[allow(dead_code)]
#[must_use]
pub fn format_preset_title(profile_id: &str) -> &'static str {
    match profile_id {
        "safe-debloat" => "Safe Debloat",
        "stable" => "Balanced",
        "performance" => "Performance",
        "rust-edge" => "Rust-Edge",
        _ => "Preset",
    }
}

#[must_use]
pub const fn format_probe(probe: Option<&InstallProbe>) -> (&'static str, Tone) {
    match probe {
        Some(InstallProbe::ManagedByWinDust { .. }) => ("Managed", Tone::Ok),
        Some(InstallProbe::Preexisting { .. }) => ("Preexisting", Tone::Warn),
        Some(InstallProbe::NotInstalled) => ("Not installed", Tone::Neutral),
        None => ("Unprobed", Tone::Neutral),
    }
}

#[must_use]
pub const fn format_severity(severity: CheckSeverity) -> (&'static str, Tone) {
    match severity {
        CheckSeverity::Ok => ("OK", Tone::Ok),
        CheckSeverity::Warn => ("WARN", Tone::Warn),
        CheckSeverity::Blocking => ("BLOCK", Tone::Error),
    }
}

#[must_use]
pub const fn format_session_kind(kind: SessionKind) -> (&'static str, Tone) {
    match kind {
        SessionKind::Apply => ("APPLY", Tone::Accent),
        SessionKind::Repair => ("REPAIR", Tone::Warn),
    }
}

#[must_use]
pub const fn format_session_status(status: SessionStatus) -> (&'static str, Tone) {
    match status {
        SessionStatus::Applied => ("APPLIED", Tone::Ok),
        SessionStatus::RolledBack => ("ROLLED BACK", Tone::Neutral),
        SessionStatus::PartialFailed => ("PARTIAL FAILED", Tone::Error),
        SessionStatus::InProgress => ("IN PROGRESS", Tone::Warn),
    }
}

#[must_use]
pub const fn format_provider(provider: ResolvedProvider) -> &'static str {
    match provider {
        ResolvedProvider::WinGet => "WinGet",
        ResolvedProvider::GitHubRelease => "GitHub SHA-256",
    }
}

#[must_use]
pub const fn format_hive(hive: RegHive) -> &'static str {
    match hive {
        RegHive::Hklm => "HKLM",
        RegHive::Hkcu => "HKCU",
    }
}

#[must_use]
pub fn format_reg_value(val: Option<&RegValue>) -> String {
    match val {
        None => "<absent>".to_owned(),
        Some(RegValue::Dword(v)) => format!("REG_DWORD({v})"),
        Some(RegValue::String(s)) => format!("REG_SZ(\"{s}\")"),
        Some(RegValue::ExpandString(s)) => format!("REG_EXPAND_SZ(\"{s}\")"),
    }
}

#[must_use]
pub fn format_service_start(start: ServiceStartType) -> String {
    match start {
        ServiceStartType::Automatic => "Automatic".to_owned(),
        ServiceStartType::Manual => "Manual".to_owned(),
        ServiceStartType::Disabled => "Disabled".to_owned(),
        ServiceStartType::Boot => "Boot".to_owned(),
        ServiceStartType::System => "System".to_owned(),
        ServiceStartType::Unknown(code) => format!("Unknown({code})"),
    }
}

/// Formats the exact registry keys or service changes performed by an `OptimizationItem`.
#[must_use]
pub fn describe_optimization_details(item: &OptimizationItem) -> Vec<String> {
    match &item.action {
        OptimizationAction::Registry(entries) => entries
            .iter()
            .map(|entry| {
                format!(
                    "{}\\{}\\{} = {}",
                    format_hive(entry.key.hive),
                    entry.key.path,
                    entry.key.name,
                    format_reg_value(Some(&entry.desired))
                )
            })
            .collect(),
        OptimizationAction::Service {
            service_name,
            desired_start_type,
            desired_running,
            requires_app,
        } => {
            let mut lines = vec![format!(
                "SCM Service '{service_name}' -> start_type={}, running={}",
                format_service_start(*desired_start_type),
                if *desired_running { "yes" } else { "no" }
            )];
            if let Some(app_id) = requires_app {
                lines.push(format!(
                    "Safety guard: requires app '{app_id}' installed or in plan"
                ));
            }
            lines
        }
        OptimizationAction::ScheduledTask {
            task_path,
            desired_enabled,
        } => vec![
            format!(
                "Scheduled Task '{task_path}' -> enabled={}",
                if *desired_enabled { "true" } else { "false" }
            ),
            "Non-destructive: system task is never deleted; prior_enabled is saved in WAL."
                .to_owned(),
        ],
        OptimizationAction::WufbSecurityOnly {
            defer_feature_days,
            defer_quality_days,
        } => vec![
            format!(r#"HKLM\{WINDOWS_UPDATE_POLICY_PATH}\ProductVersion = REG_SZ("Windows 11")"#),
            format!(r#"HKLM\{WINDOWS_UPDATE_POLICY_PATH}\TargetReleaseVersion = REG_DWORD(1)"#),
            format!(
                r#"HKLM\{WINDOWS_UPDATE_POLICY_PATH}\TargetReleaseVersionInfo = <installed DisplayVersion>"#
            ),
            format!(
                r#"HKLM\{WINDOWS_UPDATE_POLICY_PATH}\DeferFeatureUpdatesPeriodInDays = REG_DWORD({defer_feature_days})"#
            ),
            format!(
                r#"HKLM\{WINDOWS_UPDATE_POLICY_PATH}\DeferQualityUpdatesPeriodInDays = REG_DWORD({defer_quality_days})"#
            ),
            "Security updates remain enabled; Windows Update is never disabled. Requires Windows 11 Pro/Enterprise/Education."
                .to_owned(),
        ],
        OptimizationAction::AppxDebloat {
            package_name,
            package_family_name,
            store_id,
            remove_provisioned,
        } => vec![
            format!("Package: {package_name}"),
            format!("PackageFamilyName: {package_family_name}"),
            format!("StoreId: {store_id}"),
            format!(
                "Remove provisioned package: {}",
                if *remove_provisioned { "yes" } else { "no" }
            ),
            format!(
                "Tier 1 rollback note: restores online via Microsoft Store / WinGet (store_id={store_id}); requires internet access."
            ),
        ],
        OptimizationAction::OptionalFeature {
            feature_names,
            desired_enabled,
        } => vec![
            format!(
                "DISM Optional Feature(s): {} -> {} (/NoRestart)",
                feature_names.join(", "),
                if *desired_enabled {
                    "Enabled"
                } else {
                    "Disabled"
                }
            ),
            "Tier 1 reboot note: a Windows restart may be required to finalize optional feature changes."
                .to_owned(),
        ],
    }
}

/// Logical grouping label for steps in `Plan & Apply`.
#[must_use]
pub const fn plan_step_group(step: &PlanStep) -> &'static str {
    match step {
        PlanStep::CreateRestorePoint { .. } => "RESTORE POINT",
        PlanStep::InstallApp { .. } => "APPLICATIONS",
        PlanStep::ApplyIfeo { .. } | PlanStep::ConfigureService { .. } => "SERVICES & INTEGRATIONS",
        PlanStep::ApplyOptimization { .. } => "SYSTEM OPTIMIZATIONS",
        PlanStep::ConfigureScheduledTask { .. } => "SCHEDULED TELEMETRY TASKS",
        PlanStep::SetPowerScheme { .. } | PlanStep::SetDns { .. } => "POWER & DNS",
        PlanStep::ApplyAppPreset { .. } => "APP COHESION PRESETS",
        PlanStep::RemoveAppxPackage { .. } => "TIER 1: APPX BLOATWARE REMOVAL",
        PlanStep::ConfigureOptionalFeature { .. } => "TIER 1: WINDOWS OPTIONAL FEATURES",
        PlanStep::ConfigureAutostart { .. } => "AUTOSTART",
    }
}

/// Concise plain-text description `(title, detail)` of an ordered `ExecutionPlan` step.
#[must_use]
pub fn describe_plan_step(step: &PlanStep) -> (String, String) {
    match step {
        PlanStep::CreateRestorePoint { description } => (
            "Create Restore Point (best-effort)".to_owned(),
            description.clone(),
        ),
        PlanStep::InstallApp {
            app_id,
            app_name,
            provider,
            fallback_from_winget,
            winget_only_unavailable,
        } => {
            let mut detail = format!("id={app_id} via {}", format_provider(*provider));
            if *fallback_from_winget {
                detail.push_str(" (fallback from WinGet)");
            } else if *winget_only_unavailable {
                detail.push_str(" (WinGet unavailable)");
            }
            (format!("Install {app_name}"), detail)
        }
        PlanStep::ApplyIfeo {
            app_id,
            target_exe,
            launcher_relative_path,
        } => (
            format!("Configure IFEO for {target_exe}"),
            format!("app={app_id}, launcher={launcher_relative_path}"),
        ),
        PlanStep::ConfigureService {
            optimization_id,
            title,
            service_name,
            desired_start_type,
            desired_running,
            ..
        } => (
            title.clone(),
            format!(
                "{optimization_id} | service={service_name}, start_type={}, running={}",
                format_service_start(*desired_start_type),
                if *desired_running { "yes" } else { "no" }
            ),
        ),
        PlanStep::ApplyOptimization {
            optimization_id,
            title,
            category,
            entries,
        } => (
            title.clone(),
            format!(
                "{} | {optimization_id} ({} registry value(s))",
                category.title(),
                entries.len()
            ),
        ),
        PlanStep::ConfigureScheduledTask {
            optimization_id,
            title,
            task_path,
            desired_enabled,
        } => (
            title.clone(),
            format!(
                "{optimization_id} | task={task_path}, enabled={}",
                if *desired_enabled { "true" } else { "false" }
            ),
        ),
        PlanStep::RemoveAppxPackage {
            optimization_id,
            title,
            package_family_name,
            store_id,
            remove_provisioned,
            ..
        } => (
            title.clone(),
            format!(
                "{optimization_id} | PFN={package_family_name} | StoreId={store_id} | provisioned={} (online Store/WinGet restore)",
                if *remove_provisioned { "yes" } else { "no" }
            ),
        ),
        PlanStep::ConfigureOptionalFeature {
            optimization_id,
            title,
            feature_names,
            desired_enabled,
        } => (
            title.clone(),
            format!(
                "{optimization_id} | features={} -> {} (reboot may be required)",
                feature_names.join(", "),
                if *desired_enabled {
                    "Enable"
                } else {
                    "Disable"
                }
            ),
        ),
        PlanStep::SetPowerScheme { preset } => (
            format!("Set Power Scheme: {}", preset.title()),
            format!(
                "power_scheme={} (GUID {}; reversible via WAL)",
                preset.as_str(),
                preset.guid()
            ),
        ),
        PlanStep::SetDns { preset } => {
            let servers = if preset.ipv4_servers().is_empty() {
                "DHCP automatic".to_owned()
            } else {
                preset.ipv4_servers().join(", ")
            };
            (
                format!("Configure DNS: {}", preset.title()),
                format!("dns={} ({servers}; reversible via WAL)", preset.as_str()),
            )
        }
        PlanStep::ApplyAppPreset {
            preset,
            config_path,
        } => (
            format!("Apply App Preset: {}", preset.title()),
            format!(
                "preset={} -> {} (backup saved before write)",
                preset.as_str(),
                config_path.display()
            ),
        ),
        PlanStep::ConfigureAutostart {
            app_id,
            run_value_name,
            relative_executable,
            ..
        } => (
            format!("Configure autostart for {app_id}"),
            format!("HKCU Run '{run_value_name}' -> {relative_executable}"),
        ),
    }
}

/// Structured presentation tuple `(kind_pill, title, expected, actual)` for a `DriftItem`.
#[must_use]
pub fn describe_drift_item(item: &DriftItem) -> (&'static str, String, String, String) {
    match item {
        DriftItem::RegistryPolicy {
            key,
            expected,
            actual,
            description,
            ..
        } => (
            "POLICY",
            format!(
                "{}\\{}\\{} ({description})",
                format_hive(key.hive),
                key.path,
                key.name
            ),
            format_reg_value(expected.as_ref()),
            format_reg_value(actual.as_ref()),
        ),
        DriftItem::Service {
            service,
            expected_start_type,
            expected_running,
            actual_start_type,
            actual_running,
            ..
        } => (
            "SERVICE",
            format!("Windows Service '{service}'"),
            format!(
                "{} / {}",
                format_service_start(*expected_start_type),
                if *expected_running {
                    "Running"
                } else {
                    "Stopped"
                }
            ),
            format!(
                "{} / {}",
                format_service_start(*actual_start_type),
                if *actual_running {
                    "Running"
                } else {
                    "Stopped"
                }
            ),
        ),
        DriftItem::Ifeo {
            target_exe,
            expected_debugger,
            actual_debugger,
            ..
        } => (
            "IFEO",
            format!("IFEO Debugger for {target_exe}"),
            expected_debugger.clone(),
            actual_debugger
                .clone()
                .unwrap_or_else(|| "<absent>".to_owned()),
        ),
        DriftItem::Autostart {
            name,
            expected_command,
            actual_command,
            ..
        } => (
            "AUTOSTART",
            format!("HKCU Run entry '{name}'"),
            expected_command.clone(),
            actual_command
                .clone()
                .unwrap_or_else(|| "<absent>".to_owned()),
        ),
        DriftItem::ManagedAppMissing {
            app_id, provider, ..
        } => (
            "APP",
            format!("Managed application '{app_id}' ({provider})"),
            "Installed".to_owned(),
            "Missing".to_owned(),
        ),
        DriftItem::ScheduledTask {
            task_path,
            expected_enabled,
            actual_enabled,
            ..
        } => (
            "TASK",
            format!("Scheduled Task '{task_path}'"),
            if *expected_enabled {
                "Enabled".to_owned()
            } else {
                "Disabled".to_owned()
            },
            if *actual_enabled {
                "Enabled".to_owned()
            } else {
                "Disabled".to_owned()
            },
        ),
        DriftItem::AppxPackage {
            package_name,
            package_family_name,
            store_id,
            ..
        } => (
            "APPX",
            format!("Appx Package '{package_name}' ({package_family_name}, StoreId={store_id})"),
            "Removed".to_owned(),
            "Installed".to_owned(),
        ),
        DriftItem::OptionalFeature {
            feature_name,
            expected_enabled,
            actual_enabled,
            ..
        } => (
            "FEATURE",
            format!("Windows Optional Feature '{feature_name}'"),
            if *expected_enabled {
                "Enabled".to_owned()
            } else {
                "Disabled".to_owned()
            },
            if *actual_enabled {
                "Enabled".to_owned()
            } else {
                "Disabled".to_owned()
            },
        ),
        DriftItem::PowerScheme {
            expected_guid,
            actual_guid,
            ..
        } => (
            "POWER",
            "Active Windows Power Scheme".to_owned(),
            expected_guid.clone(),
            actual_guid.clone(),
        ),
        DriftItem::Dns {
            interface_name,
            expected_preset,
            actual,
            ..
        } => (
            "DNS",
            format!("Interface '{interface_name}' DNS"),
            expected_preset.title().to_owned(),
            if actual.is_dhcp {
                "DHCP (Automatic)".to_owned()
            } else {
                actual.servers.join(", ")
            },
        ),
        DriftItem::AppPreset {
            app_id,
            config_path,
            missing,
            ..
        } => (
            "PRESET",
            format!("App Preset '{app_id}' ({})", config_path.display()),
            "Applied".to_owned(),
            if *missing {
                "Missing".to_owned()
            } else {
                "Modified".to_owned()
            },
        ),
    }
}

/// Returns true if a string contains any emoji or pictographic symbol outside clean UI typography.
#[cfg(test)]
#[must_use]
pub fn contains_emoji(s: &str) -> bool {
    s.chars().any(is_emoji_char)
}

#[cfg(test)]
#[must_use]
const fn is_emoji_char(c: char) -> bool {
    let cp = c as u32;
    matches!(
        cp,
        0x1F300..=0x1FAFF
            | 0x2600..=0x27BF
            | 0xFE0E..=0xFE0F
            | 0x200D
            | 0x2300..=0x23FF
            | 0x2B00..=0x2BFF
    )
}
