use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windust_catalog::{AppEntry, InstallKind};
use zip::ZipArchive;

use crate::traits::{
    DownloadedFile, InstallProbe, InstalledArtifact, PackageProvider, UpgradeOutcome, WinOpsError,
};

/// Canonical provider name for SHA-256 verified portable GitHub Releases.
pub const GITHUB_PROVIDER_NAME: &str = "github_release";

/// Metadata filename written inside each WinDust-managed portable directory (`apps/<id>`).
pub const WINDUST_META_FILENAME: &str = ".windust-meta.json";

/// Metadata persisted inside `%LOCALAPPDATA%\WinDust\apps\<id>\.windust-meta.json`
/// so `windust upgrade` can compare the installed release tag and SHA-256 against the active catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableAppMeta {
    pub app_id: String,
    pub tag: String,
    pub sha256: String,
}

/// Reads `.windust-meta.json` inside `install_dir`, returning `Ok(None)` if absent.
pub fn read_portable_meta(install_dir: &Path) -> Result<Option<PortableAppMeta>, WinOpsError> {
    let meta_path = install_dir.join(WINDUST_META_FILENAME);
    match fs::read_to_string(&meta_path) {
        Ok(raw) => serde_json::from_str(&raw).map(Some).map_err(|err| {
            WinOpsError::Other(format!(
                "corrupted portable metadata '{}': {err}",
                meta_path.display()
            ))
        }),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(WinOpsError::Io(err)),
    }
}

/// Writes `.windust-meta.json` inside `install_dir` atomically via `.tmp` + rename.
pub fn write_portable_meta(install_dir: &Path, meta: &PortableAppMeta) -> Result<(), WinOpsError> {
    let meta_path = install_dir.join(WINDUST_META_FILENAME);
    let tmp_path = install_dir.join(format!("{WINDUST_META_FILENAME}.tmp"));
    let json = serde_json::to_string_pretty(meta).map_err(|err| {
        WinOpsError::Other(format!("failed to serialize portable metadata: {err}"))
    })?;
    fs::write(&tmp_path, json)?;
    if meta_path.exists() {
        let _ = fs::remove_file(&meta_path);
    }
    fs::rename(&tmp_path, &meta_path)?;
    Ok(())
}

