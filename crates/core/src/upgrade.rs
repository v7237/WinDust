use std::collections::BTreeMap;
use std::fs;

use windust_catalog::{AppEntry, CatalogTrustState};
use windust_winops::{UpgradeOutcome, WinOpsError, read_portable_meta};

use crate::engine::Engine;
use crate::error::CoreError;
use crate::journal::JournalEntry;
use crate::prefetch::prefetch_apps;
use crate::v03_contracts::{UpgradeAppItem, UpgradeOptions, UpgradeReport, UpgradeStatus};

#[derive(Debug, Clone)]
struct ManagedCandidate {
    provider: String,
    preexisting: bool,
}

/// Inspects and upgrades ONLY WinDust-managed applications (never mutating `preexisting: true` apps).
///
/// - For `github_release` managed apps: compares `.windust-meta.json` SHA-256 against the active
///   catalog SHA-256; when different, prefetches & SHA-256 verifies the new artifact before calling
///   `provider.upgrade(...)` (which performs an atomic `.new`/`.bak` swap and returns a clear
///   `FileLocked` error if the executable is currently running).
/// - For `winget` managed apps: calls `provider.upgrade(...)` (treating `AlreadyUpToDate` /
///   `0x8A15002B` cleanly without error).
/// - When `opts.dry_run` is `true`: performs ZERO downloads and ZERO OS/filesystem mutations.
pub fn upgrade_managed_apps(
    engine: &Engine<'_>,
    catalog_trust: CatalogTrustState,
    opts: &UpgradeOptions,
) -> Result<UpgradeReport, CoreError> {
    let mut candidates: BTreeMap<String, ManagedCandidate> = BTreeMap::new();
    let mut warnings = Vec::new();

    // 1. Discover managed apps from active journal sessions (preserving preexisting protection).
    let active_sessions = engine.journal().active_sessions()?;
    for session in &active_sessions {
        for entry in &session.entries {
            if let JournalEntry::PackageInstall {
                app_id,
                provider,
                preexisting,
                installed_artifact,
            } = entry
            {
                let effective_preexisting = *preexisting
                    || installed_artifact
                        .as_ref()
                        .is_some_and(|a| a.already_present_at_install_time);
                match candidates.get(app_id) {
                    Some(existing)
                        if !existing.preexisting
                            && effective_preexisting
                            && installed_artifact.is_none() =>
                    {
                        // A later session merely saw the app already managed by WinDust from an
                        // earlier active session; preserve WinDust-managed upgrade eligibility.
                    }
                    _ => {
                        candidates.insert(
                            app_id.clone(),
                            ManagedCandidate {
                                provider: provider.clone(),
                                preexisting: effective_preexisting,
                            },
                        );
                    }
                }
            }
        }
    }

    // 2. Also discover managed portable directories inside `paths.apps` that carry `.windust-meta.json`.
    if engine.paths().apps.is_dir() {
        if let Ok(entries) = fs::read_dir(&engine.paths().apps) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                if let Ok(Some(meta)) = read_portable_meta(&path) {
                    candidates
                        .entry(meta.app_id)
                        .or_insert_with(|| ManagedCandidate {
                            provider: "github_release".to_owned(),
                            preexisting: false,
                        });
                }
            }
        }
    }

    if let Some(filter) = opts.filter_app_id.as_deref() {
        candidates.retain(|app_id, _| app_id.eq_ignore_ascii_case(filter));
        if candidates.is_empty() {
            warnings.push(format!(
                "No WinDust-managed application matching '{filter}' was found."
            ));
        }
    }

    let mut items = Vec::with_capacity(candidates.len());

    for (app_id, candidate) in candidates {
        let Some(app) = engine.catalog().find_app(&app_id) else {
            warnings.push(format!(
                "Managed application '{app_id}' is not present in the active catalog; skipped."
            ));
            continue;
        };

        if candidate.preexisting {
            items.push(UpgradeAppItem {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                provider: candidate.provider,
                current_version: None,
                target_version: app.github_release.as_ref().map(|gh| gh.tag.clone()),
                status: UpgradeStatus::SkippedPreexisting,
            });
            continue;
        }

        let item = match candidate.provider.as_str() {
            "github_release" => upgrade_github_managed_app(engine, app, opts.dry_run),
            "winget" => upgrade_winget_managed_app(engine, app, opts.dry_run),
            other => UpgradeAppItem {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                provider: other.to_owned(),
                current_version: None,
                target_version: None,
                status: UpgradeStatus::Failed(format!(
                    "unsupported provider '{other}' for upgrade"
                )),
            },
        };
        items.push(item);
    }

    Ok(UpgradeReport {
        dry_run: opts.dry_run,
        catalog_trust,
        items,
        warnings,
    })
}

