use std::io::ErrorKind;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use windust_catalog::AppEntry;

use crate::traits::{
    DownloadedFile, InstallProbe, InstalledArtifact, PackageProvider, UpgradeOutcome,
    WINGET_EXIT_ALREADY_INSTALLED_OR_NO_UPGRADE, WinOpsError,
};

/// Canonical provider name for official Windows Package Manager (`winget`).
pub const WINGET_PROVIDER_NAME: &str = "winget";

/// Win32 process creation flag suppressing console window flashes when spawned from GUI apps.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Classification of a `winget install` exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinGetInstallOutcome {
    /// Package was freshly installed by WinDust.
    Installed,
    /// WinGet returned `0x8A15002B` (`-1978335189`): package already installed / no applicable upgrade.
    AlreadyPresent,
}

/// Returns `true` when `exit_code` matches WinGet's `0x8A15002B` (`-1978335189`)
/// (`APPINSTALLER_CLI_ERROR_UPDATE_NOT_APPLICABLE` / already installed).
#[must_use]
pub const fn is_winget_already_installed_exit(exit_code: i32) -> bool {
    exit_code == WINGET_EXIT_ALREADY_INSTALLED_OR_NO_UPGRADE
}

/// Classifies a `winget install` process exit code.
///
/// `0` maps to `Installed` and `0x8A15002B` (`-1978335189`) maps to `AlreadyPresent`
/// so it NEVER fails an `apply` or triggers auto-rollback.
pub fn classify_winget_install_exit(
    exit_code: Option<i32>,
    stderr: &str,
) -> Result<WinGetInstallOutcome, WinOpsError> {
    match exit_code {
        Some(0) => Ok(WinGetInstallOutcome::Installed),
        Some(code) if is_winget_already_installed_exit(code) => {
            Ok(WinGetInstallOutcome::AlreadyPresent)
        }
        other => Err(WinOpsError::ProviderCommandFailed {
            provider: WINGET_PROVIDER_NAME.to_owned(),
            exit_code: other,
            stderr: stderr.trim().to_owned(),
        }),
    }
}

/// Checks whether `winget list --id <id> --exact --source winget` stdout contains the package ID.
#[must_use]
pub fn winget_list_output_contains_id(stdout: &str, winget_id: &str) -> bool {
    stdout.lines().any(|line| {
        line.split_whitespace()
            .any(|token| token.eq_ignore_ascii_case(winget_id))
    })
}

/// Real WinGet provider invoking `winget` directly via `Command::new("winget")` (never `cmd /C`).
#[derive(Debug, Default, Clone, Copy)]
pub struct WinGetProvider;

impl WinGetProvider {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn winget_command() -> Command {
        let mut cmd = Command::new("winget");
        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd
    }

    fn run_winget(args: &[&str]) -> Result<std::process::Output, WinOpsError> {
        Self::winget_command().args(args).output().map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                WinOpsError::ProviderUnavailable(WINGET_PROVIDER_NAME.to_owned())
            } else {
                WinOpsError::Io(err)
            }
        })
    }
}