/// Returns `true` when an `std::io::Error` indicates a Windows file lock, sharing violation,
/// or access denied error (commonly caused by upgrading an application whose `.exe` is running).
#[must_use]
pub fn is_file_lock_io_error(err: &std::io::Error) -> bool {
    if err.kind() == ErrorKind::PermissionDenied {
        return true;
    }
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

fn hash_file_sha256(path: &Path) -> Result<String, WinOpsError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn map_swap_error(app_id: &str, install_dir: &Path, err: std::io::Error) -> WinOpsError {
    if is_file_lock_io_error(&err) {
        WinOpsError::FileLocked(format!(
            "cannot replace '{}' in '{}': an executable or file is currently in use; please close the running application and retry ({err})",
            app_id,
            install_dir.display()
        ))
    } else {
        WinOpsError::Io(err)
    }
}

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

            write_portable_meta(
                &install_dir,
                &PortableAppMeta {
                    app_id: app.id.clone(),
                    tag: gh.tag.clone(),
                    sha256: gh.sha256.to_ascii_lowercase(),
                },
            )?;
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

    fn upgrade(
        &self,
        app: &AppEntry,
        apps_root: &Path,
        staged_artifact: Option<&DownloadedFile>,
    ) -> Result<UpgradeOutcome, WinOpsError> {
        let Some(gh) = app.github_release.as_ref() else {
            return Err(WinOpsError::Other(format!(
                "app '{}' does not declare a github_release source",
                app.id
            )));
        };

        let staged = staged_artifact.ok_or_else(|| {
            WinOpsError::Other(format!(
                "github_release upgrade for '{}' requires a pre-verified staged artifact",
                app.id
            ))
        })?;

        let expected_sha = gh.sha256.to_ascii_lowercase();
        if !staged.sha256.eq_ignore_ascii_case(&expected_sha) {
            return Err(WinOpsError::Sha256Mismatch {
                expected: expected_sha,
                actual: staged.sha256.to_ascii_lowercase(),
            });
        }

        // Defense-in-depth: verify actual on-disk SHA-256 of the staged file before extracting.
        let disk_sha = hash_file_sha256(&staged.path)?;
        if disk_sha != expected_sha {
            return Err(WinOpsError::Sha256Mismatch {
                expected: expected_sha,
                actual: disk_sha,
            });
        }

        let rel_exe = validate_safe_relative_path(&gh.executable)?;
        let install_dir = apps_root.join(&app.id);
        let new_dir = apps_root.join(format!("{}.new", app.id));
        let bak_dir = apps_root.join(format!("{}.bak", app.id));

        let existing_meta = read_portable_meta(&install_dir)?;
        if let Some(meta) = existing_meta.as_ref()
            && meta.sha256.eq_ignore_ascii_case(&expected_sha)
            && meta.tag == gh.tag
            && install_dir.join(&rel_exe).is_file()
        {
            return Ok(UpgradeOutcome::AlreadyUpToDate);
        }
        let previous_version = existing_meta.map(|m| m.tag);

        fs::create_dir_all(apps_root)?;
        if new_dir.exists() {
            fs::remove_dir_all(&new_dir)?;
        }
        fs::create_dir_all(&new_dir)?;

        // Stage into `apps/<id>.new` and verify executable + metadata before touching `apps/<id>`.
        let stage_res: Result<(), WinOpsError> = (|| {
            match gh.install_kind {
                InstallKind::PortableExe => {
                    let dest_exe = new_dir.join(&rel_exe);
                    if let Some(parent) = dest_exe.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(&staged.path, &dest_exe)?;
                }
                InstallKind::PortableZip => {
                    extract_zip_safely(&staged.path, &new_dir)?;
                }
            }

            if !new_dir.join(&rel_exe).is_file() {
                return Err(WinOpsError::InvalidPath(format!(
                    "expected executable '{}' not found inside staged upgrade '{}'",
                    gh.executable,
                    new_dir.display()
                )));
            }

            write_portable_meta(
                &new_dir,
                &PortableAppMeta {
                    app_id: app.id.clone(),
                    tag: gh.tag.clone(),
                    sha256: expected_sha.clone(),
                },
            )?;
            Ok(())
        })();

        if let Err(err) = stage_res {
            let _ = fs::remove_dir_all(&new_dir);
            return Err(err);
        }

        // Atomic directory swap: `apps/<id>` -> `apps/<id>.bak`, `apps/<id>.new` -> `apps/<id>`.
        let had_existing = install_dir.exists();
        if had_existing {
            if bak_dir.exists()
                && let Err(err) = fs::remove_dir_all(&bak_dir)
            {
                let _ = fs::remove_dir_all(&new_dir);
                return Err(map_swap_error(&app.id, &bak_dir, err));
            }
            if let Err(err) = fs::rename(&install_dir, &bak_dir) {
                let _ = fs::remove_dir_all(&new_dir);
                return Err(map_swap_error(&app.id, &install_dir, err));
            }
        }

        if let Err(err) = fs::rename(&new_dir, &install_dir) {
            let _ = fs::remove_dir_all(&new_dir);
            if had_existing && bak_dir.exists() && !install_dir.exists() {
                let _ = fs::rename(&bak_dir, &install_dir);
            }
            return Err(map_swap_error(&app.id, &install_dir, err));
        }

        if had_existing && bak_dir.exists() {
            let _ = fs::remove_dir_all(&bak_dir);
        }

        Ok(UpgradeOutcome::Upgraded {
            previous_version,
            new_version: Some(gh.tag.clone()),
            artifact: InstalledArtifact {
                provider: GITHUB_PROVIDER_NAME.to_owned(),
                winget_id: None,
                install_dir: Some(install_dir.clone()),
                executable_path: Some(install_dir.join(&rel_exe)),
                already_present_at_install_time: false,
            },
        })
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

    #[test]
    fn github_provider_atomic_upgrade_succeeds_and_updates_meta() {
        let dir = tempdir().unwrap();
        let apps_root = dir.path().join("apps");
        let zip_v1 = dir.path().join("v1.zip");
        write_raw_zip(&zip_v1, &[("sample.exe", b"MZ-v1")]).unwrap();
        let sha_v1 = hash_file_sha256(&zip_v1).unwrap();

        let app_v1 = sample_github_app(InstallKind::PortableZip, "sample.exe", &sha_v1);
        let staged_v1 = DownloadedFile {
            path: zip_v1,
            sha256: sha_v1.clone(),
            size_bytes: 10,
        };

        let provider = GitHubReleaseProvider::new();
        provider
            .install(&app_v1, &apps_root, Some(&staged_v1))
            .unwrap();

        let meta_v1 = read_portable_meta(&apps_root.join(&app_v1.id))
            .unwrap()
            .expect("meta written on install");
        assert_eq!(meta_v1.tag, "v1.0.0");
        assert_eq!(meta_v1.sha256, sha_v1);

        // Same version -> AlreadyUpToDate.
        assert_eq!(
            provider
                .upgrade(&app_v1, &apps_root, Some(&staged_v1))
                .unwrap(),
            UpgradeOutcome::AlreadyUpToDate
        );

        // Upgrade to v2.0.0 -> atomic swap via .new/.bak.
        let zip_v2 = dir.path().join("v2.zip");
        write_raw_zip(&zip_v2, &[("sample.exe", b"MZ-v2")]).unwrap();
        let sha_v2 = hash_file_sha256(&zip_v2).unwrap();
        let mut app_v2 = sample_github_app(InstallKind::PortableZip, "sample.exe", &sha_v2);
        app_v2.github_release.as_mut().unwrap().tag = "v2.0.0".to_owned();
        let staged_v2 = DownloadedFile {
            path: zip_v2,
            sha256: sha_v2.clone(),
            size_bytes: 10,
        };

        let outcome = provider
            .upgrade(&app_v2, &apps_root, Some(&staged_v2))
            .unwrap();
        match outcome {
            UpgradeOutcome::Upgraded {
                previous_version,
                new_version,
                ..
            } => {
                assert_eq!(previous_version.as_deref(), Some("v1.0.0"));
                assert_eq!(new_version.as_deref(), Some("v2.0.0"));
            }
            other => panic!("expected Upgraded, got {other:?}"),
        }

        assert_eq!(
            fs::read(apps_root.join(&app_v2.id).join("sample.exe")).unwrap(),
            b"MZ-v2"
        );
        assert!(!apps_root.join(format!("{}.new", app_v2.id)).exists());
        assert!(!apps_root.join(format!("{}.bak", app_v2.id)).exists());
        let meta_v2 = read_portable_meta(&apps_root.join(&app_v2.id))
            .unwrap()
            .unwrap();
        assert_eq!(meta_v2.tag, "v2.0.0");
        assert_eq!(meta_v2.sha256, sha_v2);
    }

    #[test]
    fn github_provider_upgrade_preserves_existing_on_missing_exe_or_windows_lock() {
        let dir = tempdir().unwrap();
        let apps_root = dir.path().join("apps");
        let zip_v1 = dir.path().join("v1.zip");
        write_raw_zip(&zip_v1, &[("sample.exe", b"MZ-v1-good")]).unwrap();
        let sha_v1 = hash_file_sha256(&zip_v1).unwrap();

        let app_v1 = sample_github_app(InstallKind::PortableZip, "sample.exe", &sha_v1);
        let staged_v1 = DownloadedFile {
            path: zip_v1,
            sha256: sha_v1.clone(),
            size_bytes: 10,
        };
        let provider = GitHubReleaseProvider::new();
        provider
            .install(&app_v1, &apps_root, Some(&staged_v1))
            .unwrap();

        // Case 1: New zip is missing declared executable -> fails cleanly, original intact, no .new/.bak left.
        let bad_zip = dir.path().join("bad_v2.zip");
        write_raw_zip(&bad_zip, &[("wrong_name.exe", b"MZ-wrong")]).unwrap();
        let bad_sha = hash_file_sha256(&bad_zip).unwrap();
        let mut bad_app = sample_github_app(InstallKind::PortableZip, "sample.exe", &bad_sha);
        bad_app.github_release.as_mut().unwrap().tag = "v2.0.0".to_owned();
        let staged_bad = DownloadedFile {
            path: bad_zip,
            sha256: bad_sha,
            size_bytes: 10,
        };
        let err = provider
            .upgrade(&bad_app, &apps_root, Some(&staged_bad))
            .unwrap_err();
        assert!(matches!(err, WinOpsError::InvalidPath(_)));
        assert_eq!(
            fs::read(apps_root.join(&app_v1.id).join("sample.exe")).unwrap(),
            b"MZ-v1-good"
        );
        assert!(!apps_root.join(format!("{}.new", app_v1.id)).exists());

        // Case 2 (Windows): Open handle on file inside `apps/<id>` causes real OS directory lock error -> FileLocked!
        #[cfg(windows)]
        {
            let zip_v2 = dir.path().join("v2.zip");
            write_raw_zip(&zip_v2, &[("sample.exe", b"MZ-v2-locked")]).unwrap();
            let sha_v2 = hash_file_sha256(&zip_v2).unwrap();
            let mut app_v2 = sample_github_app(InstallKind::PortableZip, "sample.exe", &sha_v2);
            app_v2.github_release.as_mut().unwrap().tag = "v2.1.0".to_owned();
            let staged_v2 = DownloadedFile {
                path: zip_v2,
                sha256: sha_v2,
                size_bytes: 10,
            };

            let _open_lock = File::open(apps_root.join(&app_v1.id).join("sample.exe")).unwrap();
            let err = provider
                .upgrade(&app_v2, &apps_root, Some(&staged_v2))
                .unwrap_err();
            assert!(
                matches!(err, WinOpsError::FileLocked(_)),
                "expected FileLocked when file is open on Windows, got {err:?}"
            );
            assert!(err.to_string().contains("close the running application"));
            // Original directory remains completely intact and `.new` is cleaned up!
            assert_eq!(
                fs::read(apps_root.join(&app_v1.id).join("sample.exe")).unwrap(),
                b"MZ-v1-good"
            );
            assert!(!apps_root.join(format!("{}.new", app_v1.id)).exists());
            assert!(!apps_root.join(format!("{}.bak", app_v1.id)).exists());
        }
    }
}
