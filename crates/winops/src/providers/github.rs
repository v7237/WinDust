use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use windust_catalog::{AppEntry, InstallKind};
use zip::ZipArchive;

use crate::traits::{
    DownloadedFile, InstallProbe, InstalledArtifact, PackageProvider, WinOpsError,
};

/// Canonical provider name for SHA-256 verified portable GitHub Releases.
pub const GITHUB_PROVIDER_NAME: &str = "github_release";

/// Defensive upper bound on total files extracted from a single portable `.zip` archive.
pub const MAX_EXTRACTED_FILES: usize = 10_000;

/// Defensive total uncompressed extraction cap (1 GiB) to guard against zip bombs.
const MAX_EXTRACTED_BYTES: u64 = 1024 * 1024 * 1024;

fn validate_safe_relative_path(raw: &str) -> Result<PathBuf, WinOpsError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(WinOpsError::InvalidPath(
            "relative executable path cannot be empty".to_owned(),
        ));
    }

    let path = Path::new(trimmed);
    let mut has_normal = false;
    for component in path.components() {
        match component {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(WinOpsError::InvalidPath(format!(
                    "unsafe relative path rejected: {trimmed}"
                )));
            }
        }
    }

    if !has_normal {
        return Err(WinOpsError::InvalidPath(format!(
            "relative path has no filename component: {trimmed}"
        )));
    }

    Ok(path.to_path_buf())
}

/// Safely extracts a `.zip` archive into `dest_dir`, strictly guarding against Zip Slip,
/// zip bombs, and excessive file counts (`MAX_EXTRACTED_FILES`).
///
/// Every archive entry MUST have a valid `entry.enclosed_name()` without `..`, root/prefix
/// components, or symlinks. Any violating entry aborts immediately with
/// `WinOpsError::ZipSlipDetected`.
pub fn extract_zip_safely(zip_path: &Path, dest_dir: &Path) -> Result<(), WinOpsError> {
    extract_zip_safely_with_limits(zip_path, dest_dir, MAX_EXTRACTED_FILES, MAX_EXTRACTED_BYTES)
}

fn extract_zip_safely_with_limits(
    zip_path: &Path,
    dest_dir: &Path,
    max_files: usize,
    max_bytes: u64,
) -> Result<(), WinOpsError> {
    let file = File::open(zip_path)?;
    let mut archive =
        ZipArchive::new(file).map_err(|err| WinOpsError::Other(format!("invalid zip: {err}")))?;

    if archive.len() > max_files {
        return Err(WinOpsError::Other(format!(
            "zip archive contains {} entries, exceeding maximum allowed limit of {max_files} files",
            archive.len()
        )));
    }

    fs::create_dir_all(dest_dir)?;
    let canonical_dest = fs::canonicalize(dest_dir)?;
    let mut total_extracted: u64 = 0;
    let mut extracted_files: usize = 0;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|err| WinOpsError::Other(format!("failed to read zip entry {i}: {err}")))?;

        let raw_name = entry.name().to_owned();

        // Reject symlinks in portable archives.
        if entry.is_symlink() {
            return Err(WinOpsError::ZipSlipDetected(format!(
                "symlink entry not permitted: {raw_name}"
            )));
        }

        // Primary Zip Slip guard via zip::read::ZipFile::enclosed_name().
        let Some(rel_path) = entry.enclosed_name() else {
            return Err(WinOpsError::ZipSlipDetected(raw_name));
        };

        // Defense-in-depth check on path components.
        for component in rel_path.components() {
            if !matches!(component, Component::Normal(_)) {
                return Err(WinOpsError::ZipSlipDetected(raw_name));
            }
        }

        let out_path = canonical_dest.join(&rel_path);
        if !out_path.starts_with(&canonical_dest) {
            return Err(WinOpsError::ZipSlipDetected(raw_name));
        }

        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }

        extracted_files += 1;
        if extracted_files > max_files {
            return Err(WinOpsError::Other(format!(
                "zip extraction exceeded maximum allowed limit of {max_files} files"
            )));
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut out_file = File::create(&out_path)?;
        let mut buf = [0_u8; 64 * 1024];
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total_extracted = total_extracted.saturating_add(n as u64);
            if total_extracted > max_bytes {
                return Err(WinOpsError::Other(format!(
                    "zip extraction exceeded safety cap of {max_bytes} bytes"
                )));
            }
            out_file.write_all(&buf[..n])?;
        }
        out_file.flush()?;
    }

    Ok(())
}

/// Provider for SHA-256 verified portable GitHub Releases (`PortableExe` or `PortableZip`).
#[derive(Debug, Default, Clone, Copy)]
pub struct GitHubReleaseProvider;

