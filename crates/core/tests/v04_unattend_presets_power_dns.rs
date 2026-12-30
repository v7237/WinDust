use std::fs;
use std::path::PathBuf;

use tempfile::tempdir;
use windust_catalog::Catalog;
use windust_core::{
    AppPresetId, ApplyOptions, CheckSeverity, CoreError, DriftItem, Engine, JournalEntry,
    JournalSession, JournalStore, PlanOptions, PlanSource, PlanStep, PreflightOptions,
    PresetBaseDir, RollbackTarget, SessionKind, SessionStatus, UnattendConfig,
    UnattendWindustSource, WinDustPaths, apply_app_preset, export_plan_to_powershell,
    generate_autounattend_xml, preset_spec, resolve_preset_path, write_autounattend_xml,
};
use windust_winops::{
    DnsConfig, DnsPreset, MockFaultRule, MockSystemBackend, POWER_SCHEME_BALANCED_GUID,
    POWER_SCHEME_HIGH_PERFORMANCE_GUID, POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID, PowerSchemePreset,
    SystemBackend,
};

fn test_env() -> (tempfile::TempDir, WinDustPaths, Catalog, MockSystemBackend) {
    let dir = tempdir().expect("create tempdir");
    let paths = WinDustPaths::from_home(dir.path().join("windust_home"));
    let catalog = Catalog::load_embedded().expect("load embedded catalog");
    let backend = MockSystemBackend::new();
    (dir, paths, catalog, backend)
}

fn empty_custom_source(name: &str) -> PlanSource {
    PlanSource::Custom {
        name: name.to_owned(),
        apps: Vec::new(),
        tweaks: Vec::new(),
        optimizations: Vec::new(),
        ifeo_taskmgr_app: None,
    }
}

