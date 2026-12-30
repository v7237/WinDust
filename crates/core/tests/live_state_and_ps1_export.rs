use std::fs;

use windust_catalog::{
    AppCategory, AppEntry, AutostartSpec, Catalog, CatalogTrustState, GitHubReleaseSource,
    IfeoCapability, InstallKind, SCHEMA_VERSION, Tier, TweakId, WinGetSource,
};
use windust_core::{
    ApplyOptions, Engine, LiveItemState, PlanOptions, PlanSource, WinDustPaths,
    export_plan_to_powershell, inspect_live_state, inspect_live_state_with_probes,
};
use windust_winops::mock::MockSystemBackend;
use windust_winops::{
    InstallProbe, RegHive, RegValue, RegistryKeySpec, ServiceStartType, ServiceState,
    all_optimizations, find_optimization,
};

struct LiveExportFixture {
    _tmp: tempfile::TempDir,
    paths: WinDustPaths,
    backend: MockSystemBackend,
    catalog: Catalog,
    sniffnet_url: String,
    sniffnet_sha: String,
    hybrid_url: String,
    hybrid_sha: String,
}

impl LiveExportFixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = WinDustPaths::from_home(tmp.path().join("WinDust"));
        let backend = MockSystemBackend::new();

        let sniffnet_url =
            "https://github.com/GyulyVGC/sniffnet/releases/download/v1.3.2/sniffnet.zip".to_owned();
        let sniffnet_sha =
            backend.register_download_bytes(&sniffnet_url, b"mock-sniffnet-zip-payload".to_vec());

        let hybrid_url =
            "https://github.com/example/hybrid/releases/download/v1.0.0/hybrid.exe".to_owned();
        let hybrid_sha =
            backend.register_download_bytes(&hybrid_url, b"mock-hybrid-exe-payload".to_vec());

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
                    stack: "C".to_owned(),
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
                    impact_note: "Traffic inspection".to_owned(),
                    replaces: None,
                    winget: None,
                    github_release: Some(GitHubReleaseSource {
                        repo: "GyulyVGC/sniffnet".to_owned(),
                        tag: "v1.3.2".to_owned(),
                        url: sniffnet_url.clone(),
                        sha256: sniffnet_sha.clone(),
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
                    id: "hybrid-exe".to_owned(),
                    name: "Hybrid Portable".to_owned(),
                    description: "Portable exe tool".to_owned(),
                    tier: Tier::Stable,
                    category: AppCategory::HardwareUtility,
                    homepage: "https://github.com/example/hybrid".to_owned(),
                    license: "MIT".to_owned(),
                    author: "Example".to_owned(),
                    github_repo: Some("example/hybrid".to_owned()),
                    github_stars: None,
                    stack: "Rust".to_owned(),
                    rank: 1,
                    impact_note: "Fast utility".to_owned(),
                    replaces: None,
                    winget: None,
                    github_release: Some(GitHubReleaseSource {
                        repo: "example/hybrid".to_owned(),
                        tag: "v1.0.0".to_owned(),
                        url: hybrid_url.clone(),
                        sha256: hybrid_sha.clone(),
                        install_kind: InstallKind::PortableExe,
                        executable: "bin\\hybrid.exe".to_owned(),
                    }),
                    suggests_default_apps: false,
                    autostart: None,
                    ifeo: Some(IfeoCapability {
                        target_exe: "taskmgr.exe".to_owned(),
                        launcher_executable: "bin\\hybrid.exe".to_owned(),
                        supports_argv1_passthrough: true,
                    }),
                },
            ],
            profiles: Vec::new(),
        };

        Self {
            _tmp: tmp,
            paths,
            backend,
            catalog,
            sniffnet_url,
            sniffnet_sha,
            hybrid_url,
            hybrid_sha,
        }
    }

    fn engine(&self) -> Engine<'_> {
        Engine::new(&self.backend, &self.catalog, self.paths.clone())
    }
}