fn upgrade_github_managed_app(
    engine: &Engine<'_>,
    app: &AppEntry,
    dry_run: bool,
) -> UpgradeAppItem {
    let Some(gh) = app.github_release.as_ref() else {
        return UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "github_release".to_owned(),
            current_version: None,
            target_version: None,
            status: UpgradeStatus::Failed("catalog entry has no github_release source".to_owned()),
        };
    };

    let install_dir = engine.paths().app_dir(&app.id);
    let meta = match read_portable_meta(&install_dir) {
        Ok(meta) => meta,
        Err(err) => {
            return UpgradeAppItem {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                provider: "github_release".to_owned(),
                current_version: None,
                target_version: Some(gh.tag.clone()),
                status: UpgradeStatus::Failed(err.to_string()),
            };
        }
    };

    let current_version = meta.as_ref().map(|m| m.tag.clone());
    let target_version = Some(gh.tag.clone());

    if let Some(ref installed_meta) = meta
        && installed_meta.sha256.eq_ignore_ascii_case(&gh.sha256)
    {
        return UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "github_release".to_owned(),
            current_version,
            target_version,
            status: UpgradeStatus::UpToDate,
        };
    }

    if dry_run {
        return UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "github_release".to_owned(),
            current_version,
            target_version,
            status: UpgradeStatus::WouldUpgrade,
        };
    }

    let prefetched = match prefetch_apps(
        std::slice::from_ref(&app.id),
        engine.catalog(),
        engine.backend(),
        engine.paths(),
    ) {
        Ok(prefetched) => prefetched,
        Err(err) => {
            return UpgradeAppItem {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                provider: "github_release".to_owned(),
                current_version,
                target_version,
                status: UpgradeStatus::Failed(err.to_string()),
            };
        }
    };

    let Some(prov) = engine.backend().provider("github_release") else {
        return UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "github_release".to_owned(),
            current_version,
            target_version,
            status: UpgradeStatus::Failed("provider 'github_release' is unavailable".to_owned()),
        };
    };

    let staged = prefetched.artifacts.get(&app.id);
    match prov.upgrade(app, &engine.paths().apps, staged) {
        Ok(UpgradeOutcome::AlreadyUpToDate) => UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "github_release".to_owned(),
            current_version,
            target_version,
            status: UpgradeStatus::UpToDate,
        },
        Ok(UpgradeOutcome::Upgraded {
            previous_version,
            new_version,
            ..
        }) => UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "github_release".to_owned(),
            current_version: previous_version.or(current_version),
            target_version: new_version.or(target_version),
            status: UpgradeStatus::Upgraded,
        },
        Err(WinOpsError::FileLocked(msg)) => UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "github_release".to_owned(),
            current_version,
            target_version,
            status: UpgradeStatus::Failed(format!(
                "Application is locked/running (original installation preserved; close the app and retry): {msg}"
            )),
        },
        Err(err) => UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "github_release".to_owned(),
            current_version,
            target_version,
            status: UpgradeStatus::Failed(err.to_string()),
        },
    }
}

fn upgrade_winget_managed_app(
    engine: &Engine<'_>,
    app: &AppEntry,
    dry_run: bool,
) -> UpgradeAppItem {
    if app.winget.is_none() {
        return UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "winget".to_owned(),
            current_version: None,
            target_version: None,
            status: UpgradeStatus::Failed("catalog entry has no winget source".to_owned()),
        };
    }

    if !engine.backend().inspector().winget_available() {
        return UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "winget".to_owned(),
            current_version: None,
            target_version: None,
            status: UpgradeStatus::Failed("WinGet is not available on PATH".to_owned()),
        };
    }

    if dry_run {
        return UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "winget".to_owned(),
            current_version: None,
            target_version: None,
            status: UpgradeStatus::WouldUpgrade,
        };
    }

    let Some(prov) = engine.backend().provider("winget") else {
        return UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "winget".to_owned(),
            current_version: None,
            target_version: None,
            status: UpgradeStatus::Failed("provider 'winget' is unavailable".to_owned()),
        };
    };

    match prov.upgrade(app, &engine.paths().apps, None) {
        Ok(UpgradeOutcome::AlreadyUpToDate) => UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "winget".to_owned(),
            current_version: None,
            target_version: None,
            status: UpgradeStatus::UpToDate,
        },
        Ok(UpgradeOutcome::Upgraded {
            previous_version,
            new_version,
            ..
        }) => UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "winget".to_owned(),
            current_version: previous_version,
            target_version: new_version,
            status: UpgradeStatus::Upgraded,
        },
        Err(WinOpsError::FileLocked(msg)) => UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "winget".to_owned(),
            current_version: None,
            target_version: None,
            status: UpgradeStatus::Failed(format!(
                "Application is locked/running (close the app and retry): {msg}"
            )),
        },
        Err(err) => UpgradeAppItem {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            provider: "winget".to_owned(),
            current_version: None,
            target_version: None,
            status: UpgradeStatus::Failed(err.to_string()),
        },
    }
}