#[test]
fn autounattend_xml_structure_determinism_and_opt_in_hw_bypasses() {
    let base_cfg = UnattendConfig {
        username: "Alex".to_owned(),
        display_name: Some("Alex <Admin> & 'Dev' \"Ops\"".to_owned()),
        password: Some("P@ss&<1>\"'".to_owned()),
        ui_language: "es-ES".to_owned(),
        input_locale: "040a:0000040a".to_owned(),
        time_zone: "SA Pacific Standard Time".to_owned(),
        computer_name: "WORKSTATION-01".to_owned(),
        bypass_hw_checks: false,
        windust_source: UnattendWindustSource::EmbeddedProfile {
            profile_id: "safe-debloat".to_owned(),
        },
    };

    let xml_a = generate_autounattend_xml(&base_cfg).expect("generate xml");
    let xml_b = generate_autounattend_xml(&base_cfg).expect("deterministic xml");
    assert_eq!(xml_a, xml_b, "autounattend.xml must be 100% deterministic");

    // Required passes and OOBE/privacy settings.
    assert!(xml_a.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>"));
    assert!(xml_a.contains("<settings pass=\"windowsPE\">"));
    assert!(xml_a.contains("<settings pass=\"specialize\">"));
    assert!(xml_a.contains("<settings pass=\"oobeSystem\">"));
    assert!(xml_a.contains("<HideEULAPage>true</HideEULAPage>"));
    assert!(xml_a.contains("<HideOnlineAccountScreens>true</HideOnlineAccountScreens>"));
    assert!(xml_a.contains("<ProtectYourPC>3</ProtectYourPC>"));
    assert!(xml_a.contains("BypassNRO"));
    assert!(xml_a.contains("<ComputerName>WORKSTATION-01</ComputerName>"));
    assert!(xml_a.contains("<UILanguage>es-ES</UILanguage>"));
    assert!(xml_a.contains("<InputLocale>040a:0000040a</InputLocale>"));
    assert!(xml_a.contains("<TimeZone>SA Pacific Standard Time</TimeZone>"));
    assert!(xml_a.contains("<Name>Alex</Name>"));
    assert!(xml_a.contains("<Group>Administrators</Group>"));

    // Strict XML escaping of all 5 special characters (&, <, >, ", ').
    assert!(xml_a.contains(
        "<DisplayName>Alex &lt;Admin&gt; &amp; &apos;Dev&apos; &quot;Ops&quot;</DisplayName>"
    ));
    assert!(xml_a.contains("<Value>P@ss&amp;&lt;1&gt;&quot;&apos;</Value>"));
    assert!(!xml_a.contains("Alex <Admin>"));

    // Hardware bypasses MUST NOT appear unless explicitly opted in.
    for key in [
        "LabConfig",
        "BypassTPMCheck",
        "BypassSecureBootCheck",
        "BypassRAMCheck",
        "BypassStorageCheck",
        "BypassCPUCheck",
    ] {
        assert!(
            !xml_a.contains(key),
            "hardware bypass '{key}' must be absent when bypass_hw_checks=false"
        );
    }

    // Embedded USB profile FirstLogonCommand searches removable drives and runs plain PowerShell.
    assert!(xml_a.contains("<FirstLogonCommands>"));
    assert!(xml_a.contains(r"\windust.exe"));
    assert!(xml_a.contains(r"\WinDust\windust.exe"));
    assert!(xml_a.contains("apply --profile &apos;safe-debloat&apos; --non-interactive"));
    assert!(!xml_a.to_ascii_lowercase().contains("-encodedcommand"));
    assert!(!xml_a.to_ascii_lowercase().contains("-enc "));

    // Opt-in LabConfig hardware bypasses.
    let mut hw_cfg = base_cfg.clone();
    hw_cfg.bypass_hw_checks = true;
    let xml_hw = generate_autounattend_xml(&hw_cfg).expect("generate xml with hw bypasses");
    for key in [
        "LabConfig",
        "BypassTPMCheck",
        "BypassSecureBootCheck",
        "BypassRAMCheck",
        "BypassStorageCheck",
        "BypassCPUCheck",
    ] {
        assert!(
            xml_hw.contains(key),
            "expected LabConfig bypass '{key}' when bypass_hw_checks=true"
        );
    }

    // Never touch VBS/HVCI/Spectre or remove Edge.
    let lower = xml_hw.to_ascii_lowercase();
    assert!(!lower.contains("hypervisorlaunchtype"));
    assert!(!lower.contains("featureSettingsoverride".to_ascii_lowercase().as_str()));
    assert!(!lower.contains("remove-appxpackage"));
}

#[test]
fn autounattend_sha256_url_none_injection_rejection_and_atomic_write() {
    let sha = "a".repeat(64);
    let url_cfg = UnattendConfig {
        windust_source: UnattendWindustSource::Sha256Url {
            url: "https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe".to_owned(),
            sha256: sha.to_ascii_uppercase(),
            profile_id: None, // must default to "safe-debloat"
        },
        ..UnattendConfig::default()
    };

    let xml_url = generate_autounattend_xml(&url_cfg).expect("generate sha256 url xml");
    assert!(xml_url.contains("<FirstLogonCommands>"));
    assert!(xml_url.contains("Invoke-WebRequest"));
    assert!(
        xml_url.contains("https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe")
    );
    assert!(xml_url.contains("Get-FileHash"));
    assert!(xml_url.contains("-Algorithm SHA256"));
    assert!(xml_url.contains(&sha));
    assert!(xml_url.contains("apply --profile &apos;safe-debloat&apos; --non-interactive"));
    assert!(!xml_url.to_ascii_lowercase().contains("-encodedcommand"));

    // UnattendWindustSource::None omits FirstLogonCommands completely.
    let none_cfg = UnattendConfig {
        windust_source: UnattendWindustSource::None,
        ..UnattendConfig::default()
    };
    let xml_none = generate_autounattend_xml(&none_cfg).expect("generate none xml");
    assert!(!xml_none.contains("<FirstLogonCommands>"));

    // Injection & invalid config rejection.
    let bad_user = UnattendConfig {
        username: "user</Name><Evil/>".to_owned(),
        ..UnattendConfig::default()
    };
    assert!(matches!(
        generate_autounattend_xml(&bad_user),
        Err(CoreError::InvalidPlan(_))
    ));

    let bad_url = UnattendConfig {
        windust_source: UnattendWindustSource::Sha256Url {
            url: "https://evil.example.com/windust.exe".to_owned(),
            sha256: sha.clone(),
            profile_id: Some("safe-debloat".to_owned()),
        },
        ..UnattendConfig::default()
    };
    assert!(matches!(
        generate_autounattend_xml(&bad_url),
        Err(CoreError::InvalidPlan(_))
    ));

    let bad_sha = UnattendConfig {
        windust_source: UnattendWindustSource::Sha256Url {
            url: "https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe".to_owned(),
            sha256: "short".to_owned(),
            profile_id: None,
        },
        ..UnattendConfig::default()
    };
    assert!(matches!(
        generate_autounattend_xml(&bad_sha),
        Err(CoreError::InvalidPlan(_))
    ));

    // Atomic write to temp dir works and leaves no .tmp residue.
    let dir = tempdir().expect("tempdir");
    let dest = dir.path().join("usb_root").join("autounattend.xml");
    let written = write_autounattend_xml(&url_cfg, &dest).expect("write autounattend.xml");
    assert_eq!(written, xml_url);
    assert_eq!(
        fs::read_to_string(&dest).expect("read written xml"),
        xml_url
    );
    assert!(!dest.with_extension("xml.tmp").exists());
}

#[test]
fn preset_specs_and_isolated_base_dir_resolution() {
    let dir = tempdir().expect("tempdir");
    for &preset in AppPresetId::ALL {
        let spec = preset_spec(preset);
        assert_eq!(spec.id, preset);
        assert_eq!(spec.app_id, preset.app_id());
        assert!(!spec.contents.is_empty());

        let resolved =
            resolve_preset_path(preset, Some(dir.path())).expect("resolve isolated path");
        assert!(resolved.starts_with(dir.path()));
        match spec.base_dir {
            PresetBaseDir::AppData => assert!(resolved.starts_with(dir.path().join("Roaming"))),
            PresetBaseDir::LocalAppData => assert!(resolved.starts_with(dir.path().join("Local"))),
        }
    }

    assert!(
        preset_spec(AppPresetId::SumatraPdf)
            .contents
            .contains("Theme = Dark")
    );
    assert!(
        preset_spec(AppPresetId::Mpv)
            .contents
            .contains("hwdec=auto-safe")
    );
    assert!(
        preset_spec(AppPresetId::Mpv)
            .contents
            .contains("vo=gpu-next")
    );
    assert!(
        preset_spec(AppPresetId::Everything)
            .contents
            .contains("ipc=1")
    );
    assert!(
        preset_spec(AppPresetId::Everything)
            .contents
            .contains("show_tray_icon=1")
    );

    // Windows Terminal & Zed presets must be valid JSON.
    let wt_json: serde_json::Value =
        serde_json::from_str(preset_spec(AppPresetId::WindowsTerminal).contents)
            .expect("valid Windows Terminal JSON");
    assert_eq!(wt_json["theme"], "dark");

    let zed_json: serde_json::Value =
        serde_json::from_str(preset_spec(AppPresetId::Zed).contents).expect("valid Zed JSON");
    assert_eq!(zed_json["telemetry"]["diagnostics"], false);
    assert_eq!(zed_json["telemetry"]["metrics"], false);
}

#[test]
fn app_presets_apply_and_rollback_both_preexisting_and_new_files() {
    let (_dir, paths, catalog, backend) = test_env();
    let engine = Engine::new(&backend, &catalog, paths.clone());

    let plan = engine
        .plan(
            &empty_custom_source("presets-test"),
            &PlanOptions {
                skip_restore_point: true,
                app_presets: vec![AppPresetId::Mpv, AppPresetId::SumatraPdf],
                ..PlanOptions::default()
            },
        )
        .expect("build preset plan");
    assert!(!plan.requires_admin);
    assert_eq!(plan.steps.len(), 2);

    let mpv_path = match &plan.steps[0] {
        PlanStep::ApplyAppPreset {
            preset: AppPresetId::Mpv,
            config_path,
        } => config_path.clone(),
        other => panic!("expected mpv preset step, got {other:?}"),
    };
    let sumatra_path = match &plan.steps[1] {
        PlanStep::ApplyAppPreset {
            preset: AppPresetId::SumatraPdf,
            config_path,
        } => config_path.clone(),
        other => panic!("expected sumatra preset step, got {other:?}"),
    };

    // Seed preexisting user config ONLY for mpv; SumatraPDF does not exist yet.
    let prior_mpv_bytes = b"# my custom user mpv config\nvolume=75\n".to_vec();
    backend.seed_virtual_file(&mpv_path, prior_mpv_bytes.clone());
    assert!(backend.virtual_file_bytes(&sumatra_path).is_none());

    // Apply both presets.
    let report = engine
        .apply(&plan, &ApplyOptions::default())
        .expect("apply presets");
    assert_eq!(report.status, SessionStatus::Applied);
    assert_eq!(report.entries_recorded, 2);

    // Warning emitted for preexisting mpv config, referencing backup path.
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("mpv") && w.contains("backed up")),
        "expected overwrite warning for preexisting mpv config, got: {:?}",
        report.warnings
    );

    // Both target files now contain exact preset contents.
    assert_eq!(
        backend.virtual_file_bytes(&mpv_path).as_deref(),
        Some(preset_spec(AppPresetId::Mpv).contents.as_bytes())
    );
    assert_eq!(
        backend.virtual_file_bytes(&sumatra_path).as_deref(),
        Some(preset_spec(AppPresetId::SumatraPdf).contents.as_bytes())
    );

    // Verify journal entries and exact backup stored under journal/backups/.
    let session_id = report.session_id.expect("session id");
    let session = engine
        .journal()
        .load_session(&session_id)
        .expect("load session");
    let mut mpv_backup_path: Option<PathBuf> = None;
    for entry in &session.entries {
        if let JournalEntry::AppPresetChange {
            app_id,
            backup_path,
            existed_before,
            ..
        } = entry
        {
            if app_id == "mpv" {
                assert!(*existed_before);
                let bp = backup_path
                    .as_ref()
                    .expect("backup path for preexisting mpv");
                assert!(bp.starts_with(paths.journal_backups_dir()));
                assert_eq!(
                    backend.virtual_file_bytes(bp).as_deref(),
                    Some(prior_mpv_bytes.as_slice())
                );
                mpv_backup_path = Some(bp.clone());
            } else if app_id == "sumatrapdf" {
                assert!(!*existed_before);
                assert!(backup_path.is_none());
            }
        }
    }
    assert!(mpv_backup_path.is_some());

    // Doctor is clean right after apply.
    assert!(engine.doctor().expect("doctor clean").is_clean());

    // Simulate drift: user edits mpv.conf and deletes SumatraPDF-settings.txt.
    backend.seed_virtual_file(&mpv_path, b"modified-externally\n".to_vec());
    backend
        .file_backup()
        .restore_file(&sumatra_path, None, false)
        .expect("remove sumatra virtual file");

    let drifted = engine.doctor().expect("doctor drifted");
    assert_eq!(drifted.drift_count(), 2);
    assert!(drifted.items.iter().any(|item| matches!(
        item,
        DriftItem::AppPreset { app_id, missing: false, .. } if app_id == "mpv"
    )));
    assert!(drifted.items.iter().any(|item| matches!(
        item,
        DriftItem::AppPreset { app_id, missing: true, .. } if app_id == "sumatrapdf"
    )));

    // Repair via doctor_fix restores both presets cleanly.
    let fix = engine.doctor_fix(false).expect("doctor fix presets");
    assert_eq!(fix.repaired_count, 2);
    assert!(engine.doctor().expect("doctor clean after fix").is_clean());

    // Rollback --last reverts both Repair + Apply, restoring EXACT original mpv bytes and removing SumatraPDF file!
    let rb = engine
        .rollback(RollbackTarget::Last, false)
        .expect("rollback presets");
    assert_eq!(rb.reverted_sessions.len(), 2);
    assert_eq!(
        backend.virtual_file_bytes(&mpv_path).as_deref(),
        Some(prior_mpv_bytes.as_slice()),
        "rollback must restore preexisting mpv.conf byte-for-byte"
    );
    assert!(
        backend.virtual_file_bytes(&sumatra_path).is_none(),
        "rollback must delete preset file that did not exist before apply"
    );
}

