pub use crate::v04_contracts::Lang;

use crate::live_state::LiveItemState;
use crate::v04_contracts::AppPresetId;
use windust_winops::{DnsPreset, PowerSchemePreset};

/// Primary Windows LANGID for Spanish (`LANG_SPANISH = 0x0A`).
const WINDOWS_PRIMARY_LANG_SPANISH: u16 = 0x0A;

/// Strongly-typed, zero-allocation UI and CLI string table for WinDust (`Lang::En` / `Lang::Es`).
///
/// Invariant: Every string MUST be strictly emoji-free so both `windust` (CLI/TUI) and
/// `windust-gui` preserve clean typography and pass the zero-emoji audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiStrings {
    // Language metadata
    pub lang_code: &'static str,
    pub lang_name: &'static str,
    pub lang_switch_label: &'static str,

    // Navigation tabs (GUI / TUI)
    pub nav_optimizations: &'static str,
    pub nav_optimizations_subtitle: &'static str,
    pub nav_apps: &'static str,
    pub nav_apps_subtitle: &'static str,
    pub nav_plan_apply: &'static str,
    pub nav_plan_apply_subtitle: &'static str,
    pub nav_doctor: &'static str,
    pub nav_doctor_subtitle: &'static str,
    pub nav_rollback: &'static str,
    pub nav_rollback_subtitle: &'static str,
    pub nav_maintenance: &'static str,
    pub nav_maintenance_subtitle: &'static str,
    pub nav_unattend: &'static str,
    pub nav_unattend_subtitle: &'static str,

    // Common actions
    pub action_apply: &'static str,
    pub action_rollback: &'static str,
    pub action_dry_run: &'static str,
    pub action_refresh: &'static str,
    pub action_save: &'static str,
    pub action_cancel: &'static str,
    pub action_confirm: &'static str,
    pub action_close: &'static str,
    pub action_export: &'static str,
    pub action_export_ps1: &'static str,
    pub action_import: &'static str,
    pub action_sync_catalog: &'static str,
    pub action_repair: &'static str,
    pub action_upgrade_apps: &'static str,
    pub action_generate: &'static str,
    pub action_save_autounattend: &'static str,
    pub action_quick_search: &'static str,
    pub action_run: &'static str,

    // Live State badges & filter chips
    pub live_default: &'static str,
    pub live_windust: &'static str,
    pub live_custom: &'static str,
    pub live_drifted: &'static str,
    pub filter_all: &'static str,
    pub filter_safe: &'static str,
    pub filter_opt_in: &'static str,
    pub filter_drifted: &'static str,
    pub filter_custom: &'static str,
    pub filter_windust: &'static str,
    pub filter_all_tiers: &'static str,
    pub filter_stable: &'static str,
    pub filter_rust_edge: &'static str,

    // View & section headers
    pub header_optimizations: &'static str,
    pub header_tier1_section: &'static str,
    pub header_apps: &'static str,
    pub header_plan: &'static str,
    pub header_preflight: &'static str,
    pub header_doctor: &'static str,
    pub header_drift_guard: &'static str,
    pub header_rollback: &'static str,
    pub header_maintenance: &'static str,
    pub header_unattend: &'static str,
    pub header_power_dns_presets: &'static str,
    pub header_live_log: &'static str,
    pub header_status: &'static str,
    pub header_catalog_status: &'static str,
    pub header_catalog_sync: &'static str,
    pub header_upgrade: &'static str,

    // Power, DNS, and Cohesion Presets
    pub power_label: &'static str,
    pub power_none: &'static str,
    pub power_balanced: &'static str,
    pub power_high_performance: &'static str,
    pub power_ultimate_performance: &'static str,
    pub power_power_saver: &'static str,
    pub power_battery_hint: &'static str,
    pub dns_label: &'static str,
    pub dns_none: &'static str,
    pub dns_dhcp: &'static str,
    pub dns_admin_hint: &'static str,
    pub presets_label: &'static str,
    pub presets_backup_hint: &'static str,
    pub preset_sumatrapdf: &'static str,
    pub preset_mpv: &'static str,
    pub preset_everything: &'static str,
    pub preset_windows_terminal: &'static str,
    pub preset_nilesoft_shell: &'static str,
    pub preset_zed: &'static str,

    // Unattend Builder
    pub unattend_subtitle_note: &'static str,
    pub unattend_username: &'static str,
    pub unattend_computer_name: &'static str,
    pub unattend_ui_language: &'static str,
    pub unattend_input_locale: &'static str,
    pub unattend_time_zone: &'static str,
    pub unattend_bypass_hw: &'static str,
    pub unattend_source_label: &'static str,
    pub unattend_source_usb: &'static str,
    pub unattend_source_url: &'static str,
    pub unattend_source_none: &'static str,
    pub unattend_profile_label: &'static str,
    pub unattend_url_label: &'static str,
    pub unattend_sha256_label: &'static str,
    pub unattend_output_path: &'static str,
    pub unattend_preview_label: &'static str,
    pub unattend_validation_error: &'static str,
    pub unattend_generated_ok: &'static str,

    // CLI summaries & labels
    pub cli_plan_header: &'static str,
    pub cli_planned_steps: &'static str,
    pub cli_warnings: &'static str,
    pub cli_preflight_checks: &'static str,
    pub cli_none: &'static str,
    pub cli_yes: &'static str,
    pub cli_no: &'static str,
    pub cli_active_sessions: &'static str,
    pub cli_managed_apps: &'static str,
    pub cli_journal_history: &'static str,
    pub cli_live_state: &'static str,
    pub cli_doctor_clean: &'static str,
    pub cli_doctor_drift: &'static str,
    pub cli_doctor_fix_hint: &'static str,
    pub cli_doctor_already_clean: &'static str,
    pub cli_rollback_summary: &'static str,
    pub cli_rollback_cancelled: &'static str,
    pub cli_apply_cancelled: &'static str,
    pub cli_drift_guard_installed: &'static str,
    pub cli_drift_guard_removed: &'static str,
    pub cli_drift_guard_status: &'static str,
    pub cli_maintain_tasks: &'static str,
    pub cli_maintain_hint: &'static str,
    pub cli_unattend_header: &'static str,
    pub cli_dry_run_tag: &'static str,
}

