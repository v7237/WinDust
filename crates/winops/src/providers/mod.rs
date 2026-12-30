pub mod github;
pub mod winget;

pub use github::{
    GitHubReleaseProvider, MAX_EXTRACTED_FILES, PortableAppMeta, WINDUST_META_FILENAME,
    extract_zip_safely, is_file_lock_io_error, read_portable_meta, write_portable_meta,
};
pub use winget::{
    WinGetInstallOutcome, WinGetProvider, classify_winget_install_exit,
    is_winget_already_installed_exit,
};
