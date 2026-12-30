use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use windust_catalog::{
    AppCategory, AppEntry, Catalog, CatalogTrustState, GitHubReleaseSource, InstallKind,
    SCHEMA_VERSION, Tier, WinGetSource,
};
use windust_core::{
    ApplyOptions, CheckSeverity, CoreError, DRIFT_GUARD_TASK_PATH, DriftGuardConfig, DriftItem,
    Engine, JournalEntry, LiveItemState, PlanOptions, PlanSource, PreflightOptions, RollbackTarget,
    SessionStatus, UpgradeOptions, UpgradeStatus, WinDustPaths, drift_guard_config_path,
    drift_guard_report_path, run_maintenance_task, upgrade_managed_apps,
};
use windust_winops::mock::MockSystemBackend;
use windust_winops::policies::WINDOWS_UPDATE_POLICY_PATH;
use windust_winops::{
    AppxPackageState, DriftGuardTrigger, MaintenanceTaskId, OptionalFeatureState, RegHive,
    RegValue, RegistryKeySpec, SystemBackend, WindowsEdition, find_optimization,
    read_portable_meta,
};

struct V03Fixture {
    _tmp: tempfile::TempDir,
    paths: WinDustPaths,
    backend: MockSystemBackend,
    catalog: Catalog,
}

impl V03Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = WinDustPaths::from_home(tmp.path().join("WinDust"));
        let backend = MockSystemBackend::new();

        let sniffnet_url =
            "https://github.com/GyulyVGC/sniffnet/releases/download/v1.3.2/sniffnet.zip".to_owned();
        let sniffnet_sha =
            backend.register_download_bytes(&sniffnet_url, b"mock-sniffnet-v1.3.2".to_vec());

        let catalog = Catalog {
            schema_version: SCHEMA_VERSION,
            apps: vec![
                AppEntry {
                    id: "everything".to_owned(),
                    name: "Everything".to_owned(),
                    description: "Instant file search".to_owned(),
                    tier: Tier::Stable,
                    category: AppCategory::SearchLauncher,
                    homepage: "https://www.voidtools.com".to_owned(),
                    license: "MIT".to_owned(),
                    author: "voidtools".to_owned(),
                    github_repo: None,
                    github_stars: None,
                    stack: "C · Win32".to_owned(),
                    rank: 1,
                    impact_note: "Instant NTFS search".to_owned(),
                    replaces: Some("Windows Search".to_owned()),
                    winget: Some(WinGetSource {
                        id: "voidtools.Everything".to_owned(),
                        notes: None,
                    }),
                    github_release: None,
                    suggests_default_apps: false,
                    autostart: None,
                    ifeo: None,
                },
                AppEntry {
                    id: "sumatrapdf".to_owned(),
                    name: "SumatraPDF".to_owned(),
                    description: "Lightweight PDF viewer".to_owned(),
                    tier: Tier::Stable,
                    category: AppCategory::PdfViewer,
                    homepage: "https://www.sumatrapdfreader.org".to_owned(),
                    license: "GPL-3.0".to_owned(),
                    author: "Krzysztof Kowalczyk".to_owned(),
                    github_repo: None,
                    github_stars: None,
                    stack: "C++ · Win32".to_owned(),
                    rank: 1,
                    impact_note: "Fast PDF viewer".to_owned(),
                    replaces: Some("Edge PDF".to_owned()),
                    winget: Some(WinGetSource {
                        id: "SumatraPDF.SumatraPDF".to_owned(),
                        notes: None,
                    }),
                    github_release: None,
                    suggests_default_apps: true,
                    autostart: None,
                    ifeo: None,
                },
                AppEntry {
                    id: "sniffnet".to_owned(),
                    name: "Sniffnet".to_owned(),
                    description: "Network monitor".to_owned(),
                    tier: Tier::Stable,
                    category: AppCategory::NetworkFirewall,
                    homepage: "https://github.com/GyulyVGC/sniffnet".to_owned(),
                    license: "MIT".to_owned(),
                    author: "Giuliano Bellini".to_owned(),
                    github_repo: Some("GyulyVGC/sniffnet".to_owned()),
                    github_stars: Some(44_000),
                    stack: "Rust".to_owned(),
                    rank: 2,
                    impact_note: "Real-time traffic monitor".to_owned(),
                    replaces: None,
                    winget: None,
                    github_release: Some(GitHubReleaseSource {
                        repo: "GyulyVGC/sniffnet".to_owned(),
                        tag: "v1.3.2".to_owned(),
                        url: sniffnet_url,
                        sha256: sniffnet_sha,
                        install_kind: InstallKind::PortableZip,
                        executable: "sniffnet.exe".to_owned(),
                    }),
                    suggests_default_apps: false,
                    autostart: None,
                    ifeo: None,
                },
            ],
            profiles: Vec::new(),
        };

        Self {
            _tmp: tmp,
            paths,
            backend,
            catalog,
        }
    }

    fn engine(&self) -> Engine<'_> {
        Engine::new(&self.backend, &self.catalog, self.paths.clone())
    }
}