pub const STRINGS_EN: UiStrings = UiStrings {
    lang_code: "en",
    lang_name: "English",
    lang_switch_label: "Language",

    nav_optimizations: "Optimizations",
    nav_optimizations_subtitle: "Granular Tier 0 privacy, task, WUfB, UX, service, browser, power/DNS/preset tweaks plus opt-in Tier 1 controls.",
    nav_apps: "App Replacements",
    nav_apps_subtitle: "Ranked native replacements grouped by the Windows 11 bottlenecks they solve.",
    nav_plan_apply: "Plan & Apply",
    nav_plan_apply_subtitle: "Review pre-flight readiness and ordered steps before mutating the OS.",
    nav_doctor: "Doctor",
    nav_doctor_subtitle: "Detect and repair configuration drift and manage optional Drift Guard monitoring.",
    nav_rollback: "Rollback",
    nav_rollback_subtitle: "Inspect journal history and revert sessions cleanly in strict LIFO order.",
    nav_maintenance: "Maintenance",
    nav_maintenance_subtitle: "1-click non-destructive Windows health, network, update cache, and Store repair with live logs.",
    nav_unattend: "Unattend Builder",
    nav_unattend_subtitle: "Generate a clean standalone Windows 11 autounattend.xml for USB media without modifying ISO/WIM images.",

    action_apply: "Apply",
    action_rollback: "Rollback",
    action_dry_run: "Dry Run",
    action_refresh: "Refresh",
    action_save: "Save",
    action_cancel: "Cancel",
    action_confirm: "Confirm",
    action_close: "Close",
    action_export: "Export",
    action_export_ps1: "Export .ps1",
    action_import: "Import",
    action_sync_catalog: "Sync Catalog",
    action_repair: "Repair Drift",
    action_upgrade_apps: "Upgrade Managed Apps",
    action_generate: "Generate",
    action_save_autounattend: "Save autounattend.xml",
    action_quick_search: "Quick Search (Ctrl+K)",
    action_run: "Run",

    live_default: "DEFAULT",
    live_windust: "WINDUST",
    live_custom: "CUSTOM",
    live_drifted: "DRIFTED",
    filter_all: "All",
    filter_safe: "Safe",
    filter_opt_in: "Opt-In",
    filter_drifted: "Drifted",
    filter_custom: "Custom",
    filter_windust: "WinDust",
    filter_all_tiers: "All Tiers",
    filter_stable: "Stable",
    filter_rust_edge: "Rust-Edge",

    header_optimizations: "Optimizations",
    header_tier1_section: "Tier 1 (Opt-In: Appx & Optional Features)",
    header_apps: "App Replacements",
    header_plan: "Execution Plan",
    header_preflight: "Pre-Flight Checks",
    header_doctor: "Drift Doctor",
    header_drift_guard: "Drift Guard",
    header_rollback: "Rollback & Journal History",
    header_maintenance: "Maintenance Tasks",
    header_unattend: "Unattend Builder (autounattend.xml)",
    header_power_dns_presets: "Power, DNS & Cohesion Presets",
    header_live_log: "Live Log Console",
    header_status: "WinDust Status",
    header_catalog_status: "WinDust Catalog Status (offline, zero network)",
    header_catalog_sync: "WinDust Catalog Sync Succeeded",
    header_upgrade: "WinDust Managed App Upgrade",

    power_label: "Power Scheme",
    power_none: "Unchanged",
    power_balanced: "Balanced",
    power_high_performance: "High Performance",
    power_ultimate_performance: "Ultimate Performance",
    power_power_saver: "Power Saver",
    power_battery_hint: "Battery detected: high-performance plans may increase power draw and reduce battery life.",
    dns_label: "DNS Preset",
    dns_none: "Unchanged",
    dns_dhcp: "Automatic (DHCP)",
    dns_admin_hint: "Changing DNS requires Administrator privileges and is 100% reversible on rollback.",
    presets_label: "Cohesion Presets",
    presets_backup_hint: "Existing user configuration files are always backed up before applying a preset.",
    preset_sumatrapdf: "SumatraPDF (Dark Theme)",
    preset_mpv: "mpv (Hardware Decode + gpu-next)",
    preset_everything: "Everything + Flux Launcher (IPC & Tray)",
    preset_windows_terminal: "Windows Terminal (Clean Dark Profile)",
    preset_nilesoft_shell: "Nilesoft Shell (Clean Modern Context Menu)",
    preset_zed: "Zed (Telemetry Off + Clean Dark Defaults)",

    unattend_subtitle_note: "Generates a standalone Windows 11 autounattend.xml for USB/media use. Never modifies ISO/WIM images.",
    unattend_username: "Local Username",
    unattend_computer_name: "Computer Name",
    unattend_ui_language: "UI Language",
    unattend_input_locale: "Input Locale",
    unattend_time_zone: "Time Zone",
    unattend_bypass_hw: "Bypass TPM / Secure Boot / RAM / CPU hardware checks (LabConfig, opt-in for VMs/legacy hardware)",
    unattend_source_label: "WinDust First-Logon Bootstrap",
    unattend_source_usb: "Offline USB / Removable Media (Profile)",
    unattend_source_url: "HTTPS GitHub URL + SHA-256",
    unattend_source_none: "None (OOBE only)",
    unattend_profile_label: "Profile ID",
    unattend_url_label: "GitHub Release URL",
    unattend_sha256_label: "SHA-256 (64 hex)",
    unattend_output_path: "Output Path",
    unattend_preview_label: "Live XML Preview",
    unattend_validation_error: "Validation error",
    unattend_generated_ok: "Generated autounattend.xml successfully",

    cli_plan_header: "WinDust Execution Plan",
    cli_planned_steps: "Planned Steps:",
    cli_warnings: "Warnings:",
    cli_preflight_checks: "Pre-Flight Checks:",
    cli_none: "(none)",
    cli_yes: "yes",
    cli_no: "no",
    cli_active_sessions: "Active Sessions",
    cli_managed_apps: "Managed Applications",
    cli_journal_history: "Journal History",
    cli_live_state: "Live State",
    cli_doctor_clean: "Status: CLEAN (0 drift items detected)",
    cli_doctor_drift: "Status: DRIFT DETECTED",
    cli_doctor_fix_hint: "Run `windust doctor --fix` to repair drifted items transactionally.",
    cli_doctor_already_clean: "Doctor: system is already clean (0 repairs needed).",
    cli_rollback_summary: "Rollback summary",
    cli_rollback_cancelled: "Rollback cancelled by user (0 changes made).",
    cli_apply_cancelled: "Apply cancelled by user (0 changes made).",
    cli_drift_guard_installed: "WinDust Drift Guard Installed",
    cli_drift_guard_removed: "WinDust Drift Guard Removed",
    cli_drift_guard_status: "WinDust Drift Guard Status",
    cli_maintain_tasks: "WinDust Maintenance Tasks",
    cli_maintain_hint: "Run `windust maintain <action> [--dry-run] [--json]` to execute a task.",
    cli_unattend_header: "WinDust Unattend Generator (autounattend.xml)",
    cli_dry_run_tag: "[DRY-RUN]",
};