#[test]
fn inspect_live_state_classifies_all_four_states_and_is_strictly_read_only() {
    let fixture = LiveExportFixture::new();
    let engine = fixture.engine();

    // Mark "everything" preexisting so app_probes exercises Preexisting vs NotInstalled.
    fixture.backend.mark_app_preexisting("everything");

    // Apply a WinDust session containing:
    // - privacy_telemetry_basic (will remain WinDustApplied)
    // - ai_windows_copilot (will be drifted externally -> Drifted)
    // - svc_diagtrack_disable (will remain WinDustApplied)
    // - svc_wersvc_disable (will be drifted externally -> Drifted)
    let plan = engine
        .plan(
            &PlanSource::Custom {
                name: "live-state-test".to_owned(),
                apps: Vec::new(),
                tweaks: Vec::new(),
                optimizations: vec![
                    "privacy_telemetry_basic".to_owned(),
                    "ai_windows_copilot".to_owned(),
                    "svc_diagtrack_disable".to_owned(),
                    "svc_wersvc_disable".to_owned(),
                ],
                ifeo_taskmgr_app: None,
            },
            &PlanOptions {
                skip_restore_point: true,
                ..PlanOptions::default()
            },
        )
        .expect("build plan");

    let apply_report = engine
        .apply(&plan, &ApplyOptions::default())
        .expect("apply plan");
    let expected_session_id = apply_report.session_id.expect("apply session id");

    // Introduce external drift on ai_windows_copilot (reset value to 0) and WerSvc (re-enabled).
    let copilot_opt = find_optimization("ai_windows_copilot").expect("copilot opt");
    if let windust_winops::OptimizationAction::Registry(entries) = copilot_opt.action {
        fixture
            .backend
            .seed_registry(&entries[0].key, RegValue::Dword(0));
    }
    fixture.backend.set_service_state(
        "WerSvc",
        ServiceState {
            start_type: ServiceStartType::Manual,
            running: true,
        },
    );

    // Seed external UserCustom settings (NOT managed by WinDust journal):
    // 1. Full desired match: shell_show_file_extensions (HideFileExt = 0)
    let hide_ext_key = RegistryKeySpec {
        hive: RegHive::Hkcu,
        path: r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced".to_owned(),
        name: "HideFileExt".to_owned(),
    };
    fixture
        .backend
        .seed_registry(&hide_ext_key, RegValue::Dword(0));

    // 2. Partial desired match on multi-entry optimization: perf_disable_gamedvr (only 1 of 3 set)
    let gamedvr_opt = find_optimization("perf_disable_gamedvr").expect("gamedvr opt");
    if let windust_winops::OptimizationAction::Registry(entries) = gamedvr_opt.action {
        fixture
            .backend
            .seed_registry(&entries[0].key, entries[0].desired.clone());
    }

    // 3. Policy key set to a non-desired custom value outside WinDust:
    //    net_delivery_optimization_off (DODownloadMode = 2 instead of desired 0)
    let dodownload_key = RegistryKeySpec {
        hive: RegHive::Hklm,
        path: r"SOFTWARE\Policies\Microsoft\Windows\DeliveryOptimization".to_owned(),
        name: "DODownloadMode".to_owned(),
    };
    fixture
        .backend
        .seed_registry(&dodownload_key, RegValue::Dword(2));

    // 4. Service already disabled outside WinDust: SysMain -> UserCustom
    fixture.backend.set_service_state(
        "SysMain",
        ServiceState {
            start_type: ServiceStartType::Disabled,
            running: false,
        },
    );

    // 5. Stock Windows default non-absent value: MenuShowDelay = "400" -> MUST stay WindowsDefault!
    let menu_delay_key = RegistryKeySpec {
        hive: RegHive::Hkcu,
        path: r"Control Panel\Desktop".to_owned(),
        name: "MenuShowDelay".to_owned(),
    };
    fixture
        .backend
        .seed_registry(&menu_delay_key, RegValue::String("400".to_owned()));

    // Capture full backend & journal state BEFORE calling inspect_live_state.
    let backend_before = fixture.backend.snapshot();
    let journal_entries_before: Vec<_> = fs::read_dir(&fixture.paths.journal)
        .expect("read journal dir")
        .map(|entry| {
            let path = entry.expect("dir entry").path();
            let content = fs::read(&path).expect("read journal file");
            (path, content)
        })
        .collect();

    let snapshot = inspect_live_state(
        &fixture.backend,
        &fixture.catalog,
        &fixture.paths,
        engine.journal(),
        CatalogTrustState::Embedded,
    )
    .expect("inspect live state");

    // Verify ZERO OS mutations and ZERO journal mutations.
    assert_eq!(fixture.backend.snapshot(), backend_before);
    let journal_entries_after: Vec<_> = fs::read_dir(&fixture.paths.journal)
        .expect("read journal dir after")
        .map(|entry| {
            let path = entry.expect("dir entry").path();
            let content = fs::read(&path).expect("read journal file after");
            (path, content)
        })
        .collect();
    assert_eq!(journal_entries_after, journal_entries_before);

    // Verify all 71 granular optimizations (Tier 0 + Tier 1) are inspected and catalog metadata matches.
    assert_eq!(snapshot.optimizations.len(), all_optimizations().len());
    assert_eq!(snapshot.optimizations.len(), 71);
    assert_eq!(snapshot.catalog_trust, CatalogTrustState::Embedded);
    assert_eq!(
        snapshot.active_apply_session_id.as_deref(),
        Some(expected_session_id.as_str())
    );

    // WinDustApplied (registry + service)
    assert_eq!(
        snapshot.optimization_state("privacy_telemetry_basic"),
        Some(LiveItemState::WinDustApplied)
    );
    assert_eq!(
        snapshot.optimization_state("svc_diagtrack_disable"),
        Some(LiveItemState::WinDustApplied)
    );

    // Drifted (registry + service)
    assert_eq!(
        snapshot.optimization_state("ai_windows_copilot"),
        Some(LiveItemState::Drifted)
    );
    assert!(
        snapshot.optimizations["ai_windows_copilot"]
            .detail
            .contains("Drifted")
    );
    assert_eq!(
        snapshot.optimization_state("svc_wersvc_disable"),
        Some(LiveItemState::Drifted)
    );
    assert!(
        snapshot.optimizations["svc_wersvc_disable"]
            .detail
            .contains("drifted")
    );

    // UserCustom (exact match, partial match, policy custom value, disabled service)
    assert_eq!(
        snapshot.optimization_state("shell_show_file_extensions"),
        Some(LiveItemState::UserCustom)
    );
    assert!(
        snapshot.optimizations["shell_show_file_extensions"]
            .detail
            .contains("HideFileExt")
    );
    assert_eq!(
        snapshot.optimization_state("perf_disable_gamedvr"),
        Some(LiveItemState::UserCustom)
    );
    assert!(
        snapshot.optimizations["perf_disable_gamedvr"]
            .detail
            .contains("Partially configured")
    );
    assert_eq!(
        snapshot.optimization_state("net_delivery_optimization_off"),
        Some(LiveItemState::UserCustom)
    );
    assert!(
        snapshot.optimizations["net_delivery_optimization_off"]
            .detail
            .contains("DODownloadMode")
    );
    assert_eq!(
        snapshot.optimization_state("svc_sysmain_disable"),
        Some(LiveItemState::UserCustom)
    );

    // WindowsDefault (both stock non-absent value and untouched absent values)
    assert_eq!(
        snapshot.optimization_state("shell_menu_show_delay"),
        Some(LiveItemState::WindowsDefault)
    );
    assert_eq!(
        snapshot.optimization_state("privacy_advertising_id"),
        Some(LiveItemState::WindowsDefault)
    );
    assert_eq!(
        snapshot.optimization_state("svc_wsearch_disable"),
        Some(LiveItemState::WindowsDefault)
    );

    // All 4 classifications present simultaneously.
    assert!(snapshot.count_by_state(LiveItemState::WinDustApplied) >= 2);
    assert!(snapshot.count_by_state(LiveItemState::Drifted) >= 2);
    assert!(snapshot.count_by_state(LiveItemState::UserCustom) >= 4);
    assert!(snapshot.count_by_state(LiveItemState::WindowsDefault) >= 40);

    // App probes populated when inspect_live_state is called.
    assert_eq!(snapshot.app_probes.len(), fixture.catalog.apps.len());
    assert!(matches!(
        snapshot.app_probe("everything"),
        Some(InstallProbe::Preexisting { .. })
    ));
    assert_eq!(
        snapshot.app_probe("sniffnet"),
        Some(&InstallProbe::NotInstalled)
    );

    // Optimization-only fast scan via inspect_live_state_with_probes(..., false) leaves app_probes empty.
    let fast_snapshot = inspect_live_state_with_probes(
        &fixture.backend,
        &fixture.catalog,
        &fixture.paths,
        engine.journal(),
        CatalogTrustState::Embedded,
        false,
    )
    .expect("fast inspect");
    assert_eq!(fast_snapshot.optimizations.len(), all_optimizations().len());
    assert!(fast_snapshot.app_probes.is_empty());

    // Engine delegation matches directly.
    let via_engine = engine
        .inspect_live_state(CatalogTrustState::Embedded)
        .expect("engine inspect_live_state");
    assert_eq!(via_engine.optimizations, snapshot.optimizations);
    assert_eq!(via_engine.app_probes, snapshot.app_probes);
}