fn task_path_for(opt_id: &str) -> &'static str {
    let item = find_optimization(opt_id).expect("optimization exists");
    match item.action {
        windust_winops::OptimizationAction::ScheduledTask { task_path, .. } => task_path,
        _ => panic!("expected ScheduledTask for {opt_id}"),
    }
}

#[test]
fn scheduled_task_apply_drift_doctor_fix_and_rollback_last_restores_prior_enabled() {
    let fx = V03Fixture::new();
    let appraiser_path = task_path_for("task_compat_appraiser");
    let updater_path = task_path_for("task_program_data_updater");
    let wer_path = task_path_for("task_wer_queue");

    // Pre-configure: appraiser enabled=true, updater already disabled=false outside WinDust, wer missing.
    fx.backend.seed_task(appraiser_path, true);
    fx.backend.seed_task(updater_path, false);
    fx.backend.remove_task(wer_path);

    let engine = fx.engine();

    // Live state before apply:
    // - NotPresent -> WindowsDefault with note
    // - Already disabled outside WinDust -> UserCustom
    // - Enabled -> WindowsDefault
    let before_live = engine
        .inspect_live_state_with_probes(CatalogTrustState::Embedded, false)
        .expect("live state before apply");
    let wer_status = before_live
        .optimizations
        .get("task_wer_queue")
        .expect("wer live status");
    assert_eq!(wer_status.state, LiveItemState::WindowsDefault);
    assert!(
        wer_status
            .detail
            .to_ascii_lowercase()
            .contains("not present"),
        "expected not-present note, got: {}",
        wer_status.detail
    );
    assert_eq!(
        before_live.optimization_state("task_program_data_updater"),
        Some(LiveItemState::UserCustom)
    );
    assert_eq!(
        before_live.optimization_state("task_compat_appraiser"),
        Some(LiveItemState::WindowsDefault)
    );

    // Plan and apply all three tasks.
    let source = PlanSource::Custom {
        name: "tasks-test".to_owned(),
        apps: Vec::new(),
        tweaks: Vec::new(),
        optimizations: vec![
            "task_compat_appraiser".to_owned(),
            "task_program_data_updater".to_owned(),
            "task_wer_queue".to_owned(),
        ],
        ifeo_taskmgr_app: None,
    };
    let plan = engine
        .plan(
            &source,
            &PlanOptions {
                skip_restore_point: true,
                allow_tier1: false,
                ..PlanOptions::default()
            },
        )
        .expect("plan tasks");
    assert!(!plan.has_tier1_steps);
    assert!(plan.requires_admin);

    let apply_report = engine
        .apply(&plan, &ApplyOptions::default())
        .expect("apply tasks without failing on NotPresent");
    assert_eq!(apply_report.status, SessionStatus::Applied);
    assert!(
        apply_report
            .warnings
            .iter()
            .any(|w| w.contains(wer_path)
                && w.contains("not present on this Windows build; skipped")),
        "expected NotPresent warning in {:?}",
        apply_report.warnings
    );

    assert!(
        !fx.backend
            .tasks()
            .query_task(appraiser_path)
            .unwrap()
            .enabled
    );
    assert!(!fx.backend.tasks().query_task(updater_path).unwrap().enabled);
    assert!(!fx.backend.tasks().query_task(wer_path).unwrap().exists);

    // Simulate Windows Update re-enabling Compatibility Appraiser (drift).
    fx.backend.seed_task(appraiser_path, true);

    let drifted_live = engine
        .inspect_live_state_with_probes(CatalogTrustState::Embedded, false)
        .expect("live state after drift");
    assert_eq!(
        drifted_live.optimization_state("task_compat_appraiser"),
        Some(LiveItemState::Drifted)
    );

    let doc_report = engine.doctor().expect("doctor");
    assert_eq!(doc_report.drift_count(), 1);
    assert!(doc_report.requires_admin_to_fix);
    assert!(matches!(
        &doc_report.items[0],
        DriftItem::ScheduledTask {
            task_path,
            expected_enabled: false,
            actual_enabled: true,
            ..
        } if task_path == appraiser_path
    ));

    // doctor --fix repairs the drifted scheduled task.
    let fix_report = engine.doctor_fix(false).expect("doctor --fix");
    assert_eq!(fix_report.repaired_count, 1);
    assert!(
        !fx.backend
            .tasks()
            .query_task(appraiser_path)
            .unwrap()
            .enabled
    );
    assert!(engine.doctor().expect("doctor after fix").is_clean());

    // rollback --last reverts Apply + dependent Repair and restores exact original prior_enabled!
    let rb = engine
        .rollback(RollbackTarget::Last, false)
        .expect("rollback --last");
    assert_eq!(rb.reverted_sessions.len(), 2);
    assert!(
        fx.backend
            .tasks()
            .query_task(appraiser_path)
            .unwrap()
            .enabled,
        "appraiser must be restored to prior_enabled=true"
    );
    assert!(
        !fx.backend.tasks().query_task(updater_path).unwrap().enabled,
        "updater must be restored to exact prior_enabled=false"
    );
}