#[test]
fn apply_app_preset_direct_with_isolated_override_dir_and_auto_rollback_on_fault() {
    let (dir, paths, catalog, backend) = test_env();
    let journal = JournalStore::new(paths.journal.clone());
    paths.ensure_dirs().expect("ensure dirs");

    let custom_base = dir.path().join("isolated_appdata");
    let target = resolve_preset_path(AppPresetId::Everything, Some(&custom_base))
        .expect("resolve everything path");
    let original = b"[Everything]\nipc=0\n".to_vec();
    backend.seed_virtual_file(&target, original.clone());

    let mut session = JournalSession::new("direct-preset", SessionKind::Apply, None);
    let res = apply_app_preset(
        AppPresetId::Everything,
        &target,
        &mut session,
        &backend,
        &paths,
        &journal,
    )
    .expect("apply everything preset");

    assert!(res.existed_before);
    assert!(res.warning_overwrote_existing);
    assert!(res.backup_path.is_some());
    assert!(!session.warnings.is_empty());

    // Also verify auto-rollback restores preexisting file when write fails mid-apply.
    let engine = Engine::new(&backend, &catalog, paths);
    let plan = engine
        .plan(
            &empty_custom_source("preset-fault"),
            &PlanOptions {
                skip_restore_point: true,
                app_presets: vec![AppPresetId::WindowsTerminal],
                ..PlanOptions::default()
            },
        )
        .expect("plan wt");
    let wt_path = match &plan.steps[0] {
        PlanStep::ApplyAppPreset { config_path, .. } => config_path.clone(),
        other => panic!("unexpected step {other:?}"),
    };
    let wt_prior = br#"{"theme":"light"}"#.to_vec();
    backend.seed_virtual_file(&wt_path, wt_prior.clone());
    backend.inject_fault(
        MockFaultRule::FailFileBackupOp {
            path: wt_path.to_string_lossy().into_owned(),
            message: "simulated disk write failure".to_owned(),
        },
        true,
    );

    let err = engine
        .apply(&plan, &ApplyOptions::default())
        .expect_err("apply should fail and auto-rollback");
    assert!(matches!(
        err,
        CoreError::ApplyFailed {
            auto_rolled_back: true,
            ..
        }
    ));
    assert_eq!(
        backend.virtual_file_bytes(&wt_path).as_deref(),
        Some(wt_prior.as_slice())
    );
}

