use std::collections::BTreeMap;

use windust_catalog::{
    AppCategory, AppEntry, AutostartSpec, Catalog, GitHubReleaseSource, IfeoCapability,
    InstallKind, ProfileDef, SCHEMA_VERSION, Tier, TweakId, UserProfileFile, WinGetSource,
};
use windust_core::{
    ApplyOptions, CheckSeverity, CoreError, DriftItem, Engine, JournalEntry, PlanOptions,
    PlanSource, PlanStep, PreflightOptions, ResolvedProvider, RollbackTarget, SessionKind,
    SessionStatus, WinDustPaths,
};
use windust_winops::ifeo::ifeo_debugger_key;
use windust_winops::mock::{
    MockDownloadBehavior, MockFaultRule, MockSystemBackend, NormalizedRegKey,
};
use windust_winops::policies::{CHROME_POLICY_PATH, EDGE_POLICY_PATH};
use windust_winops::{
    InstallProbe, RegHive, RegValue, RegistryKeySpec, RestorePointOutcome, ServiceStartType,
    ServiceState, SystemBackend, WinOpsError,
};

struct TestFixture {
    _tmp: tempfile::TempDir,
    paths: WinDustPaths,
    backend: MockSystemBackend,
    catalog: Catalog,
    sniffnet_url: String,
}