#[test]
fn wufb_security_only_writes_exact_keys_on_pro_and_blocks_on_home() {
    let fx = V03Fixture::new();
    fx.backend.set_windows_edition(WindowsEdition::Pro);
    fx.backend.set_windows_display_version("24H2");

    let engine = fx.engine();
    let source = PlanSource::Custom {
        name: "wufb-test".to_owned(),
        apps: Vec::new(),
        tweaks: Vec::new(),
        optimizations: vec![
            "wu_security_only_wufb".to_owned(),
            "wu_exclude_drivers".to_owned(),
        ],
        ifeo_taskmgr_app: None,
    };

    let plan = engine
        .plan(
            &source,
            &PlanOptions {
                skip_restore_point: true,
                allow_tier1: false,
                ..PlanOptions::default()
            },
        )
        .expect("plan WUfB on Pro");
    assert!(!plan.has_tier1_steps);

    let report = engine
        .apply(&plan, &ApplyOptions::default())
        .expect("apply WUfB on Pro");
    assert_eq!(report.status, SessionStatus::Applied);

    let read_wu = |name: &str| {
        fx.backend
            .registry()
            .read_value(&RegistryKeySpec {
                hive: RegHive::Hklm,
                path: WINDOWS_UPDATE_POLICY_PATH.to_owned(),
                name: name.to_owned(),
            })
            .unwrap()
    };
    assert_eq!(
        read_wu("ProductVersion"),
        Some(RegValue::String("Windows 11".to_owned()))
    );
    assert_eq!(read_wu("TargetReleaseVersion"), Some(RegValue::Dword(1)));
    assert_eq!(
        read_wu("TargetReleaseVersionInfo"),
        Some(RegValue::String("24H2".to_owned()))
    );
    assert_eq!(read_wu("DeferFeatureUpdates"), Some(RegValue::Dword(1)));
    assert_eq!(
        read_wu("DeferFeatureUpdatesPeriodInDays"),
        Some(RegValue::Dword(365))
    );
    assert_eq!(read_wu("DeferQualityUpdates"), Some(RegValue::Dword(1)));
    assert_eq!(
        read_wu("DeferQualityUpdatesPeriodInDays"),
        Some(RegValue::Dword(4))
    );
    assert_eq!(
        read_wu("ExcludeWUDriversInQualityUpdate"),
        Some(RegValue::Dword(1))
    );

    let live = engine
        .inspect_live_state_with_probes(CatalogTrustState::Embedded, false)
        .expect("live state WUfB");
    assert_eq!(
        live.optimization_state("wu_security_only_wufb"),
        Some(LiveItemState::WinDustApplied)
    );

    // Rollback cleans all WUfB keys completely.
    engine
        .rollback(RollbackTarget::Last, false)
        .expect("rollback WUfB");
    assert_eq!(read_wu("TargetReleaseVersion"), None);
    assert_eq!(read_wu("TargetReleaseVersionInfo"), None);
    assert_eq!(read_wu("ProductVersion"), None);

    // Windows 11 Home blocks real apply for WUfB, but warns (non-blocking) in --dry-run!
    fx.backend.set_windows_edition(WindowsEdition::Home);
    let err = engine
        .apply(&plan, &ApplyOptions::default())
        .expect_err("WUfB must block on Windows 11 Home");
    match err {
        CoreError::PreflightBlocked(pf) => {
            let edition_check = pf
                .checks
                .iter()
                .find(|c| c.id == "windows_edition")
                .expect("windows_edition check");
            assert_eq!(edition_check.severity, CheckSeverity::Blocking);
            assert!(edition_check.message.contains("Pro"));
        }
        other => panic!("expected PreflightBlocked, got {other:?}"),
    }

    let dry = engine
        .apply(
            &plan,
            &ApplyOptions {
                dry_run: true,
                ..ApplyOptions::default()
            },
        )
        .expect("dry-run preview must not block on Home");
    let dry_edition_check = dry
        .preflight
        .checks
        .iter()
        .find(|c| c.id == "windows_edition")
        .expect("windows_edition check");
    assert_eq!(dry_edition_check.severity, CheckSeverity::Warn);
}