impl PackageProvider for WinGetProvider {
    fn name(&self) -> &'static str {
        WINGET_PROVIDER_NAME
    }

    fn supports_app(&self, app: &AppEntry) -> bool {
        app.winget.is_some()
    }

    fn is_available(&self) -> bool {
        Self::winget_command()
            .arg("--version")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    fn probe(&self, app: &AppEntry, _apps_root: &Path) -> Result<InstallProbe, WinOpsError> {
        let Some(winget) = app.winget.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' does not declare a winget source",
                app.id
            )));
        };

        let output = Self::run_winget(&[
            "list",
            "--id",
            &winget.id,
            "--exact",
            "--source",
            "winget",
            "--accept-source-agreements",
        ])?;

        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if winget_list_output_contains_id(&stdout, &winget.id) {
                return Ok(InstallProbe::Preexisting {
                    executable_path: None,
                });
            }
        }

        Ok(InstallProbe::NotInstalled)
    }

    fn install(
        &self,
        app: &AppEntry,
        _apps_root: &Path,
        _staged_artifact: Option<&DownloadedFile>,
    ) -> Result<InstalledArtifact, WinOpsError> {
        let Some(winget) = app.winget.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' does not declare a winget source",
                app.id
            )));
        };

        let output = Self::run_winget(&[
            "install",
            "--id",
            &winget.id,
            "--exact",
            "--source",
            "winget",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ])?;

        let stderr = if output.stderr.is_empty() {
            String::from_utf8_lossy(&output.stdout).into_owned()
        } else {
            String::from_utf8_lossy(&output.stderr).into_owned()
        };

        let outcome = classify_winget_install_exit(output.status.code(), &stderr)?;
        let already_present = matches!(outcome, WinGetInstallOutcome::AlreadyPresent);

        Ok(InstalledArtifact {
            provider: WINGET_PROVIDER_NAME.to_owned(),
            winget_id: Some(winget.id.clone()),
            install_dir: None,
            executable_path: None,
            already_present_at_install_time: already_present,
        })
    }

    fn uninstall(&self, app: &AppEntry, artifact: &InstalledArtifact) -> Result<(), WinOpsError> {
        if artifact.already_present_at_install_time {
            return Ok(());
        }

        let winget_id = artifact
            .winget_id
            .as_deref()
            .or_else(|| app.winget.as_ref().map(|w| w.id.as_str()))
            .ok_or_else(|| {
                WinOpsError::Other(format!(
                    "cannot uninstall '{}': missing winget package ID",
                    app.id
                ))
            })?;

        let output = Self::run_winget(&[
            "uninstall",
            "--id",
            winget_id,
            "--exact",
            "--source",
            "winget",
            "--silent",
            "--accept-source-agreements",
        ])?;

        if output.status.success() {
            Ok(())
        } else {
            let stderr = if output.stderr.is_empty() {
                String::from_utf8_lossy(&output.stdout).into_owned()
            } else {
                String::from_utf8_lossy(&output.stderr).into_owned()
            };
            Err(WinOpsError::ProviderCommandFailed {
                provider: WINGET_PROVIDER_NAME.to_owned(),
                exit_code: output.status.code(),
                stderr: stderr.trim().to_owned(),
            })
        }
    }

    fn upgrade(
        &self,
        app: &AppEntry,
        _apps_root: &Path,
        _staged_artifact: Option<&DownloadedFile>,
    ) -> Result<UpgradeOutcome, WinOpsError> {
        let Some(winget) = app.winget.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' does not declare a winget source",
                app.id
            )));
        };

        let output = Self::run_winget(&[
            "upgrade",
            "--id",
            &winget.id,
            "--exact",
            "--source",
            "winget",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ])?;

        let stderr = if output.stderr.is_empty() {
            String::from_utf8_lossy(&output.stdout).into_owned()
        } else {
            String::from_utf8_lossy(&output.stderr).into_owned()
        };

        match classify_winget_install_exit(output.status.code(), &stderr)? {
            WinGetInstallOutcome::Installed => Ok(UpgradeOutcome::Upgraded {
                previous_version: None,
                new_version: None,
                artifact: InstalledArtifact {
                    provider: WINGET_PROVIDER_NAME.to_owned(),
                    winget_id: Some(winget.id.clone()),
                    install_dir: None,
                    executable_path: None,
                    already_present_at_install_time: false,
                },
            }),
            WinGetInstallOutcome::AlreadyPresent => Ok(UpgradeOutcome::AlreadyUpToDate),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winget_exit_code_classification_treats_already_installed_as_success() {
        assert_eq!(
            classify_winget_install_exit(Some(0), "").unwrap(),
            WinGetInstallOutcome::Installed
        );
        assert_eq!(
            classify_winget_install_exit(Some(WINGET_EXIT_ALREADY_INSTALLED_OR_NO_UPGRADE), "")
                .unwrap(),
            WinGetInstallOutcome::AlreadyPresent
        );
        // Verify exact hex constant 0x8A15002B as signed i32.
        assert_eq!(
            WINGET_EXIT_ALREADY_INSTALLED_OR_NO_UPGRADE,
            0x8A15_002B_u32 as i32
        );
        assert!(is_winget_already_installed_exit(-1_978_335_189));
        assert!(!is_winget_already_installed_exit(0));
        assert!(!is_winget_already_installed_exit(1));

        let err = classify_winget_install_exit(Some(1), "download error").unwrap_err();
        assert!(matches!(
            err,
            WinOpsError::ProviderCommandFailed {
                exit_code: Some(1),
                ..
            }
        ));
    }

    #[test]
    fn winget_list_parser_matches_exact_token() {
        let sample = "\
Name                 Id                   Version  Source
---------------------------------------------------------
Everything           voidtools.Everything 1.4.1    winget
";
        assert!(winget_list_output_contains_id(
            sample,
            "voidtools.Everything"
        ));
        assert!(!winget_list_output_contains_id(sample, "voidtools.Other"));
        assert!(!winget_list_output_contains_id(
            "No installed package found matching input criteria.",
            "voidtools.Everything"
        ));
    }
}