pub const STRINGS_ES: UiStrings = UiStrings {
    lang_code: "es",
    lang_name: "Espanol",
    lang_switch_label: "Idioma",

    nav_optimizations: "Optimizaciones",
    nav_optimizations_subtitle: "Ajustes granulares Tier 0 de privacidad, tareas, WUfB, UX, servicios, navegadores, energia/DNS/presets y Tier 1 opcional.",
    nav_apps: "Reemplazos de Apps",
    nav_apps_subtitle: "Reemplazos nativos clasificados por los cuellos de botella de Windows 11 que resuelven.",
    nav_plan_apply: "Plan y Aplicar",
    nav_plan_apply_subtitle: "Revisa las verificaciones previas y los pasos ordenados antes de modificar el sistema.",
    nav_doctor: "Doctor",
    nav_doctor_subtitle: "Detecta y repara deriva de configuracion y gestiona el monitor opcional Drift Guard.",
    nav_rollback: "Revertir",
    nav_rollback_subtitle: "Inspecciona el historial del journal y revierte sesiones en orden LIFO estricto.",
    nav_maintenance: "Mantenimiento",
    nav_maintenance_subtitle: "Reparacion no destructiva de Windows, red, cache de actualizaciones y Store en 1 clic con logs en vivo.",
    nav_unattend: "Generador Unattend",
    nav_unattend_subtitle: "Genera un autounattend.xml independiente para Windows 11 en USB sin modificar imagenes ISO/WIM.",

    action_apply: "Aplicar",
    action_rollback: "Revertir",
    action_dry_run: "Simulacion",
    action_refresh: "Actualizar",
    action_save: "Guardar",
    action_cancel: "Cancelar",
    action_confirm: "Confirmar",
    action_close: "Cerrar",
    action_export: "Exportar",
    action_export_ps1: "Exportar .ps1",
    action_import: "Importar",
    action_sync_catalog: "Sincronizar catalogo",
    action_repair: "Reparar deriva",
    action_upgrade_apps: "Actualizar apps gestionadas",
    action_generate: "Generar",
    action_save_autounattend: "Guardar autounattend.xml",
    action_quick_search: "Busqueda rapida (Ctrl+K)",
    action_run: "Ejecutar",

    live_default: "PREDET.",
    live_windust: "WINDUST",
    live_custom: "PERSONAL",
    live_drifted: "DERIVA",
    filter_all: "Todos",
    filter_safe: "Seguro",
    filter_opt_in: "Opcional",
    filter_drifted: "Con deriva",
    filter_custom: "Personalizado",
    filter_windust: "WinDust",
    filter_all_tiers: "Todos los niveles",
    filter_stable: "Estable",
    filter_rust_edge: "Rust-Edge",

    header_optimizations: "Optimizaciones",
    header_tier1_section: "Tier 1 (Opcional: Appx y caracteristicas opcionales)",
    header_apps: "Reemplazos de Apps",
    header_plan: "Plan de ejecucion",
    header_preflight: "Verificaciones previas",
    header_doctor: "Doctor de configuracion",
    header_drift_guard: "Drift Guard",
    header_rollback: "Reversion e historial del journal",
    header_maintenance: "Tareas de mantenimiento",
    header_unattend: "Generador Unattend (autounattend.xml)",
    header_power_dns_presets: "Energia, DNS y presets de cohesion",
    header_live_log: "Consola de registro en vivo",
    header_status: "Estado de WinDust",
    header_catalog_status: "Estado del catalogo de WinDust (offline, sin red)",
    header_catalog_sync: "Sincronizacion del catalogo de WinDust completada",
    header_upgrade: "Actualizacion de apps gestionadas de WinDust",

    power_label: "Plan de energia",
    power_none: "Sin cambios",
    power_balanced: "Equilibrado",
    power_high_performance: "Alto rendimiento",
    power_ultimate_performance: "Maximo rendimiento",
    power_power_saver: "Ahorro de energia",
    power_battery_hint: "Bateria detectada: los planes de alto rendimiento pueden aumentar el consumo y reducir la autonomia.",
    dns_label: "Preset DNS",
    dns_none: "Sin cambios",
    dns_dhcp: "Automatico (DHCP)",
    dns_admin_hint: "Cambiar el DNS requiere permisos de Administrador y es 100% reversible al revertir.",
    presets_label: "Presets de cohesion",
    presets_backup_hint: "Los archivos de configuracion existentes siempre se respaldan antes de aplicar un preset.",
    preset_sumatrapdf: "SumatraPDF (Tema oscuro)",
    preset_mpv: "mpv (Decodificacion HW + gpu-next)",
    preset_everything: "Everything + Flux Launcher (IPC y bandeja)",
    preset_windows_terminal: "Windows Terminal (Perfil oscuro limpio)",
    preset_nilesoft_shell: "Nilesoft Shell (Menu contextual limpio)",
    preset_zed: "Zed (Sin telemetria + tema oscuro limpio)",

    unattend_subtitle_note: "Genera un autounattend.xml independiente para Windows 11 en USB/medios. Nunca modifica imagenes ISO/WIM.",
    unattend_username: "Usuario local",
    unattend_computer_name: "Nombre del equipo",
    unattend_ui_language: "Idioma de interfaz",
    unattend_input_locale: "Distribucion de teclado",
    unattend_time_zone: "Zona horaria",
    unattend_bypass_hw: "Omitir comprobaciones TPM / Secure Boot / RAM / CPU (LabConfig, opcional para VMs/hardware antiguo)",
    unattend_source_label: "Arranque de WinDust en primer inicio",
    unattend_source_usb: "USB offline / medio extraible (Perfil)",
    unattend_source_url: "URL HTTPS de GitHub + SHA-256",
    unattend_source_none: "Ninguno (solo OOBE)",
    unattend_profile_label: "ID de perfil",
    unattend_url_label: "URL de GitHub Release",
    unattend_sha256_label: "SHA-256 (64 hex)",
    unattend_output_path: "Ruta de salida",
    unattend_preview_label: "Vista previa XML en vivo",
    unattend_validation_error: "Error de validacion",
    unattend_generated_ok: "autounattend.xml generado correctamente",

    cli_plan_header: "Plan de ejecucion de WinDust",
    cli_planned_steps: "Pasos planificados:",
    cli_warnings: "Advertencias:",
    cli_preflight_checks: "Verificaciones previas:",
    cli_none: "(ninguno)",
    cli_yes: "si",
    cli_no: "no",
    cli_active_sessions: "Sesiones activas",
    cli_managed_apps: "Aplicaciones gestionadas",
    cli_journal_history: "Historial del journal",
    cli_live_state: "Estado en vivo",
    cli_doctor_clean: "Estado: LIMPIO (0 elementos con deriva)",
    cli_doctor_drift: "Estado: DERIVA DETECTADA",
    cli_doctor_fix_hint: "Ejecuta `windust doctor --fix` para reparar la deriva de forma transaccional.",
    cli_doctor_already_clean: "Doctor: el sistema ya esta limpio (0 reparaciones necesarias).",
    cli_rollback_summary: "Resumen de reversion",
    cli_rollback_cancelled: "Reversion cancelada por el usuario (0 cambios realizados).",
    cli_apply_cancelled: "Aplicacion cancelada por el usuario (0 cambios realizados).",
    cli_drift_guard_installed: "Drift Guard de WinDust instalado",
    cli_drift_guard_removed: "Drift Guard de WinDust eliminado",
    cli_drift_guard_status: "Estado de Drift Guard de WinDust",
    cli_maintain_tasks: "Tareas de mantenimiento de WinDust",
    cli_maintain_hint: "Ejecuta `windust maintain <accion> [--dry-run] [--json]` para ejecutar una tarea.",
    cli_unattend_header: "Generador Unattend de WinDust (autounattend.xml)",
    cli_dry_run_tag: "[SIMULACION]",
};