#[test]
fn tier1_gate_appx_online_rollback_and_home_edition_optional_features() {
    let fx = V03Fixture::new();
    let engine = fx.engine();

    let appx_source = PlanSource::Custom {
        name: "tier1-appx".to_owned(),
        apps: Vec::new(),
        tweaks: Vec::new(),
        optimizations: vec!["appx_clipchamp".to_owned()],
        ifeo_taskmgr_app: None,
    };

    // Rejected strictly when allow_tier1 is false (default).
    let err = engine
        .plan(&appx_source, &PlanOptions::default())
        .expect_err("Tier 1 must be rejected without allow_tier1");
    assert!(matches!(err, CoreError::Tier1NotAllowed(msg) if msg.contains("appx_clipchamp")));

    // Allowed when allow_tier1 is explicitly true.
    let plan = engine
        .plan(
            &appx_source,
            &PlanOptions {
                skip_restore_point: true,
                allow_tier1: true,
                ..PlanOptions::default()
            },
        )
        .expect("Tier 1 plan allowed");
    assert!(plan.has_tier1_steps);
    assert!(
        plan.warnings
            .iter()
            .any(|w| w.contains("Microsoft Store") && w.contains("WinGet"))
    );

    let apply_report = engine
        .apply(&plan, &ApplyOptions::default())
        .expect("apply Tier 1 Appx removal");
    assert!(
        apply_report
            .warnings
            .iter()
            .any(|w| w.contains("StoreId") && w.contains("online"))
    );

    let session_id = apply_report.session_id.as_deref().expect("session id");
    let session = engine.journal().load_session(session_id).expect("session");
    let appx_entry = session
        .entries
        .iter()
        .find_map(|e| match e {
            JournalEntry::AppxRemoval {
                package_name,
                package_family_name,
                store_id,
                prior_installed,
                prior_provisioned,
                ..
            } => Some((
                package_name.clone(),
                package_family_name.clone(),
                store_id.clone(),
                *prior_installed,
                *prior_provisioned,
            )),
            _ => None,
        })
        .expect("AppxRemoval journal entry");
    assert_eq!(appx_entry.0, "Clipchamp.Clipchamp");
    assert!(!appx_entry.1.is_empty());
    assert!(!appx_entry.2.is_empty());
    assert!(appx_entry.3);
    assert!(appx_entry.4);

    assert!(
        !fx.backend
            .appx()
            .query_appx("Clipchamp.Clipchamp")
            .unwrap()
            .is_present()
    );

    // Rollback restores Appx online via recorded StoreId.
    let rb = engine
        .rollback(RollbackTarget::Last, false)
        .expect("rollback Tier 1 Appx online");
    assert_eq!(rb.reverted_sessions.len(), 1);
    assert_eq!(fx.backend.appx_restore_calls(), vec![appx_entry.2.clone()]);
    assert!(
        fx.backend
            .appx()
            .query_appx("Clipchamp.Clipchamp")
            .unwrap()
            .installed_for_user
    );

    // Windows 11 Home edition gating for Optional Features:
    // Sandbox and Hyper-V are BLOCKED on Home, while WSL2 is ALLOWED on Home!
    fx.backend.set_windows_edition(WindowsEdition::Home);

    for blocked_id in ["feature_windows_sandbox", "feature_hyper_v"] {
        let src = PlanSource::Custom {
            name: format!("home-{blocked_id}"),
            apps: Vec::new(),
            tweaks: Vec::new(),
            optimizations: vec![blocked_id.to_owned()],
            ifeo_taskmgr_app: None,
        };
        let p = engine
            .plan(
                &src,
                &PlanOptions {
                    skip_restore_point: true,
                    allow_tier1: true,
                    ..PlanOptions::default()
                },
            )
            .expect("plan builds");
        let pf = engine.preflight(Some(&p), PreflightOptions::default());
        assert!(
            pf.has_blocking(),
            "{blocked_id} MUST be blocking on Windows 11 Home"
        );
        let dry_pf = engine.preflight(
            Some(&p),
            PreflightOptions {
                dry_run: true,
                ..PreflightOptions::default()
            },
        );
        assert!(
            dry_pf.is_ok(),
            "{blocked_id} in --dry-run must warn instead of blocking"
        );
    }

    // WSL2 succeeds on Windows 11 Home and rolls back cleanly!
    let wsl_src = PlanSource::Custom {
        name: "home-wsl2".to_owned(),
        apps: Vec::new(),
        tweaks: Vec::new(),
        optimizations: vec!["feature_wsl2".to_owned()],
        ifeo_taskmgr_app: None,
    };
    let wsl_plan = engine
        .plan(
            &wsl_src,
            &PlanOptions {
                skip_restore_point: true,
                allow_tier1: true,
                ..PlanOptions::default()
            },
        )
        .expect("WSL2 plan");
    assert!(wsl_plan.has_tier1_steps);
    assert!(
        wsl_plan
            .warnings
            .iter()
            .any(|w| w.to_ascii_lowercase().contains("reboot"))
    );

    let wsl_apply = engine
        .apply(&wsl_plan, &ApplyOptions::default())
        .expect("WSL2 MUST succeed on Windows 11 Home");
    assert!(
        wsl_apply
            .warnings
            .iter()
            .any(|w| w.contains("requires a system reboot"))
    );
    assert_eq!(
        fx.backend
            .optional_features()
            .query_feature("Microsoft-Windows-Subsystem-Linux")
            .unwrap(),
        OptionalFeatureState::Enabled
    );
    assert_eq!(
        fx.backend
            .optional_features()
            .query_feature("VirtualMachinePlatform")
            .unwrap(),
        OptionalFeatureState::Enabled
    );

    engine
        .rollback(RollbackTarget::Last, false)
        .expect("rollback WSL2");
    assert_eq!(
        fx.backend
            .optional_features()
            .query_feature("Microsoft-Windows-Subsystem-Linux")
            .unwrap(),
        OptionalFeatureState::Disabled
    );
}

