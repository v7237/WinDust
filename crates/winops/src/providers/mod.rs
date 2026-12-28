pub mod github;
pub mod winget;

pub use github::{GitHubReleaseProvider, MAX_EXTRACTED_FILES, extract_zip_safely};
pub use winget::{
    WinGetInstallOutcome, WinGetProvider, classify_winget_install_exit,
    is_winget_already_installed_exit,
};