#[test]
fn inspect_live_state_does_not_create_journal_directory_on_clean_machine() {
    let fixture = LiveExportFixture::new();
    let engine = fixture.engine();

    // Seed Windows default HideFileExt = 1 (stock Windows behavior) -> must remain WindowsDefault.
    let hide_ext_key = RegistryKeySpec {
        hive: RegHive::Hkcu,
        path: r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced".to_owned(),
        name: "HideFileExt".to_owned(),
    };
    fixture
        .backend
        .seed_registry(&hide_ext_key, RegValue::Dword(1));

    assert!(!fixture.paths.home.exists());
    assert!(!fixture.paths.journal.exists());

    let snapshot = engine
        .inspect_live_state(CatalogTrustState::Embedded)
        .expect("clean inspect");

    assert!(!fixture.paths.home.exists());
    assert!(!fixture.paths.journal.exists());
    assert_eq!(snapshot.active_apply_session_id, None);
    assert_eq!(
        snapshot.optimization_state("shell_show_file_extensions"),
        Some(LiveItemState::WindowsDefault)
    );
    assert_eq!(
        snapshot.count_by_state(LiveItemState::WindowsDefault),
        all_optimizations().len()
    );
}

#[test]
fn export_plan_to_powershell_admin_plan_is_deterministic_plain_and_complete() {
    let fixture = LiveExportFixture::new();
    let engine = fixture.engine();

    let plan = engine
        .plan(
            &PlanSource::Custom {
                name: "full-audit-plan".to_owned(),
                apps: vec![
                    "everything".to_owned(),
                    "sniffnet".to_owned(),
                    "hybrid-exe".to_owned(),
                ],
                tweaks: vec![TweakId::IfeoTaskmgr],
                optimizations: vec![
                    "svc_wsearch_disable".to_owned(),
                    "privacy_telemetry_basic".to_owned(),
                    "shell_classic_context_menu".to_owned(),
                    "shell_menu_show_delay".to_owned(),
                ],
                ifeo_taskmgr_app: Some("hybrid-exe".to_owned()),
            },
            &PlanOptions {
                skip_restore_point: false,
                ..PlanOptions::default()
            },
        )
        .expect("build admin plan");
    assert!(plan.requires_admin);

    let script_a = export_plan_to_powershell(&plan, &fixture.catalog);
    let script_b = engine.export_plan_ps1(&plan);

    // 100% deterministic byte-for-byte output.
    assert_eq!(script_a, script_b);

    // Required headers & admin directive.
    assert!(script_a.starts_with("#Requires -Version 5.1\n#Requires -RunAsAdministrator\n"));
    assert!(script_a.contains("Profile: full-audit-plan"));
    assert!(script_a.contains(&format!("# Steps: {}", plan.steps.len())));

    // Restore point (best-effort try/catch).
    assert!(script_a.contains(
        "Checkpoint-Computer -Description 'WinDust before applying ''full-audit-plan'''"
    ));
    assert!(script_a.contains("Write-Warning \"Restore point skipped (best-effort)"));

    // WinGet install with exact flags and 0x8A15002B / -1978335189 handling.
    assert!(script_a.contains(
        "winget install --id voidtools.Everything --exact --source winget --silent --accept-package-agreements --accept-source-agreements"
    ));
    assert!(script_a.contains("0x8A15002B"));
    assert!(script_a.contains("-1978335189"));

    // GitHub Releases portable apps: URL, pinned 64-hex SHA-256, mandatory Get-FileHash BEFORE extract/copy.
    assert!(script_a.contains(&fixture.sniffnet_url));
    assert!(script_a.contains(&fixture.sniffnet_sha));
    assert!(script_a.contains(&fixture.hybrid_url));
    assert!(script_a.contains(&fixture.hybrid_sha));
    let hash_idx = script_a
        .find("Get-FileHash -LiteralPath $downloadPath -Algorithm SHA256")
        .expect("Get-FileHash present");
    let extract_idx = script_a
        .find("Expand-Archive -LiteralPath $downloadPath -DestinationPath $installDir -Force")
        .expect("Expand-Archive present");
    let copy_idx = script_a
        .find("Copy-Item -LiteralPath $downloadPath -Destination $targetExe -Force")
        .expect("Copy-Item present");
    assert!(hash_idx < extract_idx);
    assert!(hash_idx < copy_idx);

    // Safe Services (WSearch + Everything note).
    assert!(script_a.contains("Set-Service -Name 'WSearch' -StartupType Disabled"));
    assert!(script_a.contains("Stop-Service -Name 'WSearch'"));
    assert!(script_a.contains("WSearch note:"));
    assert!(script_a.contains("everything"));

    // Registry policies (HKLM DWord, HKCU String, and `(Default)` empty-name handling).
    assert!(script_a.contains(
        "New-Item -Path 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\DataCollection' -Force | Out-Null"
    ));
    assert!(script_a.contains(
        "Set-ItemProperty -Path 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\DataCollection' -Name 'AllowTelemetry' -Value 1 -Type DWord"
    ));
    assert!(script_a.contains(
        "Set-ItemProperty -Path 'HKCU:\\Control Panel\\Desktop' -Name 'MenuShowDelay' -Value '20' -Type String"
    ));
    assert!(script_a.contains(
        "Set-ItemProperty -Path 'HKCU:\\Software\\Classes\\CLSID\\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\\InprocServer32' -Name '(Default)' -Value '' -Type String"
    ));

    // Autostart with quoted executable path under HKCU Run.
    assert!(script_a.contains("HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run"));
    assert!(script_a.contains("$autostartCmd = '\"' + $autostartExe + '\" --minimized'"));
    assert!(script_a.contains("-Name 'WinDustSniffnet' -Value $autostartCmd -Type String"));

    // IFEO opt-in redirection with quoted path.
    assert!(script_a.contains(
        "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Image File Execution Options\\taskmgr.exe"
    ));
    assert!(script_a.contains("$ifeoDebugger = '\"' + $ifeoLauncher + '\"'"));

    // STRICT INVARIANT: ZERO obfuscation, ZERO -EncodedCommand, ZERO Base64 loaders.
    let lower = script_a.to_ascii_lowercase();
    for forbidden in [
        "-encodedcommand",
        "-enc ",
        "frombase64string",
        "invoke-expression",
        "iex ",
        "iex(",
    ] {
        assert!(
            !lower.contains(forbidden),
            "exported script must never contain obfuscated construct '{forbidden}'"
        );
    }
}

#[test]
fn export_plan_to_powershell_omits_admin_requires_for_user_only_plan() {
    let fixture = LiveExportFixture::new();
    let engine = fixture.engine();

    // HKCU-only optimization + skip_restore_point => requires_admin == false.
    let plan = engine
        .plan(
            &PlanSource::Custom {
                name: "user-only-plan".to_owned(),
                apps: vec!["everything".to_owned()],
                tweaks: Vec::new(),
                optimizations: vec!["shell_show_file_extensions".to_owned()],
                ifeo_taskmgr_app: None,
            },
            &PlanOptions {
                skip_restore_point: true,
                ..PlanOptions::default()
            },
        )
        .expect("build user-only plan");
    assert!(!plan.requires_admin);

    let script = export_plan_to_powershell(&plan, &fixture.catalog);
    assert!(script.starts_with("#Requires -Version 5.1\n"));
    assert!(!script.contains("#Requires -RunAsAdministrator"));
    assert!(script.contains("# Elevation required: No (Standard User)"));
    assert!(script.contains(
        "Set-ItemProperty -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced' -Name 'HideFileExt' -Value 0 -Type DWord"
    ));
}