#[test]
fn ps1_export_emits_auditable_v03_steps_without_obfuscation() {
    let fx = V03Fixture::new();
    fx.backend.set_windows_display_version("25H2");
    let engine = fx.engine();

    let source = PlanSource::Custom {
        name: "v03-export".to_owned(),
        apps: Vec::new(),
        tweaks: Vec::new(),
        optimizations: vec![
            "task_compat_appraiser".to_owned(),
            "wu_security_only_wufb".to_owned(),
            "appx_clipchamp".to_owned(),
            "feature_wsl2".to_owned(),
        ],
        ifeo_taskmgr_app: None,
    };
    let plan = engine
        .plan(
            &source,
            &PlanOptions {
                skip_restore_point: true,
                allow_tier1: true,
                ..PlanOptions::default()
            },
        )
        .expect("plan v03 export");

    let ps1 = engine.export_plan_ps1(&plan);
    let ps1_repeat = engine.export_plan_ps1(&plan);
    assert_eq!(ps1, ps1_repeat, "ps1 export must be deterministic");

    assert!(ps1.contains("Disable-ScheduledTask"));
    assert!(ps1.contains("TargetReleaseVersionInfo"));
    assert!(ps1.contains("'25H2'"));
    assert!(ps1.contains("# Get-AppxPackage -Name 'Clipchamp.Clipchamp' | Remove-AppxPackage"));
    assert!(ps1.contains(
        "Enable-WindowsOptionalFeature -Online -FeatureName 'Microsoft-Windows-Subsystem-Linux' -All -NoRestart"
    ));

    let lower = ps1.to_ascii_lowercase();
    assert!(!lower.contains("-encodedcommand"));
    assert!(!lower.contains("frombase64string"));
}