#[test]
fn power_scheme_apply_battery_preflight_warning_doctor_drift_and_rollback() {
    let (_dir, paths, catalog, backend) = test_env();
    backend.set_active_power_scheme(POWER_SCHEME_BALANCED_GUID);
    backend.set_on_battery_device(true);

    let engine = Engine::new(&backend, &catalog, paths);

    // 1. HighPerformance on battery emits CheckSeverity::Warn in preflight.
    let plan = engine
        .plan(
            &empty_custom_source("power-laptop"),
            &PlanOptions {
                skip_restore_point: true,
                power_scheme: Some(PowerSchemePreset::UltimatePerformance),
                ..PlanOptions::default()
            },
        )
        .expect("plan power");
    assert!(!plan.requires_admin);

    let preflight = engine.preflight(Some(&plan), PreflightOptions::default());
    assert!(preflight.is_ok(), "battery warning must not block apply");
    assert!(
        preflight.checks.iter().any(|c| {
            c.id == "power_battery"
                && c.severity == CheckSeverity::Warn
                && c.message.to_ascii_lowercase().contains("battery")
        }),
        "expected battery warning check, got: {:?}",
        preflight.checks
    );

    // Balanced on battery does NOT emit battery warning.
    let balanced_plan = engine
        .plan(
            &empty_custom_source("power-balanced"),
            &PlanOptions {
                skip_restore_point: true,
                power_scheme: Some(PowerSchemePreset::Balanced),
                ..PlanOptions::default()
            },
        )
        .expect("plan balanced");
    let balanced_pf = engine.preflight(Some(&balanced_plan), PreflightOptions::default());
    assert!(!balanced_pf.checks.iter().any(|c| c.id == "power_battery"));

    // 2. Apply UltimatePerformance.
    let before = backend.snapshot();
    let report = engine
        .apply(&plan, &ApplyOptions::default())
        .expect("apply power scheme");
    assert_eq!(report.status, SessionStatus::Applied);
    assert_eq!(
        backend.power().active_power_scheme().unwrap(),
        POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID
    );
    assert!(engine.doctor().unwrap().is_clean());

    // 3. Simulate drift back to HighPerformance -> doctor detects and repairs.
    backend.set_active_power_scheme(POWER_SCHEME_HIGH_PERFORMANCE_GUID);
    let drift = engine.doctor().unwrap();
    assert_eq!(drift.drift_count(), 1);
    assert!(matches!(
        &drift.items[0],
        DriftItem::PowerScheme {
            expected_guid,
            actual_guid,
            ..
        } if expected_guid == POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID
            && actual_guid == POWER_SCHEME_HIGH_PERFORMANCE_GUID
    ));

    let fix = engine.doctor_fix(false).expect("doctor fix power");
    assert_eq!(fix.repaired_count, 1);
    assert_eq!(
        backend.power().active_power_scheme().unwrap(),
        POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID
    );

    // 4. Rollback restores original Balanced GUID exactly.
    engine
        .rollback(RollbackTarget::Last, false)
        .expect("rollback power");
    assert_eq!(backend.snapshot(), before);
    assert_eq!(
        backend.power().active_power_scheme().unwrap(),
        POWER_SCHEME_BALANCED_GUID
    );
}