impl TestFixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = WinDustPaths::from_home(tmp.path().join("WinDust"));
        let backend = MockSystemBackend::new();

        let sniffnet_url =
            "https://github.com/GyulyVGC/sniffnet/releases/download/v1.3.2/sniffnet.zip".to_owned();
        let sniffnet_sha =
            backend.register_download_bytes(&sniffnet_url, b"mock-sniffnet-portable-zip".to_vec());

        let argus_url =
            "https://github.com/Ray-lea/Argus/releases/download/v0.9.0/argus-portable.zip"
                .to_owned();
        let argus_sha =
            backend.register_download_bytes(&argus_url, b"mock-argus-portable-zip".to_vec());

        let hybrid_url =
            "https://github.com/example/hybrid/releases/download/v1.0.0/hybrid.exe".to_owned();
        let hybrid_sha =
            backend.register_download_bytes(&hybrid_url, b"mock-hybrid-portable-exe".to_vec());

        let catalog = Catalog {
            schema_version: SCHEMA_VERSION,
            apps: vec![
                AppEntry {
                    id: "everything".to_owned(),
                    name: "Everything (1.4 estable)".to_owned(),
                    description: "Instant file search".to_owned(),
                    tier: Tier::Stable,
                    category: AppCategory::Search,
                    homepage: "https://www.voidtools.com".to_owned(),
                    license: "MIT".to_owned(),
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
                    category: AppCategory::Viewer,
                    homepage: "https://www.sumatrapdfreader.org".to_owned(),
                    license: "GPL-3.0".to_owned(),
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
                    category: AppCategory::Network,
                    homepage: "https://github.com/GyulyVGC/sniffnet".to_owned(),
                    license: "MIT".to_owned(),
                    replaces: None,
                    winget: None,
                    github_release: Some(GitHubReleaseSource {
                        repo: "GyulyVGC/sniffnet".to_owned(),
                        tag: "v1.3.2".to_owned(),
                        url: sniffnet_url.clone(),
                        sha256: sniffnet_sha,
                        install_kind: InstallKind::PortableZip,
                        executable: "sniffnet.exe".to_owned(),
                    }),
                    suggests_default_apps: false,
                    autostart: Some(AutostartSpec {
                        run_value_name: "WinDustSniffnet".to_owned(),
                        relative_executable: "sniffnet.exe".to_owned(),
                        args: vec!["--minimized".to_owned()],
                    }),
                    ifeo: None,
                },
                AppEntry {
                    id: "argus".to_owned(),
                    name: "Argus".to_owned(),
                    description: "Rust Task Manager".to_owned(),
                    tier: Tier::Experimental,
                    category: AppCategory::System,
                    homepage: "https://github.com/Ray-lea/Argus".to_owned(),
                    license: "MIT".to_owned(),
                    replaces: Some("Task Manager".to_owned()),
                    winget: None,
                    github_release: Some(GitHubReleaseSource {
                        repo: "Ray-lea/Argus".to_owned(),
                        tag: "v0.9.0".to_owned(),
                        url: argus_url,
                        sha256: argus_sha,
                        install_kind: InstallKind::PortableZip,
                        executable: "argus.exe".to_owned(),
                    }),
                    suggests_default_apps: false,
                    autostart: None,
                    ifeo: Some(IfeoCapability {
                        target_exe: "taskmgr.exe".to_owned(),
                        launcher_executable: "argus-taskmgr-launcher.exe".to_owned(),
                        supports_argv1_passthrough: true,
                    }),
                },
                AppEntry {
                    id: "hybrid-tool".to_owned(),
                    name: "Hybrid Tool".to_owned(),
                    description: "Supports WinGet and GitHub Release fallback".to_owned(),
                    tier: Tier::Stable,
                    category: AppCategory::Utility,
                    homepage: "https://github.com/example/hybrid".to_owned(),
                    license: "MIT".to_owned(),
                    replaces: None,
                    winget: Some(WinGetSource {
                        id: "Example.HybridTool".to_owned(),
                        notes: None,
                    }),
                    github_release: Some(GitHubReleaseSource {
                        repo: "example/hybrid".to_owned(),
                        tag: "v1.0.0".to_owned(),
                        url: hybrid_url,
                        sha256: hybrid_sha,
                        install_kind: InstallKind::PortableExe,
                        executable: "hybrid.exe".to_owned(),
                    }),
                    suggests_default_apps: false,
                    autostart: None,
                    ifeo: None,
                },
                AppEntry {
                    id: "bad-ifeo-nopassthrough".to_owned(),
                    name: "Bad IFEO".to_owned(),
                    description: "Missing argv1 passthrough".to_owned(),
                    tier: Tier::Experimental,
                    category: AppCategory::System,
                    homepage: "https://github.com/example/bad".to_owned(),
                    license: "MIT".to_owned(),
                    replaces: None,
                    winget: Some(WinGetSource {
                        id: "Example.BadIfeo".to_owned(),
                        notes: None,
                    }),
                    github_release: None,
                    suggests_default_apps: false,
                    autostart: None,
                    ifeo: Some(IfeoCapability {
                        target_exe: "taskmgr.exe".to_owned(),
                        launcher_executable: "bad.exe".to_owned(),
                        supports_argv1_passthrough: false,
                    }),
                },
                AppEntry {
                    id: "bad-ifeo-explorer".to_owned(),
                    name: "Evil Explorer IFEO".to_owned(),
                    description: "Attempts to redirect explorer.exe".to_owned(),
                    tier: Tier::Experimental,
                    category: AppCategory::Shell,
                    homepage: "https://github.com/example/evil".to_owned(),
                    license: "MIT".to_owned(),
                    replaces: None,
                    winget: Some(WinGetSource {
                        id: "Example.EvilIfeo".to_owned(),
                        notes: None,
                    }),
                    github_release: None,
                    suggests_default_apps: false,
                    autostart: None,
                    ifeo: Some(IfeoCapability {
                        target_exe: "explorer.exe".to_owned(),
                        launcher_executable: "evil.exe".to_owned(),
                        supports_argv1_passthrough: true,
                    }),
                },
            ],
            profiles: vec![
                ProfileDef {
                    id: "safe-debloat".to_owned(),
                    name: "Safe Debloat".to_owned(),
                    description: "Policies only".to_owned(),
                    tier: Tier::Stable,
                    apps: vec![],
                    tweaks: vec![
                        TweakId::Win11Debloat,
                        TweakId::JustTheBrowserChrome,
                        TweakId::JustTheBrowserEdge,
                        TweakId::JustTheBrowserBrave,
                    ],
                    ifeo_taskmgr_app: None,
                },
                ProfileDef {
                    id: "stable".to_owned(),
                    name: "Stable".to_owned(),
                    description: "Debloat + stable apps".to_owned(),
                    tier: Tier::Stable,
                    apps: vec![
                        "everything".to_owned(),
                        "sumatrapdf".to_owned(),
                        "sniffnet".to_owned(),
                    ],
                    tweaks: vec![
                        TweakId::Win11Debloat,
                        TweakId::JustTheBrowserChrome,
                        TweakId::JustTheBrowserEdge,
                        TweakId::WSearchDisable,
                    ],
                    ifeo_taskmgr_app: None,
                },
                ProfileDef {
                    id: "rust-edge".to_owned(),
                    name: "Rust Edge".to_owned(),
                    description: "Full stack including IFEO".to_owned(),
                    tier: Tier::Experimental,
                    apps: vec![
                        "everything".to_owned(),
                        "sumatrapdf".to_owned(),
                        "sniffnet".to_owned(),
                        "argus".to_owned(),
                    ],
                    tweaks: vec![
                        TweakId::Win11Debloat,
                        TweakId::JustTheBrowserChrome,
                        TweakId::JustTheBrowserEdge,
                        TweakId::WSearchDisable,
                        TweakId::IfeoTaskmgr,
                    ],
                    ifeo_taskmgr_app: Some("argus".to_owned()),
                },
            ],
        };

        Self {
            _tmp: tmp,
            paths,
            backend,
            catalog,
            sniffnet_url,
        }
    }

    fn engine(&self) -> Engine<'_> {
        Engine::new(&self.backend, &self.catalog, self.paths.clone())
    }
}

#[test]
fn dry_run_mutates_nothing_and_creates_no_journal_even_without_admin() {
    let fx = TestFixture::new();
    fx.backend.set_elevated(false);
    let initial = fx.backend.snapshot();
    let engine = fx.engine();

    let plan = engine
        .plan(
            &PlanSource::BuiltinProfile("rust-edge".to_owned()),
            &PlanOptions::default(),
        )
        .unwrap();
    assert!(plan.requires_admin);
    assert!(plan.suggests_default_apps);

    let report = engine
        .apply(
            &plan,
            &ApplyOptions {
                dry_run: true,
                ..ApplyOptions::default()
            },
        )
        .unwrap();

    assert!(report.dry_run);
    assert!(report.session_id.is_none());
    assert_eq!(report.steps_executed, 0);
    assert_eq!(fx.backend.snapshot(), initial);
    assert!(fx.backend.install_calls().is_empty());
    assert!(fx.backend.restore_point_calls().is_empty());
    assert!(!fx.paths.journal.exists());
    assert!(!fx.paths.cache.exists());
}

