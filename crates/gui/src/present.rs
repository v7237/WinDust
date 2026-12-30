use windust_catalog::{AppEntry, CatalogTrustState, Tier};
use windust_core::{
    CheckSeverity, DriftItem, LiveItemState, PlanStep, ResolvedProvider, SessionKind, SessionStatus,
};
use windust_winops::{
    InstallProbe, OptimizationAction, OptimizationItem, OptimizationSafety, RegHive, RegValue,
    ServiceStartType,
};

use crate::theme::Tone;

#[must_use]
pub const fn format_safety(safety: OptimizationSafety) -> (&'static str, Tone) {
    match safety {
        OptimizationSafety::Safe => ("SAFE", Tone::Ok),
        OptimizationSafety::OptIn => ("OPT-IN", Tone::Warn),
    }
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

#[must_use]
pub fn format_rank_badge(rank: u8) -> (String, Tone) {
    if rank <= 1 {
        ("#1 TOP PICK".to_owned(), Tone::Accent)
    } else {
        (format!("#{rank}"), Tone::Neutral)
    }
}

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
