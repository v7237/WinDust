pub mod ifeo;
pub mod maintenance;
pub mod mock;
pub mod policies;
pub mod providers;
pub mod real_windows;
pub mod traits;

pub use ifeo::{
    IFEO_BASE_PATH, IFEO_DEBUGGER_VALUE_NAME, format_ifeo_debugger_value, ifeo_debugger_key,
    read_ifeo_debugger, restore_ifeo_debugger, write_ifeo_debugger,
};
pub use maintenance::{
    RealMaintenanceRunner, ServiceRestartGuard, clean_streamed_console_line,
    rename_dir_with_backup_suffix, run_windows_update_cache_reset_with, unix_timestamp_secs,
};
pub use mock::{
    MockDownloadBehavior, MockFaultRule, MockStateSnapshot, MockSystemBackend, NormalizedRegKey,
};
pub use policies::{
    BRAVE_POLICY_PATH, CHROME_POLICY_PATH, EDGE_POLICY_PATH, FIREFOX_POLICY_PATH,
    OptimizationAction, OptimizationCategory, OptimizationItem, OptimizationSafety,
    OptimizationTier, WINDOWS_UPDATE_POLICY_PATH, WUFB_ALLOWED_VALUE_NAMES, all_optimizations,
    default_safe_optimization_ids, find_optimization, is_allowed_wufb_entry,
    optimization_ids_for_tweak, optimizations_by_category, policies_for_tweak,
    tweak_policies_require_admin, wufb_security_only_entries,
};
pub use providers::{
    GitHubReleaseProvider, MAX_EXTRACTED_FILES, PortableAppMeta, WINDUST_META_FILENAME,
    WinGetInstallOutcome, WinGetProvider, classify_winget_install_exit, extract_zip_safely,
    is_file_lock_io_error, is_winget_already_installed_exit, read_portable_meta,
    write_portable_meta,
};
pub use real_windows::{
    HKCU_RUN_PATH, RealAppxOps, RealAutostartOps, RealDnsOps, RealDownloader, RealFileBackupOps,
    RealOptionalFeatureOps, RealPowerOps, RealRegistryOps, RealServiceOps, RealSystemBackend,
    RealSystemInspector, RealTaskSchedulerOps, battery_flag_indicates_battery,
    decode_schtasks_xml_bytes, ensure_quoted_run_command, parse_appx_query_output,
    parse_dism_feature_state, parse_dns_query_output, parse_powercfg_active_scheme_guid,
    parse_task_enabled_from_xml, render_windust_task_xml, stream_and_verify, validate_download_url,
    validate_interface_name, validate_ipv4_address, validate_power_scheme_guid,
};
pub use traits::*;