#[test]
fn prefetch_sha256_mismatch_and_network_error_abort_with_zero_os_mutations() {
    let fx = TestFixture::new();
    let initial = fx.backend.snapshot();
    let engine = fx.engine();

    // 1. Corrupt bytes for sniffnet so SHA-256 verification fails during prefetch.
    fx.backend.register_download_behavior(
        &fx.sniffnet_url,
        MockDownloadBehavior::Bytes(b"tampered-malicious-payload".to_vec()),
    );

    let plan = engine
        .plan(
            &PlanSource::BuiltinProfile("stable".to_owned()),
            &PlanOptions::default(),
        )
        .unwrap();

    let err = engine
        .apply(&plan, &ApplyOptions::default())
        .expect_err("SHA-256 mismatch must abort prefetch");
    assert!(matches!(
        err,
        CoreError::PrefetchFailed {
            ref app_id,
            source: WinOpsError::Sha256Mismatch { .. }
        } if app_id == "sniffnet"
    ));

    // ZERO OS mutations, ZERO restore points, ZERO journal files!
    assert_eq!(fx.backend.snapshot(), initial);
    assert!(fx.backend.install_calls().is_empty());
    assert!(fx.backend.restore_point_calls().is_empty());
    assert!(engine.journal().list_sessions().unwrap().is_empty());

    // 2. Network error during prefetch also aborts with ZERO OS mutations.
    fx.backend.register_download_behavior(
        &fx.sniffnet_url,
        MockDownloadBehavior::NetworkError("connection reset".to_owned()),
    );

    let err = engine
        .apply(&plan, &ApplyOptions::default())
        .expect_err("network error must abort prefetch");
    assert!(matches!(
        err,
        CoreError::PrefetchFailed {
            ref app_id,
            source: WinOpsError::DownloadRejected { .. }
        } if app_id == "sniffnet"
    ));
    assert_eq!(fx.backend.snapshot(), initial);
    assert!(fx.backend.install_calls().is_empty());
    assert!(engine.journal().list_sessions().unwrap().is_empty());
}

