pub mod github;
pub mod winget;

pub use github::{GitHubReleaseProvider, extract_zip_safely};
pub use winget::{
    WinGetInstallOutcome, WinGetProvider, classify_winget_install_exit,
    is_winget_already_installed_exit,
};