#[test]
fn upgrade_managed_apps_portable_sha256_lock_preexisting_and_winget() {
    let fx = V03Fixture::new();
    fx.backend.mark_app_preexisting("sumatrapdf");

    // Apply initial apps: sniffnet (github_release v1.3.2), everything (winget), sumatrapdf (preexisting).
    let install_source = PlanSource::Custom {
        name: "initial-apps".to_owned(),
        apps: vec![
            "sniffnet".to_owned(),
            "everything".to_owned(),
            "sumatrapdf".to_owned(),
        ],
        tweaks: Vec::new(),
        optimizations: Vec::new(),
        ifeo_taskmgr_app: None,
    };
    let engine = fx.engine();
    let plan = engine
        .plan(
            &install_source,
            &PlanOptions {
                skip_restore_point: true,
                allow_tier1: false,
                ..PlanOptions::default()
            },
        )
        .expect("plan install");
    engine
        .apply(&plan, &ApplyOptions::default())
        .expect("apply install");

    let old_meta = read_portable_meta(&fx.paths.app_dir("sniffnet"))
        .expect("read meta")
        .expect("meta exists");
    assert_eq!(old_meta.tag, "v1.3.2");

    // Prepare updated catalog where sniffnet moved to v1.4.0 with new verified SHA-256.
    let new_sniffnet_url =
        "https://github.com/GyulyVGC/sniffnet/releases/download/v1.4.0/sniffnet.zip".to_owned();
    let new_sniffnet_sha = fx
        .backend
        .register_download_bytes(&new_sniffnet_url, b"mock-sniffnet-v1.4.0-new".to_vec());

    let mut updated_catalog = fx.catalog.clone();
    let sniffnet_entry = updated_catalog
        .apps
        .iter_mut()
        .find(|a| a.id == "sniffnet")
        .expect("sniffnet entry");
    if let Some(gh) = sniffnet_entry.github_release.as_mut() {
        gh.tag = "v1.4.0".to_owned();
        gh.url = new_sniffnet_url;
        gh.sha256 = new_sniffnet_sha.clone();
    }

    let upgraded_engine = Engine::new(&fx.backend, &updated_catalog, fx.paths.clone());

    // 1. Dry-run performs zero downloads / zero mutations.
    let dry_report = upgrade_managed_apps(
        &upgraded_engine,
        CatalogTrustState::Embedded,
        &UpgradeOptions {
            dry_run: true,
            filter_app_id: None,
        },
    )
    .expect("dry-run upgrade");
    assert!(dry_report.dry_run);
    assert_eq!(
        dry_report
            .items
            .iter()
            .find(|i| i.app_id == "sniffnet")
            .unwrap()
            .status,
        UpgradeStatus::WouldUpgrade
    );
    assert_eq!(
        dry_report
            .items
            .iter()
            .find(|i| i.app_id == "everything")
            .unwrap()
            .status,
        UpgradeStatus::WouldUpgrade
    );
    assert_eq!(
        dry_report
            .items
            .iter()
            .find(|i| i.app_id == "sumatrapdf")
            .unwrap()
            .status,
        UpgradeStatus::SkippedPreexisting
    );

    // 2. FileLocked preserves original app and reports clear error.
    fx.backend.simulate_upgrade_file_lock("sniffnet");
    fx.backend.mark_winget_up_to_date("everything");

    let locked_report = upgraded_engine
        .upgrade_managed_apps(CatalogTrustState::Embedded, &UpgradeOptions::default())
        .expect("upgrade with lock");
    let locked_sniffnet = locked_report
        .items
        .iter()
        .find(|i| i.app_id == "sniffnet")
        .unwrap();
    match &locked_sniffnet.status {
        UpgradeStatus::Failed(msg) => {
            assert!(
                msg.to_ascii_lowercase().contains("locked")
                    || msg.to_ascii_lowercase().contains("close"),
                "expected clear locked-app message, got: {msg}"
            );
        }
        other => panic!("expected Failed(FileLocked), got {other:?}"),
    }
    // Original v1.3.2 metadata is untouched!
    let preserved_meta = read_portable_meta(&fx.paths.app_dir("sniffnet"))
        .unwrap()
        .unwrap();
    assert_eq!(preserved_meta.tag, "v1.3.2");
    // WinGet 0x8A15002B maps cleanly to UpToDate!
    assert_eq!(
        locked_report
            .items
            .iter()
            .find(|i| i.app_id == "everything")
            .unwrap()
            .status,
        UpgradeStatus::UpToDate
    );
    // Preexisting app is NEVER touched!
    assert_eq!(
        locked_report
            .items
            .iter()
            .find(|i| i.app_id == "sumatrapdf")
            .unwrap()
            .status,
        UpgradeStatus::SkippedPreexisting
    );

    // 3. Clearing the lock completes the portable upgrade cleanly.
    fx.backend.clear_upgrade_file_lock("sniffnet");
    let ok_report = upgraded_engine
        .upgrade_managed_apps(CatalogTrustState::Embedded, &UpgradeOptions::default())
        .expect("upgrade after unlocking");
    assert_eq!(
        ok_report
            .items
            .iter()
            .find(|i| i.app_id == "sniffnet")
            .unwrap()
            .status,
        UpgradeStatus::Upgraded
    );
    let new_meta = read_portable_meta(&fx.paths.app_dir("sniffnet"))
        .unwrap()
        .unwrap();
    assert_eq!(new_meta.tag, "v1.4.0");
    assert_eq!(new_meta.sha256, new_sniffnet_sha);

    // 4. Subsequent run sees sniffnet as UpToDate.
    let second_report = upgraded_engine
        .upgrade_managed_apps(CatalogTrustState::Embedded, &UpgradeOptions::default())
        .expect("second upgrade");
    assert_eq!(
        second_report
            .items
            .iter()
            .find(|i| i.app_id == "sniffnet")
            .unwrap()
            .status,
        UpgradeStatus::UpToDate
    );
}