impl GitHubReleaseProvider {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PackageProvider for GitHubReleaseProvider {
    fn name(&self) -> &'static str {
        GITHUB_PROVIDER_NAME
    }

    fn supports_app(&self, app: &AppEntry) -> bool {
        app.github_release.is_some()
    }

    fn is_available(&self) -> bool {
        true
    }

    fn probe(&self, app: &AppEntry, apps_root: &Path) -> Result<InstallProbe, WinOpsError> {
        let Some(gh) = app.github_release.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' does not declare a github_release source",
                app.id
            )));
        };

        let rel_exe = validate_safe_relative_path(&gh.executable)?;
        let install_dir = apps_root.join(&app.id);
        let exe_path = install_dir.join(rel_exe);

        if exe_path.is_file() {
            Ok(InstallProbe::ManagedByWinDust {
                install_dir,
                executable_path: exe_path,
            })
        } else {
            Ok(InstallProbe::NotInstalled)
        }
    }

    fn install(
        &self,
        app: &AppEntry,
        apps_root: &Path,
        staged_artifact: Option<&DownloadedFile>,
    ) -> Result<InstalledArtifact, WinOpsError> {
        let Some(gh) = app.github_release.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' does not declare a github_release source",
                app.id
            )));
        };

        let staged = staged_artifact.ok_or_else(|| {
            WinOpsError::Other(format!(
                "github_release install for '{}' requires a pre-verified staged artifact",
                app.id
            ))
        })?;

        if !staged.sha256.eq_ignore_ascii_case(&gh.sha256) {
            return Err(WinOpsError::Sha256Mismatch {
                expected: gh.sha256.to_ascii_lowercase(),
                actual: staged.sha256.to_ascii_lowercase(),
            });
        }

        let rel_exe = validate_safe_relative_path(&gh.executable)?;
        let install_dir = apps_root.join(&app.id);

        if install_dir.exists() {
            fs::remove_dir_all(&install_dir)?;
        }
        fs::create_dir_all(&install_dir)?;

        let install_result: Result<PathBuf, WinOpsError> = (|| {
            match gh.install_kind {
                InstallKind::PortableExe => {
                    let dest_exe = install_dir.join(&rel_exe);
                    if let Some(parent) = dest_exe.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(&staged.path, &dest_exe)?;
                }
                InstallKind::PortableZip => {
                    extract_zip_safely(&staged.path, &install_dir)?;
                }
            }

            let exe_path = install_dir.join(&rel_exe);
            if !exe_path.is_file() {
                return Err(WinOpsError::InvalidPath(format!(
                    "expected executable '{}' not found inside '{}'",
                    gh.executable,
                    install_dir.display()
                )));
            }
            Ok(exe_path)
        })();

        match install_result {
            Ok(exe_path) => Ok(InstalledArtifact {
                provider: GITHUB_PROVIDER_NAME.to_owned(),
                winget_id: None,
                install_dir: Some(install_dir),
                executable_path: Some(exe_path),
                already_present_at_install_time: false,
            }),
            Err(err) => {
                let _ = fs::remove_dir_all(&install_dir);
                Err(err)
            }
        }
    }

    fn uninstall(&self, _app: &AppEntry, artifact: &InstalledArtifact) -> Result<(), WinOpsError> {
        if artifact.already_present_at_install_time {
            return Ok(());
        }

        if let Some(install_dir) = artifact.install_dir.as_ref() {
            if install_dir.parent().is_none() {
                return Err(WinOpsError::InvalidPath(format!(
                    "refusing to delete root path '{}'",
                    install_dir.display()
                )));
            }
            if install_dir.exists() {
                fs::remove_dir_all(install_dir)?;
            }
        }

        Ok(())
    }
}

