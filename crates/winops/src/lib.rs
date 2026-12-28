pub mod ifeo;
pub mod mock;
pub mod policies;
pub mod providers;
pub mod real_windows;
pub mod traits;

pub use ifeo::{
    IFEO_BASE_PATH, IFEO_DEBUGGER_VALUE_NAME, format_ifeo_debugger_value, ifeo_debugger_key,
    read_ifeo_debugger, restore_ifeo_debugger, write_ifeo_debugger,
};
pub use mock::{
    MockDownloadBehavior, MockFaultRule, MockStateSnapshot, MockSystemBackend, NormalizedRegKey,
};
pub use policies::{
    BRAVE_POLICY_PATH, CHROME_POLICY_PATH, EDGE_POLICY_PATH, FIREFOX_POLICY_PATH,
    OptimizationAction, OptimizationCategory, OptimizationItem, OptimizationSafety,
    all_optimizations, default_safe_optimization_ids, find_optimization,
    optimization_ids_for_tweak, optimizations_by_category, policies_for_tweak,
    tweak_policies_require_admin,
};
pub use providers::{
    GitHubReleaseProvider, MAX_EXTRACTED_FILES, WinGetInstallOutcome, WinGetProvider,
    classify_winget_install_exit, extract_zip_safely, is_winget_already_installed_exit,
};
pub use real_windows::{
    HKCU_RUN_PATH, RealAutostartOps, RealDownloader, RealRegistryOps, RealServiceOps,
    RealSystemBackend, RealSystemInspector, ensure_quoted_run_command, stream_and_verify,
    validate_download_url,
};
pub use traits::*;