#[test]
fn drift_guard_defaults_notify_only_supports_opt_in_auto_fix_and_disables_cleanly() {
    let fx = V03Fixture::new();
    let engine = fx.engine();
    let exe = Path::new(r"C:\Tools\WinDust\windust.exe");

    // Default config is strictly notify/diagnostic-only.
    let default_cfg = DriftGuardConfig::default();
    assert!(!default_cfg.auto_fix);

    // Query before enabling is read-only and inactive.
    let initial = engine.drift_guard_status().expect("initial status");
    assert!(!initial.enabled);
    assert!(!initial.auto_fix);
    assert_eq!(initial.task_path, DRIFT_GUARD_TASK_PATH);
    assert_eq!(initial.last_report_path, drift_guard_report_path(&fx.paths));
    assert!(!drift_guard_config_path(&fx.paths).exists());

    // Enable with default notify-only config.
    let enabled = engine
        .enable_drift_guard(exe, &default_cfg)
        .expect("enable notify-only drift guard");
    assert!(enabled.enabled);
    assert!(!enabled.auto_fix);
    assert!(drift_guard_config_path(&fx.paths).is_file());

    let tasks = fx.backend.windust_tasks();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].task_path, DRIFT_GUARD_TASK_PATH);
    assert_eq!(tasks[0].args, vec!["doctor", "--json"]);
    assert!(!tasks[0].run_elevated);

    // Enable with explicit opt-in auto_fix + Both trigger.
    let auto_cfg = DriftGuardConfig {
        auto_fix: true,
        trigger: DriftGuardTrigger::Both,
    };
    let auto_status = engine
        .enable_drift_guard(exe, &auto_cfg)
        .expect("enable opt-in auto-fix");
    assert!(auto_status.enabled);
    assert!(auto_status.auto_fix);
    let queried = engine.drift_guard_status().expect("query auto-fix status");
    assert!(queried.enabled);
    assert!(queried.auto_fix);

    let tasks = fx.backend.windust_tasks();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].args, vec!["doctor", "--fix", "--json"]);
    assert_eq!(tasks[0].trigger, DriftGuardTrigger::Both);
    assert!(tasks[0].run_elevated);

    // Disable removes task and metadata.
    let disabled = engine.disable_drift_guard().expect("disable drift guard");
    assert!(!disabled.enabled);
    assert!(!disabled.auto_fix);
    assert!(fx.backend.windust_tasks().is_empty());
    assert!(!drift_guard_config_path(&fx.paths).exists());
    assert!(!engine.drift_guard_status().unwrap().enabled);
}