#[test]
fn dns_apply_doctor_drift_rollback_for_prior_dhcp_and_prior_static() {
    // Case A: Prior DHCP -> Cloudflare -> drift -> repair -> rollback to DHCP.
    {
        let (_dir, paths, catalog, backend) = test_env();
        backend.set_active_dns(DnsConfig::dhcp("Wi-Fi"));
        let before = backend.snapshot();
        let engine = Engine::new(&backend, &catalog, paths);

        let plan = engine
            .plan(
                &empty_custom_source("dns-dhcp"),
                &PlanOptions {
                    skip_restore_point: true,
                    dns_preset: Some(DnsPreset::Cloudflare),
                    ..PlanOptions::default()
                },
            )
            .expect("plan dns");
        assert!(plan.requires_admin, "SetDns must require Administrator");

        // Non-elevated apply must block via UAC preflight.
        backend.set_elevated(false);
        assert!(matches!(
            engine.apply(&plan, &ApplyOptions::default()),
            Err(CoreError::PreflightBlocked(_))
        ));
        backend.set_elevated(true);

        let report = engine
            .apply(&plan, &ApplyOptions::default())
            .expect("apply dns");
        assert_eq!(report.status, SessionStatus::Applied);
        assert_eq!(
            backend.dns().query_active_dns().unwrap(),
            DnsConfig::static_servers("Wi-Fi", vec!["1.1.1.1".to_owned(), "1.0.0.1".to_owned()])
        );
        assert!(engine.doctor().unwrap().is_clean());

        // Simulate drift to Google DNS -> doctor detects and repairs back to Cloudflare.
        backend.set_active_dns(DnsConfig::static_servers(
            "Wi-Fi",
            vec!["8.8.8.8".to_owned()],
        ));
        let drift = engine.doctor().unwrap();
        assert_eq!(drift.drift_count(), 1);
        assert!(drift.requires_admin_to_fix);
        assert!(matches!(
            &drift.items[0],
            DriftItem::Dns {
                interface_name,
                expected_preset: DnsPreset::Cloudflare,
                ..
            } if interface_name == "Wi-Fi"
        ));

        let fix = engine.doctor_fix(false).expect("doctor fix dns");
        assert_eq!(fix.repaired_count, 1);
        assert_eq!(
            backend.dns().query_active_dns().unwrap(),
            DnsConfig::static_servers("Wi-Fi", vec!["1.1.1.1".to_owned(), "1.0.0.1".to_owned()])
        );

        // Rollback restores original DHCP configuration exactly.
        engine
            .rollback(RollbackTarget::Last, false)
            .expect("rollback dns dhcp");
        assert_eq!(backend.snapshot(), before);
        assert_eq!(
            backend.dns().query_active_dns().unwrap(),
            DnsConfig::dhcp("Wi-Fi")
        );
    }

    // Case B: Prior static DNS -> Quad9 -> drift to DHCP -> repair -> rollback to prior static DNS.
    {
        let (_dir, paths, catalog, backend) = test_env();
        let prior_static = DnsConfig::static_servers(
            "Ethernet",
            vec!["192.168.1.53".to_owned(), "10.0.0.53".to_owned()],
        );
        backend.set_active_dns(prior_static.clone());
        let before = backend.snapshot();
        let engine = Engine::new(&backend, &catalog, paths);

        let plan = engine
            .plan(
                &empty_custom_source("dns-static"),
                &PlanOptions {
                    skip_restore_point: true,
                    dns_preset: Some(DnsPreset::Quad9),
                    ..PlanOptions::default()
                },
            )
            .expect("plan dns static");

        engine
            .apply(&plan, &ApplyOptions::default())
            .expect("apply quad9");
        assert_eq!(
            backend.dns().query_active_dns().unwrap(),
            DnsConfig::static_servers(
                "Ethernet",
                vec!["9.9.9.9".to_owned(), "149.112.112.112".to_owned()]
            )
        );

        // Drift to DHCP -> doctor repairs back to Quad9.
        backend.set_active_dns(DnsConfig::dhcp("Ethernet"));
        let drift = engine.doctor().unwrap();
        assert_eq!(drift.drift_count(), 1);
        engine.doctor_fix(false).expect("repair quad9");
        assert_eq!(
            backend.dns().query_active_dns().unwrap().servers,
            vec!["9.9.9.9".to_owned(), "149.112.112.112".to_owned()]
        );

        // Rollback restores exact prior static servers.
        engine
            .rollback(RollbackTarget::Last, false)
            .expect("rollback static dns");
        assert_eq!(backend.snapshot(), before);
        assert_eq!(backend.dns().query_active_dns().unwrap(), prior_static);
    }
}