/// Helper to create a minimal in-memory `.zip` file at `path` (useful in tests).
#[cfg(test)]
fn write_raw_zip(path: &Path, entries: &[(&str, &[u8])]) -> std::io::Result<()> {
    use zip::write::SimpleFileOptions;

    let file = File::create(path)?;
    let mut writer = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default();
    for (name, data) in entries {
        writer
            .start_file(*name, options)
            .map_err(std::io::Error::other)?;
        writer.write_all(data)?;
    }
    writer.finish().map_err(std::io::Error::other)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use windust_catalog::{AppCategory, GitHubReleaseSource, Tier};

    fn sample_github_app(kind: InstallKind, executable: &str, sha256: &str) -> AppEntry {
        AppEntry {
            id: "sample-tool".to_owned(),
            name: "Sample Tool".to_owned(),
            description: "Portable test tool".to_owned(),
            tier: Tier::Stable,
            category: AppCategory::HardwareUtility,
            homepage: "https://github.com/example/sample".to_owned(),
            license: "MIT".to_owned(),
            author: "example".to_owned(),
            github_repo: Some("example/sample".to_owned()),
            github_stars: Some(500),
            stack: "Rust".to_owned(),
            rank: 1,
            impact_note: "Fast portable test tool".to_owned(),
            replaces: None,
            winget: None,
            github_release: Some(GitHubReleaseSource {
                repo: "example/sample".to_owned(),
                tag: "v1.0.0".to_owned(),
                url: "https://github.com/example/sample/releases/download/v1.0.0/sample.zip"
                    .to_owned(),
                sha256: sha256.to_owned(),
                install_kind: kind,
                executable: executable.to_owned(),
            }),
            suggests_default_apps: false,
            autostart: None,
            ifeo: None,
        }
    }

    #[test]
    fn extract_zip_safely_blocks_zip_slip() {
        let dir = tempdir().unwrap();
        let zip_path = dir.path().join("evil.zip");
        let dest_dir = dir.path().join("extracted");

        write_raw_zip(&zip_path, &[("../escape.txt", b"pwned")]).unwrap();

        let err = extract_zip_safely(&zip_path, &dest_dir).unwrap_err();
        assert!(matches!(err, WinOpsError::ZipSlipDetected(_)));
        assert!(!dir.path().join("escape.txt").exists());
    }

    #[test]
    fn extract_zip_safely_enforces_max_extracted_files_cap() {
        assert_eq!(MAX_EXTRACTED_FILES, 10_000);

        let dir = tempdir().unwrap();
        let zip_path = dir.path().join("many.zip");
        let dest_dir = dir.path().join("extracted");

        write_raw_zip(
            &zip_path,
            &[("a.txt", b"1"), ("b.txt", b"2"), ("c.txt", b"3")],
        )
        .unwrap();

        let err = extract_zip_safely_with_limits(&zip_path, &dest_dir, 2, MAX_EXTRACTED_BYTES)
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("exceeding maximum allowed limit of 2 files")
        );
        assert!(!dest_dir.exists());

        extract_zip_safely_with_limits(&zip_path, &dest_dir, 3, MAX_EXTRACTED_BYTES).unwrap();
        assert!(dest_dir.join("c.txt").is_file());
    }

    #[test]
    fn extract_zip_safely_extracts_valid_nested_entries() {
        let dir = tempdir().unwrap();
        let zip_path = dir.path().join("good.zip");
        let dest_dir = dir.path().join("extracted");

        write_raw_zip(
            &zip_path,
            &[("bin/tool.exe", b"MZ-portable"), ("README.txt", b"hello")],
        )
        .unwrap();

        extract_zip_safely(&zip_path, &dest_dir).unwrap();
        assert_eq!(
            fs::read(dest_dir.join("bin").join("tool.exe")).unwrap(),
            b"MZ-portable"
        );
        assert_eq!(fs::read(dest_dir.join("README.txt")).unwrap(), b"hello");
    }

    #[test]
    fn github_provider_install_probe_and_clean_uninstall() {
        let dir = tempdir().unwrap();
        let apps_root = dir.path().join("apps");
        let zip_path = dir.path().join("sample.zip");
        write_raw_zip(&zip_path, &[("sample.exe", b"MZ-test")]).unwrap();

        let sha = "a".repeat(64);
        let app = sample_github_app(InstallKind::PortableZip, "sample.exe", &sha);
        let staged = DownloadedFile {
            path: zip_path,
            sha256: sha,
            size_bytes: 7,
        };

        let provider = GitHubReleaseProvider::new();
        assert_eq!(
            provider.probe(&app, &apps_root).unwrap(),
            InstallProbe::NotInstalled
        );

        let artifact = provider.install(&app, &apps_root, Some(&staged)).unwrap();
        assert_eq!(artifact.provider, GITHUB_PROVIDER_NAME);
        assert!(!artifact.already_present_at_install_time);
        assert!(artifact.executable_path.as_ref().unwrap().is_file());

        assert!(matches!(
            provider.probe(&app, &apps_root).unwrap(),
            InstallProbe::ManagedByWinDust { .. }
        ));

        provider.uninstall(&app, &artifact).unwrap();
        assert!(!apps_root.join(&app.id).exists());
        assert_eq!(
            provider.probe(&app, &apps_root).unwrap(),
            InstallProbe::NotInstalled
        );
    }
}