#[test]
fn full_apply_and_rollback_last_restores_exact_initial_state() {
    let fx = TestFixture::new();

    // Seed pre-existing registry value so we verify rollback restores prior value (not just deletes).
    let chrome_shopping = RegistryKeySpec {
        hive: RegHive::Hklm,
        path: CHROME_POLICY_PATH.to_owned(),
        name: "ShoppingListEnabled".to_owned(),
    };
    fx.backend
        .seed_registry(&chrome_shopping, RegValue::Dword(1));

    let initial = fx.backend.snapshot();
    let engine = fx.engine();

    let plan = engine
        .plan(
            &PlanSource::BuiltinProfile("rust-edge".to_owned()),
            &PlanOptions::default(),
        )
        .unwrap();

    // Verify strict deterministic step ordering.
    assert!(matches!(plan.steps[0], PlanStep::CreateRestorePoint { .. }));
    let first_install = plan
        .steps
        .iter()
        .position(|s| matches!(s, PlanStep::InstallApp { .. }))
        .unwrap();
    let ifeo_pos = plan
        .steps
        .iter()
        .position(|s| matches!(s, PlanStep::ApplyIfeo { .. }))
        .unwrap();
    let wsearch_pos = plan
        .steps
        .iter()
        .position(|s| matches!(s, PlanStep::ConfigureServiceWSearch { .. }))
        .unwrap();
    let policy_pos = plan
        .steps
        .iter()
        .position(|s| matches!(s, PlanStep::ApplyPolicies { .. }))
        .unwrap();
    let autostart_pos = plan
        .steps
        .iter()
        .position(|s| matches!(s, PlanStep::ConfigureAutostart { .. }))
        .unwrap();
    assert!(0 < first_install && first_install < ifeo_pos);
    assert!(ifeo_pos < wsearch_pos && wsearch_pos < policy_pos && policy_pos < autostart_pos);

    let applied = engine.apply(&plan, &ApplyOptions::default()).unwrap();
    assert_eq!(applied.status, SessionStatus::Applied);
    assert!(applied.session_id.is_some());
    assert!(applied.suggests_default_apps);
    assert_eq!(applied.prefetched_apps.len(), 2); // sniffnet + argus

    // Verify real mutations happened (quoted IFEO, quoted Autostart, disabled WSearch, policies).
    let ifeo_key = ifeo_debugger_key("taskmgr.exe").unwrap();
    let ifeo_val = fx.backend.registry().read_value(&ifeo_key).unwrap();
    match ifeo_val {
        Some(RegValue::String(s)) => {
            assert!(s.starts_with('"') && s.ends_with('"'));
            assert!(s.contains("argus-taskmgr-launcher.exe"));
        }
        other => panic!("unexpected IFEO value: {other:?}"),
    }

    let autostart_val = fx
        .backend
        .autostart()
        .read_run_entry("WinDustSniffnet")
        .unwrap()
        .unwrap();
    assert!(autostart_val.starts_with('"'));
    assert!(autostart_val.contains("sniffnet.exe\" --minimized"));

    assert_eq!(
        fx.backend.services().query_service("WSearch").unwrap(),
        ServiceState {
            start_type: ServiceStartType::Disabled,
            running: false,
        }
    );
    assert_eq!(
        fx.backend.registry().read_value(&chrome_shopping).unwrap(),
        Some(RegValue::Dword(0))
    );

    // Dry-run rollback must NOT mutate anything.
    let before_rb = fx.backend.snapshot();
    let rb_dry = engine.rollback(RollbackTarget::Last, true).unwrap();
    assert!(rb_dry.dry_run);
    assert_eq!(fx.backend.snapshot(), before_rb);

    // Real rollback --last must restore 100% of initial state!
    let rb = engine.rollback(RollbackTarget::Last, false).unwrap();
    assert!(!rb.dry_run);
    assert_eq!(
        rb.reverted_sessions,
        vec![applied.session_id.clone().unwrap()]
    );
    assert_eq!(fx.backend.snapshot(), initial);

    // Session is now RolledBack; second apply reuses cached artifacts!
    let session = engine
        .journal()
        .load_session(applied.session_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(session.status, SessionStatus::RolledBack);

    let applied_again = engine.apply(&plan, &ApplyOptions::default()).unwrap();
    assert!(applied_again.prefetched_apps.is_empty());
    assert_eq!(applied_again.reused_cached_apps.len(), 2);

    // rollback --all restores 100% initial state again.
    engine.rollback(RollbackTarget::All, false).unwrap();
    assert_eq!(fx.backend.snapshot(), initial);
}

#[test]
fn preexisting_apps_and_winget_0x8a15002b_are_never_uninstalled_on_rollback() {
    let fx = TestFixture::new();
    // `everything` detected as preexisting on probe.
    fx.backend.mark_app_preexisting("everything");
    // `sumatrapdf` appears absent on probe but WinGet returns 0x8A15002B at install time.
    fx.backend
        .mark_winget_already_present_at_install("sumatrapdf");

    let initial = fx.backend.snapshot();
    let engine = fx.engine();

    let plan = engine
        .plan(
            &PlanSource::BuiltinProfile("stable".to_owned()),
            &PlanOptions::default(),
        )
        .unwrap();
    let applied = engine.apply(&plan, &ApplyOptions::default()).unwrap();
    assert_eq!(applied.status, SessionStatus::Applied);

    // Verify journal marked both preexisting=true.
    let session = engine
        .journal()
        .load_session(applied.session_id.as_deref().unwrap())
        .unwrap();
    let pkg_flags: BTreeMap<String, bool> = session
        .entries
        .iter()
        .filter_map(|e| match e {
            JournalEntry::PackageInstall {
                app_id,
                preexisting,
                ..
            } => Some((app_id.clone(), *preexisting)),
            _ => None,
        })
        .collect();
    assert_eq!(pkg_flags.get("everything"), Some(&true));
    assert_eq!(pkg_flags.get("sumatrapdf"), Some(&true));
    assert_eq!(pkg_flags.get("sniffnet"), Some(&false));

    let rb = engine.rollback(RollbackTarget::Last, false).unwrap();
    assert!(rb.skipped_preexisting.contains(&"everything".to_owned()));
    assert!(rb.skipped_preexisting.contains(&"sumatrapdf".to_owned()));

    // ONLY sniffnet may be uninstalled; neither everything nor sumatrapdf!
    let uninstalls = fx.backend.uninstall_calls();
    assert_eq!(uninstalls, vec!["sniffnet".to_owned()]);
    assert_eq!(fx.backend.snapshot(), initial);
}

#[test]
fn best_effort_restore_point_skip_logs_warning_and_never_aborts_or_rolls_back() {
    let fx = TestFixture::new();
    fx.backend
        .set_restore_point_outcome(RestorePointOutcome::SkippedBestEffort {
            reason: "24h System Restore cooldown active".to_owned(),
        });

    let engine = fx.engine();
    let plan = engine
        .plan(
            &PlanSource::BuiltinProfile("safe-debloat".to_owned()),
            &PlanOptions::default(),
        )
        .unwrap();

    let applied = engine.apply(&plan, &ApplyOptions::default()).unwrap();
    assert_eq!(applied.status, SessionStatus::Applied);
    assert!(
        applied
            .warnings
            .iter()
            .any(|w| w.contains("24h System Restore cooldown"))
    );

    let session = engine
        .journal()
        .load_session(applied.session_id.as_deref().unwrap())
        .unwrap();
    assert!(matches!(
        session.entries.first(),
        Some(JournalEntry::RestorePoint { created: false, .. })
    ));
}

#[test]
fn partial_failure_auto_rollbacks_and_keep_partial_recovers_on_subsequent_rollback() {
    // Part A: default mode triggers automatic LIFO rollback restoring 100% initial state.
    {
        let fx = TestFixture::new();
        let initial = fx.backend.snapshot();
        // Inject one-shot failure on mutation #4 (after everything, sumatrapdf, sniffnet installed -> fails on WSearch).
        fx.backend.inject_fault(
            MockFaultRule::FailServiceOp {
                service_name: "WSearch".to_owned(),
                message: "simulated SCM transient error".to_owned(),
            },
            true,
        );

        let engine = fx.engine();
        let plan = engine
            .plan(
                &PlanSource::BuiltinProfile("stable".to_owned()),
                &PlanOptions::default(),
            )
            .unwrap();

        let err = engine
            .apply(&plan, &ApplyOptions::default())
            .expect_err("injected SCM error should fail apply");
        match err {
            CoreError::ApplyFailed {
                auto_rolled_back,
                rollback_errors,
                session_id,
                ..
            } => {
                assert!(auto_rolled_back);
                assert!(rollback_errors.is_empty());
                let sess = engine.journal().load_session(&session_id).unwrap();
                assert_eq!(sess.status, SessionStatus::RolledBack);
            }
            other => panic!("unexpected error: {other:?}"),
        }

        // System state MUST be 100% identical to initial state!
        assert_eq!(fx.backend.snapshot(), initial);
    }

    // Part B: --keep-partial leaves PartialFailed and subsequent rollback cleans up 100%.
    {
        let fx = TestFixture::new();
        let initial = fx.backend.snapshot();
        fx.backend.inject_fault(
            MockFaultRule::FailRegistryWrite {
                key: NormalizedRegKey::from_spec(&RegistryKeySpec {
                    hive: RegHive::Hklm,
                    path: EDGE_POLICY_PATH.to_owned(),
                    name: "HubsSidebarEnabled".to_owned(),
                }),
                message: "injected registry failure".to_owned(),
            },
            true,
        );

        let engine = fx.engine();
        let plan = engine
            .plan(
                &PlanSource::BuiltinProfile("stable".to_owned()),
                &PlanOptions::default(),
            )
            .unwrap();

        let err = engine
            .apply(
                &plan,
                &ApplyOptions {
                    keep_partial: true,
                    ..ApplyOptions::default()
                },
            )
            .expect_err("injected registry error should fail apply");

        let session_id = match err {
            CoreError::ApplyFailed {
                auto_rolled_back,
                session_id,
                ..
            } => {
                assert!(!auto_rolled_back);
                session_id
            }
            other => panic!("unexpected error: {other:?}"),
        };

        let sess = engine.journal().load_session(&session_id).unwrap();
        assert_eq!(sess.status, SessionStatus::PartialFailed);
        // Partial mutations are still present prior to explicit rollback.
        assert_ne!(fx.backend.snapshot(), initial);

        // Subsequent rollback cleans up 100% of partial mutations!
        let rb = engine.rollback(RollbackTarget::Last, false).unwrap();
        assert_eq!(rb.reverted_sessions, vec![session_id.clone()]);
        assert_eq!(fx.backend.snapshot(), initial);

        let sess_after = engine.journal().load_session(&session_id).unwrap();
        assert_eq!(sess_after.status, SessionStatus::RolledBack);
    }
}

#[test]
fn granular_preflight_and_planner_guards() {
    let fx = TestFixture::new();
    let engine = fx.engine();

    // 1. WSearchDisable blocked when everything is neither in plan nor preexisting.
    let err = engine
        .plan(
            &PlanSource::Custom {
                name: "no-everything".to_owned(),
                apps: vec!["sniffnet".to_owned()],
                tweaks: vec![TweakId::WSearchDisable],
                ifeo_taskmgr_app: None,
            },
            &PlanOptions::default(),
        )
        .expect_err("WSearchDisable without everything must be rejected");
    assert!(matches!(err, CoreError::InvalidPlan(_)));

    // 2. WSearchDisable ALLOWED when everything is already preexisting!
    fx.backend.mark_app_preexisting("everything");
    let plan_with_preexisting = engine
        .plan(
            &PlanSource::Custom {
                name: "preexisting-everything".to_owned(),
                apps: vec![],
                tweaks: vec![TweakId::WSearchDisable],
                ifeo_taskmgr_app: None,
            },
            &PlanOptions {
                skip_restore_point: true,
            },
        )
        .unwrap();
    assert!(
        plan_with_preexisting
            .steps
            .iter()
            .any(|s| matches!(s, PlanStep::ConfigureServiceWSearch { .. }))
    );

    // 3. IFEO rejected when supports_argv1_passthrough == false or target == explorer.exe.
    assert!(
        engine
            .plan(
                &PlanSource::Custom {
                    name: "bad-ifeo-1".to_owned(),
                    apps: vec!["bad-ifeo-nopassthrough".to_owned()],
                    tweaks: vec![TweakId::IfeoTaskmgr],
                    ifeo_taskmgr_app: Some("bad-ifeo-nopassthrough".to_owned()),
                },
                &PlanOptions::default(),
            )
            .is_err()
    );
    assert!(
        engine
            .plan(
                &PlanSource::Custom {
                    name: "bad-ifeo-2".to_owned(),
                    apps: vec!["bad-ifeo-explorer".to_owned()],
                    tweaks: vec![TweakId::IfeoTaskmgr],
                    ifeo_taskmgr_app: Some("bad-ifeo-explorer".to_owned()),
                },
                &PlanOptions::default(),
            )
            .is_err()
    );

    // 4. HKCU/portable-only plan with skip_restore_point does NOT require Admin!
    fx.backend.set_elevated(false);
    let hkcu_plan = engine
        .plan(
            &PlanSource::Custom {
                name: "portable-only".to_owned(),
                apps: vec!["sniffnet".to_owned()],
                tweaks: vec![],
                ifeo_taskmgr_app: None,
            },
            &PlanOptions {
                skip_restore_point: true,
            },
        )
        .unwrap();
    assert!(!hkcu_plan.requires_admin);
    let status = engine.status().unwrap();
    assert!(status.preflight.is_ok());
    let applied = engine.apply(&hkcu_plan, &ApplyOptions::default()).unwrap();
    assert_eq!(applied.status, SessionStatus::Applied);
    // Rollback of HKCU/portable-only session ALSO succeeds without Admin!
    engine.rollback(RollbackTarget::Last, false).unwrap();

    // 5. HKLM/SCM/IFEO plan blocks when !is_elevated.
    let hklm_plan = engine
        .plan(
            &PlanSource::BuiltinProfile("safe-debloat".to_owned()),
            &PlanOptions::default(),
        )
        .unwrap();
    assert!(hklm_plan.requires_admin);
    let err = engine
        .apply(&hklm_plan, &ApplyOptions::default())
        .expect_err("HKLM plan must block without Admin");
    assert!(matches!(err, CoreError::PreflightBlocked(_)));

    // 6. Pending reboot blocks unless force_pending_reboot == true.
    fx.backend.set_elevated(true);
    fx.backend
        .set_pending_reboot(true, vec!["CBS\\RebootPending".to_owned()]);
    let err = engine
        .apply(&hklm_plan, &ApplyOptions::default())
        .expect_err("pending reboot must block by default");
    assert!(matches!(err, CoreError::PreflightBlocked(_)));

    let applied_forced = engine
        .apply(
            &hklm_plan,
            &ApplyOptions {
                force_pending_reboot: true,
                ..ApplyOptions::default()
            },
        )
        .unwrap();
    assert_eq!(applied_forced.status, SessionStatus::Applied);
    engine.rollback(RollbackTarget::Last, false).unwrap();
    fx.backend.set_pending_reboot(false, vec![]);

    // 7. Windows build < 22000 blocks.
    fx.backend.set_windows_build(19045);
    assert!(matches!(
        engine.apply(&hklm_plan, &ApplyOptions::default()),
        Err(CoreError::PreflightBlocked(_))
    ));
    fx.backend.set_windows_build(22631);

    // 8. Low disk space (< 512 MiB) blocks.
    fx.backend.set_free_disk_bytes(128 * 1024 * 1024);
    assert!(matches!(
        engine.apply(&hklm_plan, &ApplyOptions::default()),
        Err(CoreError::PreflightBlocked(_))
    ));
    fx.backend.set_free_disk_bytes(50 * 1024 * 1024 * 1024);

    // 9. WinGet unavailable: fallback to github_release yields Warn (passes); WinGet-only blocks!
    fx.backend.set_winget_available(false);
    let hybrid_plan = engine
        .plan(
            &PlanSource::Custom {
                name: "hybrid-fallback".to_owned(),
                apps: vec!["hybrid-tool".to_owned()],
                tweaks: vec![],
                ifeo_taskmgr_app: None,
            },
            &PlanOptions {
                skip_restore_point: true,
            },
        )
        .unwrap();
    assert!(matches!(
        hybrid_plan.steps[0],
        PlanStep::InstallApp {
            provider: ResolvedProvider::GitHubRelease,
            fallback_from_winget: true,
            winget_only_unavailable: false,
            ..
        }
    ));
    let pf_hybrid = engine.preflight(Some(&hybrid_plan), PreflightOptions::default());
    assert!(pf_hybrid.is_ok());
    assert!(
        pf_hybrid
            .checks
            .iter()
            .any(|c| c.id == "winget_availability" && c.severity == CheckSeverity::Warn)
    );

    let winget_only_plan = engine
        .plan(
            &PlanSource::Custom {
                name: "winget-only".to_owned(),
                apps: vec!["sumatrapdf".to_owned()],
                tweaks: vec![],
                ifeo_taskmgr_app: None,
            },
            &PlanOptions {
                skip_restore_point: true,
            },
        )
        .unwrap();
    let pf_blocked = engine.preflight(Some(&winget_only_plan), PreflightOptions::default());
    assert!(pf_blocked.has_blocking());
}

#[test]
fn doctor_detects_drift_repairs_as_repair_session_and_rollback_last_reverts_both_to_original_prior()
{
    let fx = TestFixture::new();

    // Seed an original pre-Apply registry value that will later be applied -> drifted -> repaired -> rolled back!
    let chrome_shopping = RegistryKeySpec {
        hive: RegHive::Hklm,
        path: CHROME_POLICY_PATH.to_owned(),
        name: "ShoppingListEnabled".to_owned(),
    };
    let edge_sidebar = RegistryKeySpec {
        hive: RegHive::Hklm,
        path: EDGE_POLICY_PATH.to_owned(),
        name: "HubsSidebarEnabled".to_owned(),
    };
    fx.backend
        .seed_registry(&chrome_shopping, RegValue::Dword(7));

    // Initial WSearch is Automatic + running.
    let initial = fx.backend.snapshot();
    let engine = fx.engine();

    // 1. Apply full rust-edge profile via UserProfileFile as well to test UserProfile planning.
    let user_profile = UserProfileFile {
        schema_version: SCHEMA_VERSION,
        name: "my-workstation".to_owned(),
        base_profile: Some("rust-edge".to_owned()),
        apps: vec![
            "everything".to_owned(),
            "sniffnet".to_owned(),
            "argus".to_owned(),
        ],
        tweaks: vec![
            TweakId::Win11Debloat,
            TweakId::JustTheBrowserChrome,
            TweakId::JustTheBrowserEdge,
            TweakId::WSearchDisable,
            TweakId::IfeoTaskmgr,
        ],
        ifeo_taskmgr_app: Some("argus".to_owned()),
    };

    let plan = engine
        .plan(
            &PlanSource::UserProfile(user_profile),
            &PlanOptions::default(),
        )
        .unwrap();
    let apply_report = engine.apply(&plan, &ApplyOptions::default()).unwrap();
    let apply_session_id = apply_report.session_id.clone().unwrap();
    let installs_after_apply = fx.backend.install_calls().len();

    // Doctor is clean immediately after apply (even without Admin!).
    fx.backend.set_elevated(false);
    let clean_doc = engine.doctor().unwrap();
    assert!(clean_doc.is_clean());
    assert_eq!(clean_doc.checked_sessions, 1);

    // 2. Simulate Windows Update drift:
    //    - WSearch changed to Manual + running (different from original Automatic!)
    //    - Edge HubsSidebarEnabled deleted
    //    - Chrome ShoppingListEnabled changed to 99 (different from both applied 0 and original 7!)
    //    - Managed sniffnet binary externally deleted
    fx.backend.set_service_state(
        "WSearch",
        ServiceState {
            start_type: ServiceStartType::Manual,
            running: true,
        },
    );
    fx.backend.remove_registry_directly(&edge_sidebar);
    fx.backend
        .seed_registry(&chrome_shopping, RegValue::Dword(99));
    fx.backend.simulate_missing_managed_binary("sniffnet");

    // 3. Doctor detects EXACTLY those 4 drifts in read-only mode without Admin!
    let drifted = engine.doctor().unwrap();
    assert_eq!(drifted.drift_count(), 4);
    assert!(drifted.requires_admin_to_fix);
    assert!(
        drifted
            .items
            .iter()
            .any(|d| matches!(d, DriftItem::Service { service, .. } if service == "WSearch"))
    );
    assert!(drifted.items.iter().any(
        |d| matches!(d, DriftItem::RegistryPolicy { key, .. } if key.name == "HubsSidebarEnabled")
    ));
    assert!(drifted.items.iter().any(
        |d| matches!(d, DriftItem::RegistryPolicy { key, .. } if key.name == "ShoppingListEnabled")
    ));
    assert!(
        drifted.items.iter().any(
            |d| matches!(d, DriftItem::ManagedAppMissing { app_id, .. } if app_id == "sniffnet")
        )
    );

    // doctor --fix without Admin must be blocked (0 mutations).
    assert!(matches!(
        engine.doctor_fix(false),
        Err(CoreError::PreflightBlocked(_))
    ));
    // doctor --fix --dry-run succeeds without Admin (0 mutations, 0 journal).
    let dry_fix = engine.doctor_fix(true).unwrap();
    assert!(dry_fix.dry_run);
    assert!(dry_fix.session_id.is_none());

    // 4. Elevated doctor --fix repairs ONLY the 4 drifted items and records SessionKind::Repair
    //    linked via parent_apply_session_id = Some(apply_session_id).
    fx.backend.set_elevated(true);
    let fix_report = engine.doctor_fix(false).unwrap();
    let repair_session_id = fix_report.session_id.clone().unwrap();
    assert_eq!(fix_report.repaired_count, 4);
    assert_eq!(
        fix_report.parent_apply_session_id.as_deref(),
        Some(apply_session_id.as_str())
    );

    // Intact apps (everything, argus) were NOT reinstalled; only missing sniffnet was reinstalled.
    assert_eq!(fx.backend.install_calls().len(), installs_after_apply + 1);
    assert_eq!(fx.backend.install_calls().last().unwrap().1, "sniffnet");

    // Inspect Repair journal metadata.
    let repair_session = engine.journal().load_session(&repair_session_id).unwrap();
    assert_eq!(repair_session.session_kind, SessionKind::Repair);
    assert_eq!(
        repair_session.parent_apply_session_id.as_deref(),
        Some(apply_session_id.as_str())
    );
    assert_eq!(repair_session.status, SessionStatus::Applied);

    // Doctor is clean again after fix!
    assert!(engine.doctor().unwrap().is_clean());

    // Status reflects both active sessions (Apply + Repair) and live managed apps.
    let status = engine.status().unwrap();
    assert_eq!(status.active_sessions.len(), 2);
    assert!(status.managed_apps.iter().any(
        |m| m.app_id == "sniffnet" && matches!(m.probe, InstallProbe::ManagedByWinDust { .. })
    ));

    // 5. CRITICAL INVARIANT: `rollback --last` MUST revert BOTH Repair AND Apply in LIFO order,
    //    restoring the EXACT ORIGINAL pre-Apply `prior` state!
    //    - WSearch -> Automatic + running (NOT Repair's Manual!)
    //    - Chrome ShoppingListEnabled -> Dword(7) (NOT Repair's 99!)
    //    - Edge HubsSidebarEnabled -> None
    //    - IFEO taskmgr.exe -> None
    //    - Autostart -> None
    //    - Managed apps uninstalled cleanly (without double-uninstall errors!)
    let rb = engine.rollback(RollbackTarget::Last, false).unwrap();
    assert_eq!(
        rb.reverted_sessions,
        vec![repair_session_id.clone(), apply_session_id.clone()]
    );
    assert_eq!(fx.backend.snapshot(), initial);

    // Verify both sessions are now RolledBack.
    assert_eq!(
        engine
            .journal()
            .load_session(&repair_session_id)
            .unwrap()
            .status,
        SessionStatus::RolledBack
    );
    assert_eq!(
        engine
            .journal()
            .load_session(&apply_session_id)
            .unwrap()
            .status,
        SessionStatus::RolledBack
    );
    assert!(engine.status().unwrap().active_sessions.is_empty());
}

#[test]
fn rollback_session_by_id_reverts_dependent_repairs_without_touching_earlier_apply() {
    let fx = TestFixture::new();
    let engine = fx.engine();

    // Apply #1: portable sniffnet only (no policies).
    let plan1 = engine
        .plan(
            &PlanSource::Custom {
                name: "apply-1".to_owned(),
                apps: vec!["sniffnet".to_owned()],
                tweaks: vec![],
                ifeo_taskmgr_app: None,
            },
            &PlanOptions {
                skip_restore_point: true,
            },
        )
        .unwrap();
    let apply1 = engine.apply(&plan1, &ApplyOptions::default()).unwrap();
    let apply1_id = apply1.session_id.unwrap();
    let snapshot_after_apply1 = fx.backend.snapshot();

    // Apply #2: safe-debloat policies.
    let plan2 = engine
        .plan(
            &PlanSource::BuiltinProfile("safe-debloat".to_owned()),
            &PlanOptions {
                skip_restore_point: true,
            },
        )
        .unwrap();
    let apply2 = engine.apply(&plan2, &ApplyOptions::default()).unwrap();
    let apply2_id = apply2.session_id.unwrap();

    // Drift an Edge policy and fix it -> creates Repair linked to apply2.
    let edge_sidebar = RegistryKeySpec {
        hive: RegHive::Hklm,
        path: EDGE_POLICY_PATH.to_owned(),
        name: "HubsSidebarEnabled".to_owned(),
    };
    fx.backend.remove_registry_directly(&edge_sidebar);
    let repair = engine.doctor_fix(false).unwrap();
    let repair_id = repair.session_id.unwrap();
    assert_eq!(
        repair.parent_apply_session_id.as_deref(),
        Some(apply2_id.as_str())
    );

    // Rollback by specific session ID (apply2) reverts repair + apply2, leaving apply1 intact!
    let rb = engine
        .rollback(RollbackTarget::Session(apply2_id.clone()), false)
        .unwrap();
    assert_eq!(rb.reverted_sessions, vec![repair_id, apply2_id]);
    assert_eq!(fx.backend.snapshot(), snapshot_after_apply1);

    // Apply #1 is still active and clean.
    let status = engine.status().unwrap();
    assert_eq!(status.active_sessions.len(), 1);
    assert_eq!(status.active_sessions[0].id, apply1_id);
}

#[test]
fn embedded_catalog_plans_all_builtin_profiles_and_dry_run_without_admin() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = WinDustPaths::from_home(tmp.path().join("WinDust"));
    let backend = MockSystemBackend::new();
    backend.set_elevated(false);

    let catalog = Catalog::load_embedded().expect("embedded catalog must load and validate");
    let engine = Engine::new(&backend, &catalog, paths);

    for profile_id in ["safe-debloat", "stable", "rust-edge"] {
        let plan = engine
            .plan(
                &PlanSource::BuiltinProfile(profile_id.to_owned()),
                &PlanOptions::default(),
            )
            .unwrap_or_else(|e| panic!("failed to plan embedded profile '{profile_id}': {e}"));
        assert!(plan.requires_admin);
        assert!(!plan.steps.is_empty());

        let dry = engine
            .apply(
                &plan,
                &ApplyOptions {
                    dry_run: true,
                    ..ApplyOptions::default()
                },
            )
            .unwrap();
        assert!(dry.dry_run);
        assert!(dry.session_id.is_none());
    }
}