/// Returns the static string table for the selected language.
#[must_use]
pub const fn strings(lang: Lang) -> &'static UiStrings {
    match lang {
        Lang::En => &STRINGS_EN,
        Lang::Es => &STRINGS_ES,
    }
}

/// Resolves the UI/CLI language from explicit environment overrides and optional Windows LANGID,
/// defaulting safely to [`Lang::En`].
///
/// Precedence:
/// 1. `WINDUST_LANG`
/// 2. `LANG`
/// 3. `LC_ALL`
/// 4. Windows `GetUserDefaultUILanguage()` primary language ID (`0x0A` = Spanish)
/// 5. Fallback: `Lang::En`
#[must_use]
pub fn detect_lang_from_sources(
    windust_lang: Option<&str>,
    lang_env: Option<&str>,
    lc_all: Option<&str>,
    windows_lang_id: Option<u16>,
) -> Lang {
    for candidate in [windust_lang, lang_env, lc_all].into_iter().flatten() {
        if let Ok(parsed) = candidate.parse::<Lang>() {
            return parsed;
        }
    }
    if let Some(lang_id) = windows_lang_id {
        let primary = lang_id & 0x03ff;
        if primary == WINDOWS_PRIMARY_LANG_SPANISH {
            return Lang::Es;
        }
    }
    Lang::En
}