#[test]
fn ps1_export_emits_auditable_power_dns_and_preset_notes() {
    let (_dir, paths, catalog, backend) = test_env();
    let engine = Engine::new(&backend, &catalog, paths);

    let plan = engine
        .plan(
            &empty_custom_source("ps1-v04"),
            &PlanOptions {
                skip_restore_point: true,
                power_scheme: Some(PowerSchemePreset::HighPerformance),
                dns_preset: Some(DnsPreset::Mullvad),
                app_presets: vec![AppPresetId::Mpv, AppPresetId::WindowsTerminal],
                ..PlanOptions::default()
            },
        )
        .expect("plan v04");

    let ps1 = export_plan_to_powershell(&plan, &catalog);
    assert!(ps1.contains("#Requires -RunAsAdministrator"));
    assert!(ps1.contains(&format!(
        "powercfg /setactive {POWER_SCHEME_HIGH_PERFORMANCE_GUID}"
    )));
    assert!(ps1.contains("netsh interface ipv4 set dnsservers"));
    assert!(ps1.contains("address=194.242.2.2"));
    assert!(ps1.contains("netsh interface ipv4 add dnsservers"));
    assert!(ps1.contains("address=194.242.2.3"));
    assert!(ps1.contains("Preset 'mpv'"));
    assert!(ps1.contains("Preset 'windows-terminal'"));
    assert!(!ps1.to_ascii_lowercase().contains("-encodedcommand"));
}