#[test]
fn maintenance_enforces_uac_supports_dry_run_streaming_logs_and_cancel() {
    let fx = V03Fixture::new();
    assert_eq!(Engine::maintenance_tasks().len(), 5);

    // Granular UAC check when not elevated.
    fx.backend.set_elevated(false);
    let cancel = AtomicBool::new(false);
    let mut logs = Vec::new();

    let uac_err = run_maintenance_task(
        &fx.backend,
        MaintenanceTaskId::DismRestoreHealth,
        false,
        &cancel,
        &mut |ev| logs.push(ev),
    )
    .expect_err("DISM must require admin");
    assert!(matches!(uac_err, CoreError::PreflightBlocked(_)));
    assert!(logs.is_empty());

    // Dry-run preview works without admin and does not execute commands.
    let dry_res = run_maintenance_task(
        &fx.backend,
        MaintenanceTaskId::DismRestoreHealth,
        true,
        &cancel,
        &mut |ev| logs.push(ev),
    )
    .expect("dry-run preview succeeds without admin");
    assert!(dry_res.succeeded);
    assert_eq!(logs.len(), 1);
    assert!(logs[0].line.contains("[dry-run]"));

    // StoreAndWingetRepair does not require admin and succeeds un-elevated.
    logs.clear();
    let store_res = run_maintenance_task(
        &fx.backend,
        MaintenanceTaskId::StoreAndWingetRepair,
        false,
        &cancel,
        &mut |ev| logs.push(ev),
    )
    .expect("StoreAndWingetRepair succeeds without admin");
    assert!(store_res.succeeded);
    assert!(!logs.is_empty());

    // Streaming logs & cooperative cancellation when elevated.
    fx.backend.set_elevated(true);
    fx.backend.set_maintenance_lines(
        MaintenanceTaskId::SfcScanNow,
        vec![
            "Beginning system scan.".to_owned(),
            "Verification 50% complete.".to_owned(),
            "Verification 100% complete.".to_owned(),
        ],
    );

    logs.clear();
    let sfc_res = fx
        .engine()
        .run_maintenance_task(MaintenanceTaskId::SfcScanNow, false, &cancel, &mut |ev| {
            logs.push(ev)
        })
        .expect("SFC streaming succeeds");
    assert!(sfc_res.succeeded);
    assert_eq!(logs.len(), 3);
    assert_eq!(logs[1].line, "Verification 50% complete.");

    // Cancel after receiving first line.
    let cancel_mid = AtomicBool::new(false);
    let mut mid_logs = Vec::new();
    let cancelled = fx.engine().run_maintenance_task(
        MaintenanceTaskId::SfcScanNow,
        false,
        &cancel_mid,
        &mut |ev| {
            mid_logs.push(ev);
            cancel_mid.store(true, Ordering::Relaxed);
        },
    );
    assert!(matches!(cancelled, Err(CoreError::MaintenanceCancelled(_))));
    assert_eq!(mid_logs.len(), 1);

    // Also verify offline Appx rollback surfaces clear error.
    fx.backend.seed_appx(
        "Clipchamp.Clipchamp",
        AppxPackageState {
            installed_for_user: true,
            provisioned: false,
            package_full_name: Some("Clipchamp.Clipchamp_1.0_x64".to_owned()),
        },
    );
    let engine = fx.engine();
    let p = engine
        .plan(
            &PlanSource::Custom {
                name: "offline-rb".to_owned(),
                apps: Vec::new(),
                tweaks: Vec::new(),
                optimizations: vec!["appx_clipchamp".to_owned()],
                ifeo_taskmgr_app: None,
            },
            &PlanOptions {
                skip_restore_point: true,
                allow_tier1: true,
                ..PlanOptions::default()
            },
        )
        .unwrap();
    engine.apply(&p, &ApplyOptions::default()).unwrap();
    fx.backend.set_appx_offline(true);
    let rb_err = engine
        .rollback(RollbackTarget::Last, false)
        .expect_err("offline Appx restore must fail clearly");
    assert!(matches!(rb_err, CoreError::RollbackFailed { .. }));
}