/// Detects the preferred system language in read-only mode (`WINDUST_LANG`, `LANG`, `LC_ALL`,
/// and on Windows `GetUserDefaultUILanguage()`), safely defaulting to [`Lang::En`].
#[must_use]
pub fn detect_system_lang() -> Lang {
    let windust_lang = std::env::var("WINDUST_LANG").ok();
    let lang_env = std::env::var("LANG").ok();
    let lc_all = std::env::var("LC_ALL").ok();
    let win_lang_id = windows_user_ui_lang_id();
    detect_lang_from_sources(
        windust_lang.as_deref(),
        lang_env.as_deref(),
        lc_all.as_deref(),
        win_lang_id,
    )
}

#[cfg(windows)]
fn windows_user_ui_lang_id() -> Option<u16> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: `GetUserDefaultUILanguage` is a standard kernel32 read-only API taking no parameters
    // and returning the current user's UI LANGID by value.
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    if lang_id == 0 { None } else { Some(lang_id) }
}

#[cfg(not(windows))]
fn windows_user_ui_lang_id() -> Option<u16> {
    None
}

/// Localized display label for a [`PowerSchemePreset`].
#[must_use]
pub const fn power_scheme_label(preset: PowerSchemePreset, lang: Lang) -> &'static str {
    let s = strings(lang);
    match preset {
        PowerSchemePreset::Balanced => s.power_balanced,
        PowerSchemePreset::HighPerformance => s.power_high_performance,
        PowerSchemePreset::UltimatePerformance => s.power_ultimate_performance,
        PowerSchemePreset::PowerSaver => s.power_power_saver,
    }
}

