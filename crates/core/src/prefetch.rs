use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};
use windust_catalog::{AppEntry, Catalog, InstallKind};
use windust_winops::{DownloadedFile, MAX_DOWNLOAD_BYTES, SystemBackend, WinOpsError};

use crate::error::CoreError;
use crate::paths::WinDustPaths;
use crate::planner::{ExecutionPlan, PlanStep, ResolvedProvider};

/// Result of downloading and SHA-256 verifying all `github_release` artifacts
/// before any OS mutation occurs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrefetchResult {
    pub artifacts: BTreeMap<String, DownloadedFile>,
    pub reused_from_cache: Vec<String>,
    pub downloaded: Vec<String>,
}

/// Computes the lowercase hex SHA-256 digest and byte length of a file in streaming chunks.
pub fn compute_file_sha256(path: &Path) -> Result<(String, u64), io::Error> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((hex::encode(hasher.finalize()), total))
}

/// Downloads and SHA-256 verifies all `github_release` artifacts referenced in `plan`
/// into `paths.cache` before any OS mutation begins.
///
/// Reuses already-cached files whose SHA-256 matches the catalog digest.
/// Any download error or SHA-256 mismatch aborts immediately with zero OS mutations.
pub fn prefetch_plan_artifacts(
    plan: &ExecutionPlan,
    catalog: &Catalog,
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
) -> Result<PrefetchResult, CoreError> {
    let mut app_ids = Vec::new();
    for step in &plan.steps {
        if let PlanStep::InstallApp {
            app_id,
            provider: ResolvedProvider::GitHubRelease,
            ..
        } = step
        {
            if !app_ids.iter().any(|existing| existing == app_id) {
                app_ids.push(app_id.clone());
            }
        }
    }

    prefetch_apps(&app_ids, catalog, backend, paths)
}

/// Downloads and SHA-256 verifies a specific list of `github_release` app IDs into `paths.cache`.
pub fn prefetch_apps(
    app_ids: &[String],
    catalog: &Catalog,
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
) -> Result<PrefetchResult, CoreError> {
    let mut result = PrefetchResult::default();
    if app_ids.is_empty() {
        return Ok(result);
    }

    fs::create_dir_all(&paths.cache)?;

    for app_id in app_ids {
        let app = catalog.find_app(app_id).ok_or_else(|| {
            CoreError::InvalidPlan(format!("application '{app_id}' not found in catalog"))
        })?;
        let downloaded = prefetch_single_app(app, backend, paths, &mut result)?;
        result.artifacts.insert(app.id.clone(), downloaded);
    }

    Ok(result)
}

fn prefetch_single_app(
    app: &AppEntry,
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
    result: &mut PrefetchResult,
) -> Result<DownloadedFile, CoreError> {
    let gh = app.github_release.as_ref().ok_or_else(|| {
        CoreError::InvalidPlan(format!(
            "application '{}' resolved to github_release but has no github_release source",
            app.id
        ))
    })?;

    let ext = match gh.install_kind {
        InstallKind::PortableExe => ".exe",
        InstallKind::PortableZip => ".zip",
    };
    let dest = paths.cache_artifact_path(&app.id, &gh.sha256, ext);

    // Reuse cached file only if its on-disk SHA-256 matches the catalog digest and size cap.
    if dest.is_file() {
        if let Ok((actual_sha, size_bytes)) = compute_file_sha256(&dest) {
            if size_bytes <= MAX_DOWNLOAD_BYTES && actual_sha.eq_ignore_ascii_case(&gh.sha256) {
                result.reused_from_cache.push(app.id.clone());
                return Ok(DownloadedFile {
                    path: dest,
                    sha256: actual_sha,
                    size_bytes,
                });
            }
        }
        // Cached file is corrupted or stale; remove before downloading fresh copy.
        let _ = fs::remove_file(&dest);
    }

    let file = backend
        .downloader()
        .download_and_verify(&gh.url, &dest, &gh.sha256, MAX_DOWNLOAD_BYTES)
        .map_err(|source| CoreError::PrefetchFailed {
            app_id: app.id.clone(),
            source,
        })?;

    // Defense-in-depth verification of reported digest and size limit.
    if !file.sha256.eq_ignore_ascii_case(&gh.sha256) {
        let _ = fs::remove_file(&dest);
        return Err(CoreError::PrefetchFailed {
            app_id: app.id.clone(),
            source: WinOpsError::Sha256Mismatch {
                expected: gh.sha256.to_ascii_lowercase(),
                actual: file.sha256,
            },
        });
    }
    if file.size_bytes > MAX_DOWNLOAD_BYTES {
        let _ = fs::remove_file(&dest);
        return Err(CoreError::PrefetchFailed {
            app_id: app.id.clone(),
            source: WinOpsError::DownloadTooLarge {
                url: gh.url.clone(),
                max_bytes: MAX_DOWNLOAD_BYTES,
            },
        });
    }

    result.downloaded.push(app.id.clone());
    Ok(file)
}