/// Localized display label for a [`DnsPreset`].
#[must_use]
pub const fn dns_preset_label(preset: DnsPreset, lang: Lang) -> &'static str {
    match (preset, lang) {
        (DnsPreset::Dhcp, Lang::Es) => STRINGS_ES.dns_dhcp,
        (DnsPreset::CloudflareSecurity, Lang::Es) => "Cloudflare Bloqueo Malware (1.1.1.2)",
        (DnsPreset::Quad9, Lang::Es) => "Quad9 Seguridad (9.9.9.9)",
        (DnsPreset::Google, Lang::Es) => "Google DNS Publico (8.8.8.8)",
        _ => preset.title(),
    }
}

/// Localized display title for an [`AppPresetId`].
#[must_use]
pub const fn preset_title(preset: AppPresetId, lang: Lang) -> &'static str {
    let s = strings(lang);
    match preset {
        AppPresetId::SumatraPdf => s.preset_sumatrapdf,
        AppPresetId::Mpv => s.preset_mpv,
        AppPresetId::Everything => s.preset_everything,
        AppPresetId::WindowsTerminal => s.preset_windows_terminal,
        AppPresetId::NilesoftShell => s.preset_nilesoft_shell,
        AppPresetId::Zed => s.preset_zed,
    }
}

/// Localized short description for an [`AppPresetId`].
#[must_use]
pub const fn preset_description(preset: AppPresetId, lang: Lang) -> &'static str {
    match (preset, lang) {
        (_, Lang::En) => preset.description(),
        (AppPresetId::SumatraPdf, Lang::Es) => {
            "Tema oscuro minimalista e inicio rapido para SumatraPDF."
        }
        (AppPresetId::Mpv, Lang::Es) => {
            "Decodificacion de video por hardware (hwdec=auto-safe) con renderizador moderno vo=gpu-next."
        }
        (AppPresetId::Everything, Lang::Es) => {
            "Bandeja en segundo plano e IPC activo para busquedas instantaneas con Everything + Flux Launcher."
        }
        (AppPresetId::WindowsTerminal, Lang::Es) => {
            "Perfil oscuro minimalista para Windows Terminal con valores limpios e inicio instantaneo."
        }
        (AppPresetId::NilesoftShell, Lang::Es) => {
            "Configuracion oscura minimalista para menus contextuales con Nilesoft Shell."
        }
        (AppPresetId::Zed, Lang::Es) => {
            "Configuracion de Zed enfocada en privacidad (sin telemetria, tema oscuro y formato al guardar)."
        }
    }
}

/// Localized badge text for a [`LiveItemState`].
#[must_use]
pub const fn live_state_label(state: LiveItemState, lang: Lang) -> &'static str {
    let s = strings(lang);
    match state {
        LiveItemState::WindowsDefault => s.live_default,
        LiveItemState::WinDustApplied => s.live_windust,
        LiveItemState::UserCustom => s.live_custom,
        LiveItemState::Drifted => s.live_drifted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_emoji(text: &str) -> bool {
        text.chars().any(|ch| {
            let cp = ch as u32;
            (0x1F300..=0x1FAFF).contains(&cp)
                || (0x2600..=0x27BF).contains(&cp)
                || (0xFE00..=0xFE0F).contains(&cp)
        })
    }

    #[test]
    fn en_and_es_tables_are_populated_distinct_and_emoji_free() {
        let en = strings(Lang::En);
        let es = strings(Lang::Es);

        assert_eq!(en.lang_code, "en");
        assert_eq!(es.lang_code, "es");
        assert_ne!(en.nav_optimizations, es.nav_optimizations);
        assert_ne!(en.action_apply, es.action_apply);
        assert_ne!(en.header_unattend, es.header_unattend);
        assert_ne!(en.cli_plan_header, es.cli_plan_header);

        for s in [en, es] {
            let samples = [
                s.lang_code,
                s.lang_name,
                s.lang_switch_label,
                s.nav_optimizations,
                s.nav_optimizations_subtitle,
                s.nav_apps,
                s.nav_apps_subtitle,
                s.nav_plan_apply,
                s.nav_plan_apply_subtitle,
                s.nav_doctor,
                s.nav_doctor_subtitle,
                s.nav_rollback,
                s.nav_rollback_subtitle,
                s.nav_maintenance,
                s.nav_maintenance_subtitle,
                s.nav_unattend,
                s.nav_unattend_subtitle,
                s.action_apply,
                s.action_rollback,
                s.action_dry_run,
                s.action_refresh,
                s.action_save,
                s.action_cancel,
                s.header_unattend,
                s.header_power_dns_presets,
                s.power_battery_hint,
                s.dns_admin_hint,
                s.presets_backup_hint,
                s.unattend_subtitle_note,
                s.cli_plan_header,
                s.cli_doctor_clean,
                s.cli_unattend_header,
            ];
            for sample in samples {
                assert!(!sample.is_empty(), "empty i18n string");
                assert!(!has_emoji(sample), "emoji found in i18n string: {sample}");
            }
        }
    }

    #[test]
    fn detect_lang_from_sources_respects_precedence_and_windows_langid() {
        // Explicit WINDUST_LANG wins over LANG and Windows LANGID
        assert_eq!(
            detect_lang_from_sources(Some("es"), Some("en_US.UTF-8"), None, Some(0x0409)),
            Lang::Es
        );
        assert_eq!(
            detect_lang_from_sources(Some("en"), Some("es_ES.UTF-8"), None, Some(0x0C0A)),
            Lang::En
        );

        // Falls back to LANG / LC_ALL when WINDUST_LANG is unset or invalid
        assert_eq!(
            detect_lang_from_sources(None, Some("es_MX.UTF-8"), None, Some(0x0409)),
            Lang::Es
        );
        assert_eq!(
            detect_lang_from_sources(Some("fr"), None, Some("es-419"), Some(0x0409)),
            Lang::Es
        );

        // Falls back to Windows LANGID primary language (0x040A = es-ES trad, 0x0C0A = es-ES mod, 0x080A = es-MX)
        assert_eq!(
            detect_lang_from_sources(None, None, None, Some(0x0C0A)),
            Lang::Es
        );
        assert_eq!(
            detect_lang_from_sources(None, None, None, Some(0x080A)),
            Lang::Es
        );
        assert_eq!(
            detect_lang_from_sources(None, None, None, Some(0x0409)),
            Lang::En
        );

        // Unknown / absent defaults safely to English
        assert_eq!(
            detect_lang_from_sources(None, None, None, Some(0x040C)),
            Lang::En
        );
        assert_eq!(detect_lang_from_sources(None, None, None, None), Lang::En);
    }

    #[test]
    fn helpers_cover_all_presets_power_dns_and_live_states() {
        for lang in Lang::ALL {
            for preset in AppPresetId::ALL {
                assert!(!preset_title(*preset, *lang).is_empty());
                assert!(!preset_description(*preset, *lang).is_empty());
                assert!(!has_emoji(preset_title(*preset, *lang)));
                assert!(!has_emoji(preset_description(*preset, *lang)));
            }
            for power in PowerSchemePreset::ALL {
                assert!(!power_scheme_label(*power, *lang).is_empty());
            }
            for dns in DnsPreset::ALL {
                assert!(!dns_preset_label(*dns, *lang).is_empty());
            }
            for state in [
                LiveItemState::WindowsDefault,
                LiveItemState::WinDustApplied,
                LiveItemState::UserCustom,
                LiveItemState::Drifted,
            ] {
                assert!(!live_state_label(state, *lang).is_empty());
            }
        }
    }
}
