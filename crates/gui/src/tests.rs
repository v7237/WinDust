use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use tempfile::tempdir;
use windust_catalog::{AppCategory, Catalog, CatalogSyncConfig, CatalogTrustState, Tier};
use windust_core::{
    AppPresetId, CheckSeverity, DriftGuardConfig, DriftGuardStatus, DriftItem, Lang, LiveItemState,
    PlanStep, ResolvedProvider, RollbackTarget, SessionKind, SessionStatus, UpgradeStatus,
    WinDustPaths, i18n,
};
use windust_winops::{
    DnsConfig, DnsPreset, DriftGuardTrigger, InstallProbe, MaintenanceTaskId, MockSystemBackend,
    OptimizationCategory, OptimizationSafety, OptimizationTier, PowerSchemePreset, RegHive,
    RegValue, RegistryKeySpec, ServiceStartType, WindowsEdition, all_optimizations,
    find_optimization, optimizations_by_category,
};

use crate::present::{
    contains_emoji, describe_drift_item, describe_optimization_details, describe_plan_step,
    format_app_preset_desc, format_app_preset_title, format_app_sources, format_catalog_trust,
    format_dns_preset, format_drift_guard_status, format_drift_guard_trigger, format_live_state,
    format_live_state_for, format_optimization_tier, format_optimization_tooltip,
    format_power_scheme, format_preset_title, format_probe, format_provider, format_rank_badge,
    format_reg_value, format_safety, format_service_start, format_session_kind,
    format_session_status, format_severity, format_stars, format_tier, format_upgrade_status,
    plan_step_group,
};
use crate::state::{
    AppTierFilter, CONSOLE_LOG_MAX_LINES, GuiState, NavTab, OptLiveStateFilter, OptSafetyFilter,
    OptSubMode, PaletteTarget, PendingConfirm, ProfileIoMode, UnattendWindustMode,
};
use crate::theme::Tone;
use crate::worker::{RepaintNotifier, WorkerCmd, WorkerEvent, WorkerHandle};
use crate::{INITIAL_WINDOW_SIZE, MIN_WINDOW_SIZE};

struct TestHarness {
    _dir: tempfile::TempDir,
    dir_path: std::path::PathBuf,
    backend: Arc<MockSystemBackend>,
    repaints: Arc<AtomicUsize>,
    repaint_rx: Receiver<()>,
    worker: WorkerHandle,
    state: GuiState,
}

impl TestHarness {
    fn new() -> Self {
        Self::with_sync_config(CatalogSyncConfig::default())
    }

    fn with_sync_config(sync_config: CatalogSyncConfig) -> Self {
        let dir = tempdir().expect("create tempdir");
        let dir_path = dir.path().to_path_buf();
        let paths = WinDustPaths::from_home(dir_path.join("windust_home"));
        let loaded = Catalog::load_best(&paths.cache, &sync_config);
        Self::from_parts(
            dir,
            dir_path,
            paths,
            Arc::new(loaded.catalog),
            loaded.trust,
            sync_config,
        )
    }

    fn with_catalog(catalog: Catalog) -> Self {
        let dir = tempdir().expect("create tempdir");
        let dir_path = dir.path().to_path_buf();
        let paths = WinDustPaths::from_home(dir_path.join("windust_home"));
        Self::from_parts(
            dir,
            dir_path,
            paths,
            Arc::new(catalog),
            CatalogTrustState::Embedded,
            CatalogSyncConfig::default(),
        )
    }

    fn from_parts(
        dir: tempfile::TempDir,
        dir_path: std::path::PathBuf,
        paths: WinDustPaths,
        catalog: Arc<Catalog>,
        catalog_trust: CatalogTrustState,
        sync_config: CatalogSyncConfig,
    ) -> Self {
        let backend = Arc::new(MockSystemBackend::new());
        let repaints = Arc::new(AtomicUsize::new(0));
        let (repaint_tx, repaint_rx) = mpsc::channel();
        let repaints_clone = Arc::clone(&repaints);
        let notifier: RepaintNotifier = Arc::new(move || {
            repaints_clone.fetch_add(1, Ordering::SeqCst);
            let _ = repaint_tx.send(());
        });

        let worker = WorkerHandle::spawn_with_sync_config(
            Arc::clone(&backend) as Arc<dyn windust_winops::SystemBackend>,
            Arc::clone(&catalog),
            catalog_trust.clone(),
            sync_config,
            paths.clone(),
            notifier,
        );
        let state = GuiState::new(catalog, catalog_trust, paths, "glow");
        Self {
            _dir: dir,
            dir_path,
            backend,
            repaints,
            repaint_rx,
            worker,
            state,
        }
    }

    /// Receives one worker event and confirms the worker fired exactly one repaint wakeup.
    fn recv_event_and_repaint(&self) -> WorkerEvent {
        let event = self.worker.recv_blocking().expect("expected worker event");
        self.repaint_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker must fire exactly one repaint per event");
        assert!(
            self.repaint_rx.try_recv().is_err(),
            "worker emitted more than one repaint for a single event"
        );
        event
    }
}

#[test]
fn window_size_constants_match_spec() {
    assert_eq!(INITIAL_WINDOW_SIZE, [1080.0, 700.0]);
    assert_eq!(MIN_WINDOW_SIZE, [760.0, 500.0]);
}

#[test]
fn worker_refresh_and_idle_repaint_counts_are_exact() {
    let mut h = TestHarness::new();

    assert_eq!(h.repaints.load(Ordering::SeqCst), 0);

    // 1. RefreshAll emits exactly 1 event -> exactly 1 repaint wakeup.
    h.state.set_busy("Loading...");
    assert!(h.worker.send(h.state.refresh_all_cmd()));
    let event = h.recv_event_and_repaint();
    assert!(matches!(event, WorkerEvent::AllRefreshed { .. }));
    assert!(h.state.apply_event(event).is_none());
    assert!(!h.state.is_busy());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 1);

    assert!(h.state.current_plan.is_some());
    assert!(h.state.preflight.is_some());
    assert!(h.state.doctor_report.is_some());
    assert!(h.state.status_report.is_some());
    assert_eq!(h.state.app_probes.len(), h.state.catalog.apps.len());
    assert_eq!(h.state.system.windows_build, Some(22631));
    assert_eq!(h.state.system.elevated, Some(true));
    assert!(h.state.system.winget_available);

    // 2. While idle, zero additional events or repaints occur.
    assert!(h.worker.try_recv().is_none());
    assert!(h.repaint_rx.try_recv().is_err());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 1);

    // 3. Shutdown does not trigger any spurious repaint.
    h.worker.shutdown();
    assert!(h.repaint_rx.try_recv().is_err());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 1);
}

#[test]
fn granular_optimization_selective_apply_doctor_and_rollback() {
    let mut h = TestHarness::new();
    // Standard user (no Admin) applying 2 HKCU-only Privacy optimizations with Skip Restore Point.
    h.backend.set_elevated(false);
    let initial_snapshot = h.backend.snapshot();

    // Clear all selections and toggle ONLY 2 individual HKCU Privacy items.
    h.state.selected_apps.clear();
    h.state.selected_optimizations.clear();
    h.state
        .set_optimization_selected("privacy_advertising_id", true);
    h.state
        .set_optimization_selected("privacy_tailored_experiences", true);
    h.state.skip_restore_point = true;

    assert!(h.state.active_preset_id.is_none());
    assert_eq!(h.state.selected_optimizations.len(), 2);
    assert_eq!(h.state.selected_admin_optimization_count(), 0);

    // Plan should contain exactly 2 ApplyOptimization steps and require no Admin.
    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    let plan = h.state.current_plan.clone().expect("selective plan");
    assert_eq!(plan.steps.len(), 2);
    assert!(!plan.requires_admin);
    assert!(
        h.state
            .preflight
            .as_ref()
            .is_some_and(windust_core::PreflightReport::is_ok)
    );

    // Confirmed apply mutates ONLY those 2 registry values.
    assert!(h.worker.send(WorkerCmd::Apply {
        plan,
        opts: h.state.apply_options(false),
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.backend.snapshot().registry.len(), 2);
    assert_eq!(h.state.active_session_count(), 1);
    assert_eq!(h.state.drift_count(), 0);

    // Rollback --last restores exact initial snapshot.
    assert!(h.worker.send(WorkerCmd::Rollback {
        target: RollbackTarget::Last,
        dry_run: false,
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.backend.snapshot(), initial_snapshot);
    assert_eq!(h.state.active_session_count(), 0);

    h.worker.shutdown();
}

#[test]
fn worker_end_to_end_dry_run_apply_doctor_fix_and_rollback_last() {
    let mut h = TestHarness::new();

    // Select safe-debloat (policies only; deterministic without network downloads).
    assert!(h.state.select_builtin_preset("safe-debloat"));
    let initial_snapshot = h.backend.snapshot();

    // Refresh plan.
    assert!(h.worker.send(h.state.refresh_all_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 1);
    let plan = h.state.current_plan.clone().expect("safe-debloat plan");
    assert!(!plan.steps.is_empty());

    // Dry-run apply: 0 OS mutations and 0 active sessions.
    assert!(h.worker.send(WorkerCmd::Apply {
        plan: plan.clone(),
        opts: h.state.apply_options(true),
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 2);
    assert_eq!(h.backend.snapshot(), initial_snapshot);
    assert_eq!(h.state.active_session_count(), 0);
    assert!(h.state.last_apply.as_ref().is_some_and(|r| r.dry_run));

    // Confirmed apply: mutates mock registry and records an Apply session.
    assert!(h.worker.send(WorkerCmd::Apply {
        plan,
        opts: h.state.apply_options(false),
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 3);
    assert_ne!(h.backend.snapshot(), initial_snapshot);
    assert_eq!(h.state.active_session_count(), 1);
    assert_eq!(h.state.drift_count(), 0);

    // Simulate Windows Update drift by removing one applied policy key.
    let opt = find_optimization("privacy_telemetry_basic").expect("telemetry opt exists");
    let drifted_key = match opt.action {
        windust_winops::OptimizationAction::Registry(entries) => entries[0].key.clone(),
        _ => unreachable!(),
    };
    h.backend.remove_registry_directly(&drifted_key);

    // Doctor scan detects the drift.
    assert!(h.worker.send(WorkerCmd::RefreshDoctor));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 4);
    assert_eq!(h.state.drift_count(), 1);

    // Doctor fix repairs the drift and creates a linked Repair session.
    assert!(h.worker.send(WorkerCmd::DoctorFix { dry_run: false }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 5);
    assert_eq!(h.state.drift_count(), 0);
    assert_eq!(h.state.active_session_count(), 2);
    assert_eq!(
        h.state.last_doctor_fix.as_ref().map(|f| f.repaired_count),
        Some(1)
    );

    // Rollback --last dry-run previews 2 sessions without mutating anything.
    assert!(h.worker.send(WorkerCmd::Rollback {
        target: RollbackTarget::Last,
        dry_run: true,
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 6);
    assert_eq!(h.state.active_session_count(), 2);
    assert!(h.state.last_rollback.as_ref().is_some_and(|r| r.dry_run));

    // Rollback --last reverts both Repair + parent Apply and restores exact initial snapshot.
    assert!(h.worker.send(WorkerCmd::Rollback {
        target: RollbackTarget::Last,
        dry_run: false,
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 7);
    assert_eq!(h.state.active_session_count(), 0);
    assert_eq!(h.backend.snapshot(), initial_snapshot);
    assert_eq!(
        h.state
            .last_rollback
            .as_ref()
            .map(|r| r.reverted_sessions.len()),
        Some(2)
    );

    h.worker.shutdown();
    assert_eq!(h.repaints.load(Ordering::SeqCst), 7);
}

#[test]
fn profile_toml_export_and_import_roundtrip_preserves_optimizations() {
    let mut h = TestHarness::new();

    // Build a custom selection with 3 specific granular optimizations + everything.
    h.state.selected_apps.clear();
    h.state.selected_optimizations.clear();
    h.state.set_app_selected("everything", true);
    h.state
        .set_optimization_selected("privacy_advertising_id", true);
    h.state.set_optimization_selected("ai_windows_recall", true);
    h.state
        .set_optimization_selected("svc_wsearch_disable", true);
    assert!(h.state.active_preset_id.is_none());

    let exported_profile = h.state.build_user_profile_file();
    assert_eq!(exported_profile.optimizations.len(), 3);
    let export_path = h.dir_path.join("exported.profile.toml");

    // Export profile.toml via worker.
    assert!(h.worker.send(WorkerCmd::ExportProfile {
        path: export_path.clone(),
        profile: exported_profile.clone(),
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert!(export_path.is_file());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 1);

    // Switch to performance preset so selection differs, then import exported profile.
    assert!(h.state.select_builtin_preset("performance"));
    assert_ne!(
        h.state.ordered_selected_optimizations(),
        exported_profile.optimizations
    );

    assert!(
        h.worker
            .send(WorkerCmd::ImportProfile { path: export_path })
    );
    let ev = h.recv_event_and_repaint();
    let follow_up = h
        .state
        .apply_event(ev)
        .expect("import should emit follow-up RefreshPlan");
    assert_eq!(h.repaints.load(Ordering::SeqCst), 2);
    assert_eq!(h.state.ordered_selected_apps(), exported_profile.apps);
    assert_eq!(
        h.state.ordered_selected_optimizations(),
        exported_profile.optimizations
    );

    // Execute follow-up plan refresh.
    assert!(h.worker.send(follow_up));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 3);
    assert!(h.state.current_plan.is_some());

    h.worker.shutdown();
}

#[test]
fn open_default_apps_only_fires_when_explicitly_requested() {
    let mut h = TestHarness::new();
    assert_eq!(h.backend.default_apps_opened_count(), 0);

    assert!(h.worker.send(WorkerCmd::OpenDefaultApps));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.backend.default_apps_opened_count(), 1);
    assert_eq!(h.repaints.load(Ordering::SeqCst), 1);

    h.worker.shutdown();
}

#[test]
fn ranked_apps_and_optimization_accordions_filter_deterministically() {
    let dir = tempdir().expect("create tempdir");
    let paths = WinDustPaths::from_home(dir.path().join("home"));
    let catalog = Arc::new(Catalog::load_embedded().expect("embedded catalog"));
    let mut state = GuiState::new(
        Arc::clone(&catalog),
        CatalogTrustState::Embedded,
        paths,
        "glow",
    );

    // Verify all 4 built-in presets load cleanly.
    for preset in ["safe-debloat", "stable", "performance", "rust-edge"] {
        assert!(
            state.select_builtin_preset(preset),
            "preset {preset} missing"
        );
        assert_eq!(state.active_preset_id.as_deref(), Some(preset));
    }

    // Verify category bulk All/None toggling and accordion disclosure.
    state.set_category_optimizations(OptimizationCategory::PrivacyTelemetry, false);
    assert_eq!(
        state
            .category_selection_counts(OptimizationCategory::PrivacyTelemetry)
            .0,
        0
    );
    state.set_category_optimizations(OptimizationCategory::PrivacyTelemetry, true);
    let (sel, tot) = state.category_selection_counts(OptimizationCategory::PrivacyTelemetry);
    assert_eq!(sel, tot);
    assert!(tot >= 5);

    // Safety filter checks.
    state.opt_safety_filter = OptSafetyFilter::OptIn;
    let opt_in_count = all_optimizations()
        .iter()
        .filter(|i| state.optimization_matches_filter(i))
        .count();
    assert!(opt_in_count > 0);
    state.opt_safety_filter = OptSafetyFilter::All;

    // Ranked app categorization & metadata checks.
    let categories = catalog.categories_present();
    assert_eq!(categories.len(), AppCategory::ALL.len());
    for cat in categories {
        let apps = catalog.apps_in_category(cat);
        assert!(!apps.is_empty());
        for pair in apps.windows(2) {
            assert!(
                pair[0].rank <= pair[1].rank,
                "apps in {:?} must be sorted by rank",
                cat
            );
        }
    }

    // Star formatting check.
    assert_eq!(format_stars(890), "890");
    assert_eq!(format_stars(44_303), "44.3k");
    assert_eq!(format_stars(138_015), "138k");

    // Category + tier + search filtering.
    state.selected_app_category = Some(AppCategory::PhotoViewer);
    assert!(state.app_matches_filter("irfanview"));
    assert!(state.app_matches_filter("oculante"));
    assert!(!state.app_matches_filter("everything"));

    state.app_tier_filter = AppTierFilter::RustEdge;
    assert!(state.app_matches_filter("oculante"));
    assert!(!state.app_matches_filter("irfanview"));

    state.selected_app_category = None;
    state.app_tier_filter = AppTierFilter::All;
    state.app_search_query = "voidtools".to_owned();
    assert!(state.app_matches_filter("everything"));
    assert!(!state.app_matches_filter("argus"));
}

#[test]
fn presentation_strings_and_gui_sources_contain_zero_emojis() {
    let catalog = Catalog::load_embedded().expect("embedded catalog");

    for &cat in OptimizationCategory::ALL {
        assert!(!contains_emoji(cat.title()));
        assert!(!contains_emoji(cat.description()));
        for item in optimizations_by_category(cat) {
            assert!(!contains_emoji(item.title));
            assert!(!contains_emoji(item.description));
            assert!(!contains_emoji(item.impact));
            for line in describe_optimization_details(&item) {
                assert!(!contains_emoji(&line));
            }
        }
    }

    for &cat in AppCategory::ALL {
        assert!(!contains_emoji(cat.title()));
        assert!(!contains_emoji(cat.replaces_label()));
    }

    for app in &catalog.apps {
        assert!(!contains_emoji(&app.name));
        assert!(!contains_emoji(&app.author));
        assert!(!contains_emoji(&app.stack));
        assert!(!contains_emoji(&app.impact_note));
        assert!(!contains_emoji(&app.description));
        assert!(!contains_emoji(format_app_sources(app)));
        assert!(!contains_emoji(&format_rank_badge(app.rank).0));
    }

    for preset in ["safe-debloat", "stable", "performance", "rust-edge"] {
        assert!(!contains_emoji(format_preset_title(preset)));
    }

    for &tab in NavTab::ALL {
        assert!(!contains_emoji(tab.fkey_label()));
        for &lang in Lang::ALL {
            assert!(!contains_emoji(tab.title_for(lang)));
            assert!(!contains_emoji(tab.subtitle_for(lang)));
            assert!(!contains_emoji(tab.console_tab_label(lang)));
        }
    }
    for &lang in Lang::ALL {
        for &live_filter in OptLiveStateFilter::ALL {
            assert!(!contains_emoji(live_filter.label(lang)));
        }
        for preset in AppPresetId::ALL {
            assert!(!contains_emoji(format_app_preset_title(*preset, lang)));
            assert!(!contains_emoji(format_app_preset_desc(*preset, lang)));
        }
        assert!(!contains_emoji(format_power_scheme(None, lang)));
        for &scheme in PowerSchemePreset::ALL {
            assert!(!contains_emoji(format_power_scheme(Some(scheme), lang)));
        }
        assert!(!contains_emoji(format_dns_preset(None, lang)));
        for &dns in DnsPreset::ALL {
            assert!(!contains_emoji(format_dns_preset(Some(dns), lang)));
        }
        for item in all_optimizations() {
            assert!(!contains_emoji(&format_optimization_tooltip(item, lang)));
        }
        for live in [
            LiveItemState::WindowsDefault,
            LiveItemState::WinDustApplied,
            LiveItemState::UserCustom,
            LiveItemState::Drifted,
        ] {
            assert!(!contains_emoji(format_live_state_for(live, lang).0));
        }
    }

    for opt_tier in [OptimizationTier::Tier0, OptimizationTier::Tier1] {
        assert!(!contains_emoji(format_optimization_tier(opt_tier).0));
    }
    for trigger in [
        DriftGuardTrigger::Logon,
        DriftGuardTrigger::WindowsUpdate,
        DriftGuardTrigger::Both,
    ] {
        assert!(!contains_emoji(format_drift_guard_trigger(trigger)));
    }
    for dg in [
        None,
        Some(&DriftGuardStatus {
            enabled: false,
            auto_fix: false,
            task_path: windust_core::DRIFT_GUARD_TASK_PATH.to_owned(),
            last_report_path: std::path::PathBuf::from("drift-guard-latest.json"),
        }),
        Some(&DriftGuardStatus {
            enabled: true,
            auto_fix: false,
            task_path: windust_core::DRIFT_GUARD_TASK_PATH.to_owned(),
            last_report_path: std::path::PathBuf::from("drift-guard-latest.json"),
        }),
        Some(&DriftGuardStatus {
            enabled: true,
            auto_fix: true,
            task_path: windust_core::DRIFT_GUARD_TASK_PATH.to_owned(),
            last_report_path: std::path::PathBuf::from("drift-guard-latest.json"),
        }),
    ] {
        assert!(!contains_emoji(format_drift_guard_status(dg).0));
    }
    for upg in [
        UpgradeStatus::UpToDate,
        UpgradeStatus::Upgraded,
        UpgradeStatus::WouldUpgrade,
        UpgradeStatus::SkippedPreexisting,
        UpgradeStatus::Failed("file locked".to_owned()),
    ] {
        assert!(!contains_emoji(format_upgrade_status(&upg).0));
    }
    for &task in MaintenanceTaskId::ALL {
        assert!(!contains_emoji(task.as_str()));
        assert!(!contains_emoji(task.title()));
        assert!(!contains_emoji(task.description()));
    }

    for safety in [OptimizationSafety::Safe, OptimizationSafety::OptIn] {
        assert!(!contains_emoji(format_safety(safety).0));
    }
    for live in [
        LiveItemState::WindowsDefault,
        LiveItemState::WinDustApplied,
        LiveItemState::UserCustom,
        LiveItemState::Drifted,
    ] {
        assert!(!contains_emoji(format_live_state(live).0));
    }
    let parsed_sig = windust_catalog::CatalogSignature::from_toml_str(
        r#"
schema_version = 1
key_id = "windust-test-v1"
signed_at = "2026-12-29T00:00:00Z"
signature_base64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
"#,
    )
    .expect("parse sample signature");
    for trust in [
        CatalogTrustState::Embedded,
        CatalogTrustState::SignedCache {
            synced_at: parsed_sig.signed_at,
            key_id: parsed_sig.key_id,
        },
    ] {
        assert!(!contains_emoji(&format_catalog_trust(&trust).0));
    }
    for tier in [Tier::Stable, Tier::Experimental] {
        assert!(!contains_emoji(format_tier(tier).0));
    }
    for probe in [
        None,
        Some(&InstallProbe::NotInstalled),
        Some(&InstallProbe::Preexisting {
            executable_path: None,
        }),
    ] {
        assert!(!contains_emoji(format_probe(probe).0));
    }
    for sev in [
        CheckSeverity::Ok,
        CheckSeverity::Warn,
        CheckSeverity::Blocking,
    ] {
        assert!(!contains_emoji(format_severity(sev).0));
    }
    for kind in [SessionKind::Apply, SessionKind::Repair] {
        assert!(!contains_emoji(format_session_kind(kind).0));
    }
    for status in [
        SessionStatus::Applied,
        SessionStatus::RolledBack,
        SessionStatus::PartialFailed,
        SessionStatus::InProgress,
    ] {
        assert!(!contains_emoji(format_session_status(status).0));
    }
    for prov in [ResolvedProvider::WinGet, ResolvedProvider::GitHubRelease] {
        assert!(!contains_emoji(format_provider(prov)));
    }

    let sample_steps = [
        PlanStep::ConfigureService {
            optimization_id: "svc_wsearch_disable".to_owned(),
            title: "Disable Windows Search (WSearch)".to_owned(),
            service_name: "WSearch".to_owned(),
            desired_start_type: ServiceStartType::Disabled,
            desired_running: false,
            requires_app: Some("everything".to_owned()),
        },
        PlanStep::ConfigureScheduledTask {
            optimization_id: "task_compat_appraiser".to_owned(),
            title: "Disable Microsoft Compatibility Appraiser".to_owned(),
            task_path:
                r"\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser"
                    .to_owned(),
            desired_enabled: false,
        },
        PlanStep::RemoveAppxPackage {
            optimization_id: "appx_clipchamp".to_owned(),
            title: "Remove Clipchamp".to_owned(),
            package_name: "Clipchamp.Clipchamp".to_owned(),
            package_family_name: "Clipchamp.Clipchamp_yxz26nhyzhsrt".to_owned(),
            store_id: "9P1J8S7CCWWT".to_owned(),
            remove_provisioned: true,
        },
        PlanStep::ConfigureOptionalFeature {
            optimization_id: "feature_wsl2".to_owned(),
            title: "Enable WSL2".to_owned(),
            feature_names: vec![
                "Microsoft-Windows-Subsystem-Linux".to_owned(),
                "VirtualMachinePlatform".to_owned(),
            ],
            desired_enabled: true,
        },
        PlanStep::SetPowerScheme {
            preset: PowerSchemePreset::Balanced,
        },
        PlanStep::SetDns {
            preset: DnsPreset::Cloudflare,
        },
        PlanStep::ApplyAppPreset {
            preset: AppPresetId::SumatraPdf,
            config_path: std::path::PathBuf::from(
                r"C:\Users\Test\AppData\Local\SumatraPDF\SumatraPDF-settings.txt",
            ),
        },
    ];
    for step in &sample_steps {
        assert!(!contains_emoji(plan_step_group(step)));
        let (step_title, step_detail) = describe_plan_step(step);
        assert!(!contains_emoji(&step_title));
        assert!(!contains_emoji(&step_detail));
    }
    assert!(!contains_emoji(&format_service_start(
        ServiceStartType::Disabled
    )));
    assert!(!contains_emoji(&format_reg_value(Some(&RegValue::Dword(
        1
    )))));

    let sample_drifts = [
        DriftItem::RegistryPolicy {
            key: RegistryKeySpec {
                hive: RegHive::Hklm,
                path: r"SOFTWARE\Policies\Microsoft\Edge".to_owned(),
                name: "HubsSidebarEnabled".to_owned(),
            },
            expected: Some(RegValue::Dword(0)),
            actual: None,
            description: "Disable Edge sidebar".to_owned(),
            requires_admin: true,
        },
        DriftItem::ScheduledTask {
            task_path:
                r"\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser"
                    .to_owned(),
            expected_enabled: false,
            actual_enabled: true,
            optimization_id: "task_compat_appraiser".to_owned(),
            requires_admin: true,
        },
        DriftItem::AppxPackage {
            package_name: "Clipchamp.Clipchamp".to_owned(),
            package_family_name: "Clipchamp.Clipchamp_yxz26nhyzhsrt".to_owned(),
            store_id: "9P1J8S7CCWWT".to_owned(),
            optimization_id: "appx_clipchamp".to_owned(),
            remove_provisioned: true,
            requires_admin: true,
        },
        DriftItem::OptionalFeature {
            feature_name: "VirtualMachinePlatform".to_owned(),
            expected_enabled: true,
            actual_enabled: false,
            optimization_id: "feature_wsl2".to_owned(),
            requires_admin: true,
        },
        DriftItem::PowerScheme {
            expected_guid: windust_winops::POWER_SCHEME_BALANCED_GUID.to_owned(),
            actual_guid: windust_winops::POWER_SCHEME_HIGH_PERFORMANCE_GUID.to_owned(),
            optimization_id: "power_scheme".to_owned(),
            requires_admin: false,
        },
        DriftItem::Dns {
            interface_name: "Ethernet".to_owned(),
            expected_preset: DnsPreset::Quad9,
            actual: DnsConfig::dhcp("Ethernet"),
            optimization_id: "dns_preset".to_owned(),
            requires_admin: true,
        },
        DriftItem::AppPreset {
            app_id: "sumatrapdf".to_owned(),
            config_path: std::path::PathBuf::from("SumatraPDF-settings.txt"),
            missing: true,
            requires_admin: false,
        },
    ];
    for sample_drift in &sample_drifts {
        let (pill, title, expected, actual) = describe_drift_item(sample_drift);
        assert!(!contains_emoji(pill));
        assert!(!contains_emoji(&title));
        assert!(!contains_emoji(&expected));
        assert!(!contains_emoji(&actual));
    }

    // Also scan every source file in crates/gui/src to guarantee zero emojis across UI code.
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for file in collect_rs_files(&src_root) {
        let content = fs::read_to_string(&file).expect("read gui source file");
        assert!(
            !contains_emoji(&content),
            "emoji detected in GUI source file {}",
            file.display()
        );
    }
}

#[test]
fn quick_search_palette_filters_all_items_and_jumps_cleanly() {
    let dir = tempdir().expect("create tempdir");
    let paths = WinDustPaths::from_home(dir.path().join("home"));
    let catalog = Arc::new(Catalog::load_embedded().expect("embedded catalog"));
    let mut state = GuiState::new(
        Arc::clone(&catalog),
        CatalogTrustState::Embedded,
        paths,
        "glow",
    );

    // Empty query returns all 71 optimizations + all 39 catalog apps + all 5 maintenance tasks.
    state.open_palette();
    assert!(state.palette.open);
    let all_results = state.quick_search_results();
    assert_eq!(
        all_results.len(),
        all_optimizations().len() + catalog.apps.len() + MaintenanceTaskId::ALL.len()
    );

    // Filter optimization by title.
    state.palette.query = "Recall".to_owned();
    let recall_hits = state.quick_search_results();
    assert!(
        recall_hits.iter().any(|r| r.id == "ai_windows_recall"),
        "palette must find optimization by title"
    );

    // Filter optimization by ID.
    state.palette.query = "privacy_telemetry_basic".to_owned();
    let id_hits = state.quick_search_results();
    assert_eq!(
        id_hits.first().map(|r| r.id.as_str()),
        Some("privacy_telemetry_basic")
    );

    // Filter optimization by category title.
    state.palette.query = "Browser Hardening".to_owned();
    let cat_hits = state.quick_search_results();
    assert!(cat_hits.iter().any(|r| matches!(
        r.target,
        PaletteTarget::Optimization {
            category: OptimizationCategory::BrowserHardening,
            ..
        }
    )));

    // Filter app by name, ID, category title, and replaced Windows component.
    state.palette.query = "Everything".to_owned();
    assert!(
        state
            .quick_search_results()
            .iter()
            .any(|r| r.id == "everything")
    );

    state.palette.query = "sumatrapdf".to_owned();
    assert_eq!(
        state.quick_search_results().first().map(|r| r.id.as_str()),
        Some("sumatrapdf")
    );

    state.palette.query = "Archive Manager".to_owned();
    assert!(
        state
            .quick_search_results()
            .iter()
            .any(|r| r.id == "nanazip")
    );

    state.palette.query = "Snipping Tool".to_owned();
    let snip_hits = state.quick_search_results();
    assert!(
        snip_hits.iter().any(|r| matches!(
            r.target,
            PaletteTarget::App {
                category: AppCategory::Screenshot,
                ..
            }
        )),
        "palette must match apps by replaced Windows component"
    );

    // Keyboard selection navigation wraps cleanly.
    state.palette.selected_index = 0;
    state.palette_move_selection(-1, 5);
    assert_eq!(state.palette.selected_index, 4);
    state.palette_move_selection(1, 5);
    assert_eq!(state.palette.selected_index, 0);

    // Jump to an optimization clears conflicting filters, expands its accordion, and sets highlight/scroll.
    state.active_tab = NavTab::Rollback;
    state.opt_search_query = "unrelated".to_owned();
    state.opt_safety_filter = OptSafetyFilter::OptIn;
    state.expanded_opt_categories.clear();
    state.jump_to_palette_target(&PaletteTarget::Optimization {
        id: "net_disable_throttling".to_owned(),
        category: OptimizationCategory::Network,
    });
    assert!(!state.palette.open);
    assert_eq!(state.active_tab, NavTab::Optimizations);
    assert!(state.opt_search_query.is_empty());
    assert_eq!(state.opt_safety_filter, OptSafetyFilter::All);
    assert!(state.is_category_expanded(OptimizationCategory::Network));
    assert_eq!(
        state.highlighted_opt_id.as_deref(),
        Some("net_disable_throttling")
    );
    assert_eq!(
        state.scroll_to_opt_id.as_deref(),
        Some("net_disable_throttling")
    );

    // Jump to an app clears conflicting filters and sets highlight/scroll.
    state.open_palette();
    state.active_tab = NavTab::Optimizations;
    state.app_search_query = "unrelated".to_owned();
    state.app_tier_filter = AppTierFilter::RustEdge;
    state.selected_app_category = Some(AppCategory::Editor);
    state.jump_to_palette_target(&PaletteTarget::App {
        id: "irfanview".to_owned(),
        category: AppCategory::PhotoViewer,
    });
    assert!(!state.palette.open);
    assert_eq!(state.active_tab, NavTab::AppReplacements);
    assert!(state.app_search_query.is_empty());
    assert_eq!(state.app_tier_filter, AppTierFilter::All);
    assert!(state.selected_app_category.is_none());
    assert_eq!(state.highlighted_app_id.as_deref(), Some("irfanview"));
    assert_eq!(state.scroll_to_app_id.as_deref(), Some("irfanview"));

    // Filter v0.3 Tier 0 tasks, WUfB, Tier 1 Appx/Optional Features, and Maintenance tasks.
    state.open_palette();
    state.palette.query = "task_compat_appraiser".to_owned();
    assert_eq!(
        state.quick_search_results().first().map(|r| r.id.as_str()),
        Some("task_compat_appraiser")
    );
    state.palette.query = "wu_security_only_wufb".to_owned();
    assert_eq!(
        state.quick_search_results().first().map(|r| r.id.as_str()),
        Some("wu_security_only_wufb")
    );
    state.palette.query = "Clipchamp".to_owned();
    let clipchamp_hit = state
        .quick_search_results()
        .into_iter()
        .find(|r| r.id == "appx_clipchamp")
        .expect("Tier 1 Appx item indexed in palette");
    assert_eq!(clipchamp_hit.badge, "TIER 1");
    state.palette.query = "DISM".to_owned();
    assert!(state.quick_search_results().iter().any(|r| matches!(
        r.target,
        PaletteTarget::Maintenance {
            task: MaintenanceTaskId::DismRestoreHealth
        }
    )));

    // Jump to a Maintenance task switches to NavTab::Maintenance and sets highlight/scroll.
    state.jump_to_palette_target(&PaletteTarget::Maintenance {
        task: MaintenanceTaskId::WindowsUpdateCacheReset,
    });
    assert!(!state.palette.open);
    assert_eq!(state.active_tab, NavTab::Maintenance);
    assert_eq!(
        state.highlighted_maintenance_task,
        Some(MaintenanceTaskId::WindowsUpdateCacheReset)
    );
    assert_eq!(
        state.scroll_to_maintenance_task,
        Some(MaintenanceTaskId::WindowsUpdateCacheReset)
    );
}

#[test]
fn live_state_classification_and_custom_override_warning_against_mock_backend() {
    let mut h = TestHarness::new();

    // 1. Pre-populate `privacy_advertising_id` outside WinDust journal -> UserCustom.
    let custom_opt = find_optimization("privacy_advertising_id").expect("opt exists");
    let custom_entries = match &custom_opt.action {
        windust_winops::OptimizationAction::Registry(entries) => entries,
        _ => unreachable!(),
    };
    for entry in custom_entries {
        h.backend.seed_registry(&entry.key, entry.desired.clone());
    }

    // 2. Apply ONLY `privacy_telemetry_basic` and `ai_windows_copilot` through WinDust.
    h.state.selected_apps.clear();
    h.state.selected_optimizations.clear();
    h.state
        .set_optimization_selected("privacy_telemetry_basic", true);
    h.state
        .set_optimization_selected("ai_windows_copilot", true);
    h.state.skip_restore_point = true;

    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    let plan = h.state.current_plan.clone().expect("plan");

    assert!(h.worker.send(WorkerCmd::Apply {
        plan,
        opts: h.state.apply_options(false),
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());

    // 3. Simulate Windows Update drift on `ai_windows_copilot`.
    let copilot_opt = find_optimization("ai_windows_copilot").expect("opt exists");
    let copilot_key = match copilot_opt.action {
        windust_winops::OptimizationAction::Registry(entries) => entries[0].key.clone(),
        _ => unreachable!(),
    };
    h.backend.remove_registry_directly(&copilot_key);

    // 4. Trigger manual RefreshLiveState (single event, single repaint).
    assert!(h.worker.send(WorkerCmd::RefreshLiveState));
    let ev = h.recv_event_and_repaint();
    assert!(matches!(ev, WorkerEvent::LiveStateRefreshed { .. }));
    assert!(h.state.apply_event(ev).is_none());

    // Verify all 4 LiveItemState classifications and badge labels simultaneously.
    assert_eq!(
        h.state
            .live_optimization_state("privacy_tailored_experiences"),
        Some(LiveItemState::WindowsDefault)
    );
    assert_eq!(
        h.state.live_optimization_state("privacy_telemetry_basic"),
        Some(LiveItemState::WinDustApplied)
    );
    assert_eq!(
        h.state.live_optimization_state("privacy_advertising_id"),
        Some(LiveItemState::UserCustom)
    );
    assert_eq!(
        h.state.live_optimization_state("ai_windows_copilot"),
        Some(LiveItemState::Drifted)
    );

    assert_eq!(
        format_live_state(LiveItemState::WindowsDefault),
        ("DEFAULT", Tone::Neutral)
    );
    assert_eq!(
        format_live_state(LiveItemState::WinDustApplied),
        ("WINDUST", Tone::Ok)
    );
    assert_eq!(
        format_live_state(LiveItemState::UserCustom),
        ("CUSTOM", Tone::Warn)
    );
    assert_eq!(
        format_live_state(LiveItemState::Drifted),
        ("DRIFTED", Tone::Error)
    );

    // 5. Verify custom-override warning detection when selecting a CUSTOM optimization.
    assert!(
        !h.state
            .is_selected_custom_override("privacy_advertising_id")
    );
    assert!(h.state.selected_custom_override_ids().is_empty());

    h.state
        .set_optimization_selected("privacy_advertising_id", true);
    assert!(
        h.state
            .is_selected_custom_override("privacy_advertising_id")
    );
    assert_eq!(
        h.state.selected_custom_override_ids(),
        vec!["privacy_advertising_id".to_owned()]
    );

    // Refresh plan and verify pre-apply confirmation detects the CUSTOM override.
    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    let plan = h.state.current_plan.clone().expect("updated plan");
    assert_eq!(
        h.state.custom_override_optimizations_for_plan(&plan),
        vec!["privacy_advertising_id".to_owned()]
    );

    h.worker.shutdown();
}

#[test]
fn export_plan_ps1_worker_roundtrip_writes_plain_auditable_script() {
    let mut h = TestHarness::new();
    assert!(h.state.select_builtin_preset("safe-debloat"));

    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    let plan = h.state.current_plan.clone().expect("safe-debloat plan");

    h.state.open_profile_modal(ProfileIoMode::ExportPs1);
    assert!(h.state.profile_modal.is_some());

    let ps1_path = h.dir_path.join("exports").join("safe-debloat.ps1");
    assert!(h.worker.send(WorkerCmd::ExportPlanPs1 {
        path: ps1_path.clone(),
        plan,
    }));
    let ev = h.recv_event_and_repaint();
    assert!(matches!(ev, WorkerEvent::PlanPs1Exported { .. }));
    assert!(h.state.apply_event(ev).is_none());
    assert!(h.state.profile_modal.is_none());
    assert_eq!(h.state.notice.tone, Tone::Ok);
    assert!(ps1_path.is_file());

    let script = fs::read_to_string(&ps1_path).expect("read exported ps1");
    assert!(script.contains("#Requires -Version 5.1"));
    assert!(script.contains("Set-ItemProperty"));
    assert!(!script.contains("-EncodedCommand"));
    assert!(!script.contains("FromBase64String"));
    assert_eq!(h.repaints.load(Ordering::SeqCst), 2);

    h.worker.shutdown();
}

#[test]
fn sync_catalog_failure_preserves_embedded_catalog_offline() {
    let bad_sync_config = CatalogSyncConfig {
        catalog_url: "https://untrusted.example/catalog.toml".to_owned(),
        signature_url: "https://untrusted.example/catalog.toml.sig".to_owned(),
        ..CatalogSyncConfig::default()
    };
    let mut h = TestHarness::with_sync_config(bad_sync_config);
    assert_eq!(h.state.catalog_trust, CatalogTrustState::Embedded);
    assert_eq!(h.state.catalog.apps.len(), 39);

    assert!(h.worker.send(WorkerCmd::SyncCatalog));
    let ev = h.recv_event_and_repaint();
    assert!(matches!(ev, WorkerEvent::CatalogSynced { result: Err(_) }));
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.state.catalog_trust, CatalogTrustState::Embedded);
    assert_eq!(h.state.catalog.apps.len(), 39);
    assert_eq!(h.state.notice.tone, Tone::Error);

    h.worker.shutdown();
}

#[test]
fn tier1_opt_in_gate_and_reinforced_apply_confirmation() {
    let mut h = TestHarness::new();
    assert!(!h.state.allow_tier1, "Tier 1 must default to disabled");

    // Selecting Tier 1 items while allow_tier1 == false must fail plan validation cleanly.
    h.state.selected_apps.clear();
    h.state.selected_optimizations.clear();
    h.state.skip_restore_point = true;
    h.state.set_optimization_selected("appx_clipchamp", true);
    h.state.set_optimization_selected("feature_wsl2", true);
    assert_eq!(h.state.selected_tier1_optimization_ids().len(), 2);

    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert!(h.state.current_plan.is_none());
    assert!(
        h.state
            .plan_error
            .as_deref()
            .is_some_and(|e| e.to_ascii_lowercase().contains("tier 1")),
        "expected Tier 1 gate error, got: {:?}",
        h.state.plan_error
    );

    // Enabling allow_tier1 unlocks planning and populates reinforced ApplyPlan confirmation flags.
    h.state.set_allow_tier1(true);
    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    let plan = h.state.current_plan.clone().expect("Tier 1 plan succeeds");
    assert!(plan.has_tier1_steps);

    let confirm = h.state.build_apply_confirm(&plan);
    match confirm {
        PendingConfirm::ApplyPlan {
            has_tier1_steps,
            tier1_warnings,
            ..
        } => {
            assert!(has_tier1_steps);
            assert!(
                tier1_warnings
                    .iter()
                    .any(|w| w.contains("Microsoft Store") && w.contains("WinGet")),
                "missing online Microsoft Store/WinGet rollback warning: {tier1_warnings:?}"
            );
            assert!(
                tier1_warnings
                    .iter()
                    .any(|w| w.to_ascii_lowercase().contains("reboot")),
                "missing reboot warning for Optional Features: {tier1_warnings:?}"
            );
        }
        other => panic!("expected PendingConfirm::ApplyPlan, got {other:?}"),
    }

    // Disabling allow_tier1 clears Tier 1 selections while leaving Tier 0 intact.
    h.state
        .set_optimization_selected("privacy_advertising_id", true);
    h.state.set_allow_tier1(false);
    assert!(h.state.selected_tier1_optimization_ids().is_empty());
    assert!(h.state.is_optimization_selected("privacy_advertising_id"));

    h.worker.shutdown();
}

#[test]
fn windows_home_edition_warning_and_preflight_gating() {
    let mut h = TestHarness::new();
    h.backend.set_windows_edition(WindowsEdition::Home);

    assert!(h.worker.send(h.state.refresh_all_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());

    assert_eq!(h.state.system.windows_edition, Some(WindowsEdition::Home));
    assert!(h.state.is_windows_home());

    // WUfB, Sandbox, and Hyper-V warn on Home, while WSL2 stays explicitly allowed.
    assert!(
        h.state
            .home_edition_warning_for_opt("wu_security_only_wufb")
            .is_some()
    );
    assert!(
        h.state
            .home_edition_warning_for_opt("feature_windows_sandbox")
            .is_some()
    );
    assert!(
        h.state
            .home_edition_warning_for_opt("feature_hyper_v")
            .is_some()
    );
    assert!(
        h.state
            .home_edition_warning_for_opt("feature_wsl2")
            .is_none(),
        "WSL2 must remain selectable on Windows 11 Home"
    );

    // Planning WSL2 alone on Home passes pre-flight cleanly.
    h.state.selected_apps.clear();
    h.state.selected_optimizations.clear();
    h.state.skip_restore_point = true;
    h.state.set_allow_tier1(true);
    h.state.set_optimization_selected("feature_wsl2", true);
    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert!(
        !h.state
            .preflight
            .as_ref()
            .expect("preflight")
            .has_blocking(),
        "WSL2 must not be blocked on Windows 11 Home"
    );

    // Adding Windows Sandbox on Home triggers a blocking windows_edition preflight check.
    h.state
        .set_optimization_selected("feature_windows_sandbox", true);
    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert!(
        h.state
            .preflight
            .as_ref()
            .expect("preflight")
            .has_blocking(),
        "Windows Sandbox must be blocked on Windows 11 Home"
    );

    h.worker.shutdown();
}

#[test]
fn drift_guard_enable_disable_worker_roundtrip_defaults_to_notify_only() {
    let mut h = TestHarness::new();
    assert!(
        !h.state.drift_guard_auto_fix,
        "Drift Guard must default to Notify-Only (auto_fix == false)"
    );
    assert_eq!(h.state.drift_guard_trigger, DriftGuardTrigger::Logon);

    // 1. Initial status is Inactive.
    assert!(h.worker.send(WorkerCmd::RefreshDriftGuard));
    let ev = h.recv_event_and_repaint();
    assert!(matches!(ev, WorkerEvent::DriftGuardRefreshed { .. }));
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(
        format_drift_guard_status(h.state.drift_guard_status.as_ref()).0,
        "Inactive"
    );

    // 2. Enable with default notify-only config on WindowsUpdate trigger.
    h.state.drift_guard_trigger = DriftGuardTrigger::WindowsUpdate;
    let notify_cfg = h.state.drift_guard_config();
    assert!(!notify_cfg.auto_fix);
    assert!(
        h.worker
            .send(WorkerCmd::EnableDriftGuard { config: notify_cfg })
    );
    let ev = h.recv_event_and_repaint();
    assert!(matches!(
        ev,
        WorkerEvent::DriftGuardUpdated {
            enabled_action: true,
            ..
        }
    ));
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(
        format_drift_guard_status(h.state.drift_guard_status.as_ref()).0,
        "Active (Notify-Only)"
    );
    assert_eq!(h.backend.windust_tasks().len(), 1);
    assert!(!h.backend.windust_tasks()[0].run_elevated);

    // 3. Opt-in Auto-Fix mode updates the task.
    h.state.drift_guard_auto_fix = true;
    h.state.drift_guard_trigger = DriftGuardTrigger::Both;
    assert!(h.worker.send(WorkerCmd::EnableDriftGuard {
        config: DriftGuardConfig {
            auto_fix: true,
            trigger: DriftGuardTrigger::Both,
        },
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(
        format_drift_guard_status(h.state.drift_guard_status.as_ref()).0,
        "Active (Auto-Fix Opt-In)"
    );

    // 4. Disable removes \WinDust\DriftGuard cleanly.
    assert!(h.worker.send(WorkerCmd::DisableDriftGuard));
    let ev = h.recv_event_and_repaint();
    assert!(matches!(
        ev,
        WorkerEvent::DriftGuardUpdated {
            enabled_action: false,
            ..
        }
    ));
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(
        format_drift_guard_status(h.state.drift_guard_status.as_ref()).0,
        "Inactive"
    );
    assert!(h.backend.windust_tasks().is_empty());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 4);

    h.worker.shutdown();
}

#[test]
fn upgrade_apps_dry_run_and_apply_worker_roundtrip() {
    // Customize embedded catalog so a portable GitHub app has a known test payload SHA-256.
    let mut catalog = Catalog::load_embedded().expect("embedded catalog");
    let portable_payload = b"mock-portable-v2-binary".to_vec();
    let probe_backend = MockSystemBackend::new();
    let portable_app_id = catalog
        .apps
        .iter()
        .find(|a| a.github_release.is_some())
        .expect("embedded catalog has github_release app")
        .id
        .clone();
    let portable_url = {
        let app = catalog
            .apps
            .iter_mut()
            .find(|a| a.id == portable_app_id)
            .expect("portable app");
        let gh = app.github_release.as_mut().expect("gh release");
        let sha = probe_backend.register_download_bytes(&gh.url, portable_payload.clone());
        gh.sha256 = sha;
        gh.tag = "v2.0.0-test".to_owned();
        app.winget = None;
        gh.url.clone()
    };

    let mut h = TestHarness::with_catalog(catalog);
    h.backend
        .register_download_bytes(&portable_url, portable_payload);

    // Seed: preexisting app ("nanazip"), up-to-date WinGet app ("everything"), and outdated managed portable app.
    h.backend.mark_app_preexisting("nanazip");
    h.backend.mark_winget_up_to_date("everything");

    h.state.selected_optimizations.clear();
    h.state.selected_apps.clear();
    h.state.set_app_selected("everything", true);
    h.state.set_app_selected("nanazip", true);
    h.state.set_app_selected(&portable_app_id, true);
    h.state.skip_restore_point = true;

    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    let plan = h.state.current_plan.clone().expect("apps plan");

    assert!(h.worker.send(WorkerCmd::Apply {
        plan,
        opts: h.state.apply_options(false),
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());

    // Downgrade the portable app's `.windust-meta.json` to simulate an older installed release.
    let app_dir = h.state.paths.apps.join(&portable_app_id);
    windust_winops::write_portable_meta(
        &app_dir,
        &windust_winops::PortableAppMeta {
            app_id: portable_app_id.clone(),
            tag: "v1.0.0-old".to_owned(),
            sha256: "0".repeat(64),
        },
    )
    .expect("write older portable meta");

    // 1. Dry-run upgrade via worker (exact 1 repaint, 0 mutations): reports WouldUpgrade + SkippedPreexisting.
    assert!(h.worker.send(WorkerCmd::UpgradeApps { dry_run: true }));
    let ev = h.recv_event_and_repaint();
    assert!(matches!(ev, WorkerEvent::UpgradeAppsFinished { .. }));
    assert!(h.state.apply_event(ev).is_none());
    let dry_report = h.state.last_upgrade.clone().expect("dry-run report");
    assert!(dry_report.dry_run);
    assert!(dry_report.items.iter().any(|i| {
        i.app_id == portable_app_id && matches!(i.status, UpgradeStatus::WouldUpgrade)
    }));
    assert!(dry_report.items.iter().any(|i| {
        i.app_id == "nanazip" && matches!(i.status, UpgradeStatus::SkippedPreexisting)
    }));

    // 2. Simulated file lock on running portable app surfaces Failed with clear locked-app message.
    h.backend.simulate_upgrade_file_lock(&portable_app_id);
    assert!(h.worker.send(WorkerCmd::UpgradeApps { dry_run: false }));
    let ev = h.recv_event_and_repaint();
    assert!(matches!(ev, WorkerEvent::UpgradeAppsFinished { .. }));
    assert!(h.state.apply_event(ev).is_none());
    let locked_report = h.state.last_upgrade.clone().expect("locked upgrade report");
    assert!(
        locked_report
            .items
            .iter()
            .any(|i| i.app_id == "everything" && matches!(i.status, UpgradeStatus::UpToDate))
    );
    let locked_item = locked_report
        .items
        .iter()
        .find(|i| i.app_id == portable_app_id)
        .expect("portable app present in upgrade report");
    match &locked_item.status {
        UpgradeStatus::Failed(msg) => {
            assert!(
                msg.to_ascii_lowercase().contains("close")
                    || msg.to_ascii_lowercase().contains("in use")
                    || msg.to_ascii_lowercase().contains("locked"),
                "expected clear locked-app error message, got: {msg}"
            );
        }
        other => panic!("expected UpgradeStatus::Failed for locked app, got {other:?}"),
    }
    assert_eq!(format_upgrade_status(&locked_item.status).0, "FAILED");

    // 3. After closing the app (clearing lock), portable upgrade succeeds cleanly as Upgraded!
    h.backend.clear_upgrade_file_lock(&portable_app_id);
    assert!(h.worker.send(WorkerCmd::UpgradeApps { dry_run: false }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    let upgraded_report = h.state.last_upgrade.clone().expect("upgraded report");
    assert!(
        upgraded_report
            .items
            .iter()
            .any(|i| i.app_id == portable_app_id && matches!(i.status, UpgradeStatus::Upgraded))
    );
    assert_eq!(h.repaints.load(Ordering::SeqCst), 5);

    h.worker.shutdown();
}

#[test]
fn maintenance_live_log_streaming_and_exact_repaint_counts() {
    let mut h = TestHarness::new();
    h.backend.set_maintenance_lines(
        MaintenanceTaskId::DismRestoreHealth,
        vec![
            "Deployment Image Servicing and Management tool".to_owned(),
            "Image Version: 10.0.22631.0".to_owned(),
            "The restore operation completed successfully.".to_owned(),
        ],
    );

    assert_eq!(h.repaints.load(Ordering::SeqCst), 0);

    // 1. Run DISM maintenance task -> 3 streaming log lines + 1 completion = exactly 4 repaints.
    let cmd = h
        .state
        .start_maintenance_cmd(MaintenanceTaskId::DismRestoreHealth, false);
    h.state.set_busy("Running DISM /RestoreHealth...");
    assert!(h.worker.send(cmd));

    for expected_idx in 1..=3 {
        let ev = h
            .worker
            .recv_blocking()
            .expect("expected MaintenanceLogLine event");
        h.repaint_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("expected 1 repaint per MaintenanceLogLine");
        assert!(matches!(
            ev,
            WorkerEvent::MaintenanceLogLine {
                task: MaintenanceTaskId::DismRestoreHealth,
                ..
            }
        ));
        assert!(h.state.apply_event(ev).is_none());
        assert_eq!(h.state.maintenance_logs.len(), expected_idx);
        assert!(
            h.state.is_busy(),
            "busy state must remain active while streaming log lines"
        );
        assert_eq!(
            h.state.maintenance_running,
            Some(MaintenanceTaskId::DismRestoreHealth)
        );
    }

    let finished = h
        .worker
        .recv_blocking()
        .expect("expected MaintenanceFinished event");
    h.repaint_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("expected 1 repaint for MaintenanceFinished");
    assert!(
        h.repaint_rx.try_recv().is_err(),
        "must not emit any extra repaints beyond 1 per log line + 1 on completion"
    );
    assert!(matches!(
        finished,
        WorkerEvent::MaintenanceFinished {
            task: MaintenanceTaskId::DismRestoreHealth,
            result: Ok(_)
        }
    ));
    assert!(h.state.apply_event(finished).is_none());
    assert!(!h.state.is_busy());
    assert!(h.state.maintenance_running.is_none());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 4);
    assert!(
        h.state
            .last_maintenance_result
            .as_ref()
            .is_some_and(|r| r.succeeded)
    );

    // Clear Log empties buffer without spawning any repaint.
    h.state.clear_maintenance_logs();
    assert!(h.state.maintenance_logs.is_empty());
    assert_eq!(h.repaints.load(Ordering::SeqCst), 4);

    // 2. Pre-cancelled maintenance task returns clean error with exact 1 repaint and zero log lines.
    let cancel = Arc::new(AtomicBool::new(true));
    h.state.maintenance_running = Some(MaintenanceTaskId::SfcScanNow);
    h.state.maintenance_cancel = Some(Arc::clone(&cancel));
    assert!(h.worker.send(WorkerCmd::RunMaintenance {
        task: MaintenanceTaskId::SfcScanNow,
        dry_run: false,
        cancel,
    }));
    let ev = h.recv_event_and_repaint();
    assert!(matches!(
        ev,
        WorkerEvent::MaintenanceFinished {
            task: MaintenanceTaskId::SfcScanNow,
            result: Err(_)
        }
    ));
    assert!(h.state.apply_event(ev).is_none());
    assert!(h.state.maintenance_running.is_none());
    assert!(
        h.state
            .maintenance_error
            .as_deref()
            .is_some_and(|e| e.to_ascii_lowercase().contains("cancel"))
    );
    assert_eq!(h.repaints.load(Ordering::SeqCst), 5);

    // Idle invariant: zero additional repaints.
    assert!(h.worker.try_recv().is_none());
    assert!(h.repaint_rx.try_recv().is_err());

    h.worker.shutdown();
    assert_eq!(h.repaints.load(Ordering::SeqCst), 5);
}

#[test]
fn ui_loop_never_calls_request_repaint_or_spinner() {
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut ui_files = vec![src_root.join("app.rs")];
    ui_files.extend(collect_rs_files(&src_root.join("views")));

    for file in ui_files {
        let content = fs::read_to_string(&file).expect("read UI file");
        for (line_no, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            assert!(
                !trimmed.contains("request_repaint"),
                "forbidden request_repaint call in {}:{}",
                file.display(),
                line_no + 1
            );
            assert!(
                !trimmed.contains("Spinner"),
                "forbidden animated Spinner in {}:{}",
                file.display(),
                line_no + 1
            );
        }
    }
}

fn collect_rs_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(collect_rs_files(&path));
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }
    out
}

#[test]
fn language_switch_en_es_updates_localized_labels_cleanly() {
    let dir = tempdir().expect("create tempdir");
    let paths = WinDustPaths::from_home(dir.path().join("home"));
    let catalog = Arc::new(Catalog::load_embedded().expect("embedded catalog"));
    let mut state = GuiState::new(catalog, CatalogTrustState::Embedded, paths, "glow");

    state.set_lang(Lang::En);
    assert_eq!(state.lang, Lang::En);
    assert_eq!(
        NavTab::Optimizations.title_for(state.lang),
        i18n::strings(Lang::En).nav_optimizations
    );
    assert_eq!(
        NavTab::UnattendBuilder.title_for(state.lang),
        i18n::strings(Lang::En).nav_unattend
    );
    assert_eq!(
        OptLiveStateFilter::Drifted.label(state.lang),
        i18n::strings(Lang::En).filter_drifted
    );
    assert_eq!(
        format_power_scheme(Some(PowerSchemePreset::Balanced), state.lang),
        i18n::strings(Lang::En).power_balanced
    );

    // Switch instantaneously to Spanish.
    state.set_lang(Lang::Es);
    assert_eq!(state.lang, Lang::Es);
    assert_eq!(
        NavTab::Optimizations.title_for(state.lang),
        i18n::strings(Lang::Es).nav_optimizations
    );
    assert_eq!(
        NavTab::UnattendBuilder.title_for(state.lang),
        i18n::strings(Lang::Es).nav_unattend
    );
    assert_ne!(
        NavTab::Optimizations.title_for(Lang::En),
        NavTab::Optimizations.title_for(Lang::Es)
    );
    assert_ne!(
        NavTab::Rollback.title_for(Lang::En),
        NavTab::Rollback.title_for(Lang::Es)
    );
    assert_ne!(
        OptLiveStateFilter::Drifted.label(Lang::En),
        OptLiveStateFilter::Drifted.label(Lang::Es)
    );

    // Verify per-tweak tooltip updates cleanly between EN and ES without emojis.
    let item = find_optimization("privacy_telemetry_basic").expect("telemetry opt");
    let tip_en = format_optimization_tooltip(&item, Lang::En);
    let tip_es = format_optimization_tooltip(&item, Lang::Es);
    assert!(tip_en.contains("Reversibility (Tier 0)"));
    assert!(tip_es.contains("Reversibilidad (Tier 0)"));
    assert!(!contains_emoji(&tip_en));
    assert!(!contains_emoji(&tip_es));

    // Toggle back to EN cleanly.
    state.set_lang(state.lang.toggle());
    assert_eq!(state.lang, Lang::En);
}

#[test]
fn live_state_filter_chips_filter_optimizations_accurately() {
    let mut h = TestHarness::new();

    // 1. Seed `privacy_advertising_id` directly -> UserCustom.
    let custom_opt = find_optimization("privacy_advertising_id").expect("opt exists");
    let custom_entries = match &custom_opt.action {
        windust_winops::OptimizationAction::Registry(entries) => entries,
        _ => unreachable!(),
    };
    for entry in custom_entries {
        h.backend.seed_registry(&entry.key, entry.desired.clone());
    }

    // 2. Apply `privacy_telemetry_basic` and `ai_windows_copilot` via WinDust.
    h.state.selected_apps.clear();
    h.state.selected_optimizations.clear();
    h.state
        .set_optimization_selected("privacy_telemetry_basic", true);
    h.state
        .set_optimization_selected("ai_windows_copilot", true);
    h.state.skip_restore_point = true;

    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    let plan = h.state.current_plan.clone().expect("plan");

    assert!(h.worker.send(WorkerCmd::Apply {
        plan,
        opts: h.state.apply_options(false),
    }));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());

    // 3. Simulate drift on `ai_windows_copilot`.
    let copilot_opt = find_optimization("ai_windows_copilot").expect("opt exists");
    let copilot_key = match &copilot_opt.action {
        windust_winops::OptimizationAction::Registry(entries) => entries[0].key.clone(),
        _ => unreachable!(),
    };
    h.backend.remove_registry_directly(&copilot_key);

    assert!(h.worker.send(WorkerCmd::RefreshLiveState));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());

    let default_opt = find_optimization("privacy_tailored_experiences").expect("default opt");
    let windust_opt = find_optimization("privacy_telemetry_basic").expect("windust opt");

    // All shows every item.
    h.state.opt_live_state_filter = OptLiveStateFilter::All;
    assert!(h.state.optimization_matches_filter(&default_opt));
    assert!(h.state.optimization_matches_filter(&windust_opt));
    assert!(h.state.optimization_matches_filter(&custom_opt));
    assert!(h.state.optimization_matches_filter(&copilot_opt));

    // Drifted matches ONLY drifted items.
    h.state.opt_live_state_filter = OptLiveStateFilter::Drifted;
    assert!(h.state.optimization_matches_filter(&copilot_opt));
    assert!(!h.state.optimization_matches_filter(&windust_opt));
    assert!(!h.state.optimization_matches_filter(&custom_opt));
    assert!(!h.state.optimization_matches_filter(&default_opt));

    // Custom matches ONLY user-customized items.
    h.state.opt_live_state_filter = OptLiveStateFilter::Custom;
    assert!(h.state.optimization_matches_filter(&custom_opt));
    assert!(!h.state.optimization_matches_filter(&copilot_opt));
    assert!(!h.state.optimization_matches_filter(&windust_opt));
    assert!(!h.state.optimization_matches_filter(&default_opt));

    // WinDust matches ONLY WinDust-applied items.
    h.state.opt_live_state_filter = OptLiveStateFilter::WinDust;
    assert!(h.state.optimization_matches_filter(&windust_opt));
    assert!(!h.state.optimization_matches_filter(&copilot_opt));
    assert!(!h.state.optimization_matches_filter(&custom_opt));
    assert!(!h.state.optimization_matches_filter(&default_opt));

    // Jumping from quick-search palette clears the live-state filter so target is visible.
    h.state
        .jump_to_palette_target(&PaletteTarget::Optimization {
            id: "privacy_tailored_experiences".to_owned(),
            category: OptimizationCategory::PrivacyTelemetry,
        });
    assert_eq!(h.state.opt_live_state_filter, OptLiveStateFilter::All);

    h.worker.shutdown();
}

#[test]
fn power_dns_and_cohesion_presets_wire_into_plan_options_and_plan_steps() {
    let mut h = TestHarness::new();
    h.backend.set_on_battery_device(true);

    h.state.selected_apps.clear();
    h.state.selected_optimizations.clear();
    h.state.skip_restore_point = true;

    // Select 2 flagship cohesion presets, High Performance power scheme, and Quad9 DNS.
    h.state.set_app_preset_selected(AppPresetId::Mpv, true);
    h.state
        .set_app_preset_selected(AppPresetId::SumatraPdf, true);
    h.state
        .set_power_scheme(Some(PowerSchemePreset::HighPerformance));
    h.state.set_dns_preset(Some(DnsPreset::Quad9));

    let opts = h.state.plan_options();
    assert_eq!(opts.power_scheme, Some(PowerSchemePreset::HighPerformance));
    assert_eq!(opts.dns_preset, Some(DnsPreset::Quad9));
    // Presets remain in canonical AppPresetId::ALL order (SumatraPdf before Mpv).
    assert_eq!(
        opts.app_presets,
        vec![AppPresetId::SumatraPdf, AppPresetId::Mpv]
    );

    // RefreshPlan through worker produces concrete Power, DNS, and AppPreset steps + battery warning.
    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());

    assert_eq!(h.state.system.is_battery_device, Some(true));
    let plan = h.state.current_plan.clone().expect("v0.4 plan");
    assert!(
        plan.steps.iter().any(|s| matches!(
            s,
            PlanStep::SetPowerScheme {
                preset: PowerSchemePreset::HighPerformance
            }
        )),
        "expected SetPowerScheme step in plan"
    );
    assert!(
        plan.steps.iter().any(|s| matches!(
            s,
            PlanStep::SetDns {
                preset: DnsPreset::Quad9
            }
        )),
        "expected SetDns step in plan"
    );
    assert!(
        plan.steps.iter().any(|s| matches!(
            s,
            PlanStep::ApplyAppPreset {
                preset: AppPresetId::SumatraPdf,
                ..
            }
        )),
        "expected SumatraPDF preset step in plan"
    );
    assert!(
        plan.steps.iter().any(|s| matches!(
            s,
            PlanStep::ApplyAppPreset {
                preset: AppPresetId::Mpv,
                ..
            }
        )),
        "expected mpv preset step in plan"
    );

    // Preflight emits a battery laptop warning when High Performance is planned on a battery device.
    let preflight = h.state.preflight.as_ref().expect("preflight report");
    assert!(
        preflight
            .checks
            .iter()
            .any(|c| c.id == "power_battery" && c.severity == CheckSeverity::Warn),
        "expected power_battery warning in preflight: {:?}",
        preflight.checks
    );

    // Deselecting clears them cleanly from PlanOptions.
    h.state.set_app_preset_selected(AppPresetId::Mpv, false);
    h.state.set_power_scheme(None);
    h.state.set_dns_preset(None);
    let cleared = h.state.plan_options();
    assert_eq!(cleared.power_scheme, None);
    assert_eq!(cleared.dns_preset, None);
    assert_eq!(cleared.app_presets, vec![AppPresetId::SumatraPdf]);

    h.worker.shutdown();
}

#[test]
fn unattend_builder_preview_validation_and_atomic_save_roundtrip() {
    let mut h = TestHarness::new();

    // 1. Default UnattendConfig generates valid deterministic XML on startup (generation count == 1).
    assert!(h.state.unattend.validation_error.is_none());
    assert_eq!(h.state.unattend.preview_generation_count, 1);
    assert!(h.state.unattend.cached_xml_preview.contains("<unattend"));
    assert!(
        h.state
            .unattend
            .cached_xml_preview
            .contains("<Name>User</Name>")
    );
    assert!(
        h.state
            .unattend
            .cached_xml_preview
            .contains("<ComputerName>WINDUST-PC</ComputerName>")
    );
    assert!(
        !h.state
            .unattend
            .cached_xml_preview
            .contains("BypassTPMCheck"),
        "hardware bypass must default to off"
    );

    // 2. Enabling opt-in hardware bypass updates preview ONLY when rebuild_unattend_preview is invoked.
    h.state.unattend.config.bypass_hw_checks = true;
    h.state.unattend.config.username = "Alice".to_owned();
    h.state.unattend.config.computer_name = "DEV-BOX".to_owned();
    h.state.rebuild_unattend_preview();
    assert_eq!(h.state.unattend.preview_generation_count, 2);
    assert!(h.state.unattend.validation_error.is_none());
    assert!(
        h.state
            .unattend
            .cached_xml_preview
            .contains("BypassTPMCheck")
    );
    assert!(
        h.state
            .unattend
            .cached_xml_preview
            .contains("<Name>Alice</Name>")
    );

    // 3. Invalid inputs (XML injection / bad SHA-256) surface validation_error and block Save.
    h.state.unattend.config.username = "bad<user>".to_owned();
    h.state.rebuild_unattend_preview();
    assert!(h.state.unattend.validation_error.is_some());
    assert!(h.state.unattend.cached_xml_preview.is_empty());
    assert!(h.state.save_autounattend_cmd().is_none());

    // 4. Switching to Sha256Url mode requires valid GitHub HTTPS URL + 64-hex SHA-256.
    h.state.unattend.config.username = "Alice".to_owned();
    h.state.unattend.windust_mode = UnattendWindustMode::Sha256Url;
    h.state.unattend.sha256_input = "too-short".to_owned();
    h.state.rebuild_unattend_preview();
    assert!(h.state.unattend.validation_error.is_some());
    assert!(h.state.save_autounattend_cmd().is_none());

    h.state.unattend.sha256_input = "a".repeat(64);
    h.state.rebuild_unattend_preview();
    assert!(h.state.unattend.validation_error.is_none());
    assert!(
        h.state
            .unattend
            .cached_xml_preview
            .contains(&"a".repeat(64))
    );

    // 5. Atomic Save via worker writes autounattend.xml with exact 1 repaint wakeup.
    let out_path = h.dir_path.join("unattend_out").join("autounattend.xml");
    h.state.unattend.output_path = out_path.to_string_lossy().into_owned();
    let cmd = h.state.save_autounattend_cmd().expect("valid save command");
    assert!(h.worker.send(cmd));
    let ev = h.recv_event_and_repaint();
    assert!(matches!(
        ev,
        WorkerEvent::AutounattendXmlSaved { result: Ok(()), .. }
    ));
    assert!(h.state.apply_event(ev).is_none());
    assert_eq!(h.state.notice.tone, Tone::Ok);
    assert!(out_path.is_file());
    let written = fs::read_to_string(&out_path).expect("read saved autounattend.xml");
    assert_eq!(written, h.state.unattend.cached_xml_preview);
    assert_eq!(h.repaints.load(Ordering::SeqCst), 1);

    h.worker.shutdown();
}

#[test]
fn embedded_window_icon_has_expected_dimensions_and_palette() {
    let icon = crate::load_window_icon();
    assert_eq!(icon.width, 64);
    assert_eq!(icon.height, 64);
    assert_eq!(icon.rgba.len(), 64 * 64 * 4);

    // Top-left chamfered corner (0, 0) must be fully transparent.
    assert_eq!(icon.rgba[3], 0);

    // Center accent square must contain the signature #C6F456 lime pixel.
    let has_lime_accent = icon
        .rgba
        .chunks_exact(4)
        .any(|px| px[0] >= 185 && px[1] >= 230 && px[2] <= 105 && px[3] == 255);
    assert!(
        has_lime_accent,
        "expected embedded window icon to contain #C6F456 accent pixels"
    );
}

#[test]
fn monochrome_palette_contains_zero_chromatic_ui_colors() {
    for &c in crate::theme::ALL_UI_PALETTE_COLORS {
        assert_eq!(
            c.r(),
            c.g(),
            "non-monochrome UI color detected in theme palette: {c:?}"
        );
        assert_eq!(
            c.g(),
            c.b(),
            "non-monochrome UI color detected in theme palette: {c:?}"
        );
    }

    // Logo accent is strictly isolated to #C6F456.
    assert_eq!(
        crate::theme::LOGO_ACCENT_LIME,
        egui::Color32::from_rgb(0xC6, 0xF4, 0x56)
    );
}

#[test]
fn arpanet_schematic_state_maps_plan_and_doctor_cleanly() {
    let mut h = TestHarness::new();
    h.state.selected_app_presets.push(AppPresetId::Mpv);
    assert!(h.worker.send(h.state.refresh_plan_cmd()));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());

    let plan_nodes = crate::views::schematic::build_plan_pipeline_nodes(&h.state);
    assert_eq!(plan_nodes.len(), 6);
    assert_eq!(plan_nodes[0].id, "CATALOG");
    assert_eq!(plan_nodes[3].id, "WAL");
    assert_eq!(plan_nodes[3].detail, "ATOMIC+BAK");
    assert_eq!(plan_nodes[5].id, "ROLLBACK");

    assert!(h.worker.send(WorkerCmd::RefreshDoctor));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());

    let doctor_nodes = crate::views::schematic::build_doctor_topology_nodes(&h.state);
    assert_eq!(doctor_nodes.len(), 6);
    assert_eq!(doctor_nodes[0].id, "REGISTRY");
    assert_eq!(doctor_nodes[3].id, "PWR/DNS");
    assert_eq!(doctor_nodes[5].id, "TIER-1");

    h.worker.shutdown();
}

#[test]
fn console_fkey_navigation_cursor_and_space_toggle() {
    let dir = tempdir().expect("create tempdir");
    let paths = WinDustPaths::from_home(dir.path().join("home"));
    let catalog = Arc::new(Catalog::load_embedded().expect("embedded catalog"));
    let mut state = GuiState::new(
        Arc::clone(&catalog),
        CatalogTrustState::Embedded,
        paths,
        "glow",
    );

    // 1. F1..F7 function-key mapping covers all 7 tabs cleanly and rejects out-of-range indices.
    assert_eq!(NavTab::ALL.len(), 7);
    for (idx, &expected_tab) in NavTab::ALL.iter().enumerate() {
        assert_eq!(NavTab::from_fkey_index(idx), Some(expected_tab));
        assert_eq!(expected_tab.fkey_label(), format!("F{}", idx + 1));
        state.switch_tab(expected_tab);
        assert_eq!(state.active_tab, expected_tab);
    }
    assert_eq!(NavTab::from_fkey_index(7), None);

    // 2. [F1] OPTIMIZE cursor Up/Down wraps cleanly across visible optimizations & Space toggles selection.
    state.switch_tab(NavTab::Optimizations);
    assert_eq!(state.opt_sub_mode, OptSubMode::Tweaks);
    let visible_opts = state.visible_optimization_ids();
    assert_eq!(visible_opts.len(), all_optimizations().len());

    state.focused_opt_id = Some(visible_opts[0].to_owned());
    state.move_opt_focus(-1);
    assert_eq!(
        state.focused_opt_id.as_deref(),
        Some(*visible_opts.last().expect("last opt"))
    );
    state.move_opt_focus(1);
    assert_eq!(state.focused_opt_id.as_deref(), Some(visible_opts[0]));

    let first_id = visible_opts[0];
    let was_selected = state.is_optimization_selected(first_id);
    assert!(state.toggle_focused_optimization());
    assert_eq!(state.is_optimization_selected(first_id), !was_selected);
    assert!(state.toggle_focused_optimization());
    assert_eq!(state.is_optimization_selected(first_id), was_selected);

    // Tier 1 opt-in gate blocks Space toggle on Tier 1 rows until allow_tier1 is enabled.
    state.set_allow_tier1(false);
    state.focused_opt_id = Some("appx_clipchamp".to_owned());
    assert!(!state.toggle_focused_optimization());
    assert!(!state.is_optimization_selected("appx_clipchamp"));
    state.set_allow_tier1(true);
    assert!(state.toggle_focused_optimization());
    assert!(state.is_optimization_selected("appx_clipchamp"));

    // Sub-mode toggle switches cleanly between Tweaks and Power/DNS/Presets.
    state.opt_sub_mode = OptSubMode::PowerDnsPresets;
    assert_eq!(state.opt_sub_mode, OptSubMode::PowerDnsPresets);

    // 3. [F2] APPS cursor Up/Down wraps cleanly & Space toggles app selection.
    state.switch_tab(NavTab::AppReplacements);
    let visible_apps = state.visible_app_ids();
    assert_eq!(visible_apps.len(), catalog.apps.len());
    state.focused_app_id = Some(visible_apps[0].clone());
    state.move_app_focus(-1);
    assert_eq!(
        state.focused_app_id.as_deref(),
        visible_apps.last().map(String::as_str)
    );
    state.move_app_focus(1);
    assert_eq!(
        state.focused_app_id.as_deref(),
        Some(visible_apps[0].as_str())
    );

    let app_was_selected = state.is_app_selected(&visible_apps[0]);
    assert!(state.toggle_focused_app());
    assert_eq!(state.is_app_selected(&visible_apps[0]), !app_was_selected);

    // 4. Palette jumps also synchronize console inspector focus fields.
    state.jump_to_palette_target(&PaletteTarget::Optimization {
        id: "privacy_advertising_id".to_owned(),
        category: OptimizationCategory::PrivacyTelemetry,
    });
    assert_eq!(state.opt_sub_mode, OptSubMode::Tweaks);
    assert_eq!(
        state.focused_opt_id.as_deref(),
        Some("privacy_advertising_id")
    );

    state.jump_to_palette_target(&PaletteTarget::App {
        id: "sumatrapdf".to_owned(),
        category: AppCategory::PdfViewer,
    });
    assert_eq!(state.focused_app_id.as_deref(), Some("sumatrapdf"));

    state.jump_to_palette_target(&PaletteTarget::Maintenance {
        task: MaintenanceTaskId::SfcScanNow,
    });
    assert_eq!(
        state.focused_maintenance_task,
        MaintenanceTaskId::SfcScanNow
    );
}

#[test]
fn console_log_ring_buffer_caps_and_records_commands() {
    let mut h = TestHarness::new();

    // Startup seeds an initial ready line and defaults to compact 3-line console pane.
    assert!(!h.state.console_log.is_empty());
    assert!(!h.state.console_log_expanded);
    h.state.toggle_console_log_expanded();
    assert!(h.state.console_log_expanded);
    h.state.toggle_console_log_expanded();
    assert!(!h.state.console_log_expanded);

    // Logging a worker command records a `$ ...` shell-style line with HH:MM:SS timestamp.
    h.state.log_worker_cmd(&WorkerCmd::RefreshDoctor);
    let last = h.state.console_log.last().expect("console line");
    assert_eq!(last.timestamp.len(), 8);
    assert!(last.text.starts_with("$ doctor"));

    // Worker completion event appends a result line to console_log.
    let before = h.state.console_log.len();
    assert!(h.worker.send(WorkerCmd::RefreshDoctor));
    let ev = h.recv_event_and_repaint();
    assert!(h.state.apply_event(ev).is_none());
    assert!(
        h.state.console_log.len() > before,
        "worker event completion must append to console_log"
    );

    // Ring buffer enforces CONSOLE_LOG_MAX_LINES strictly without unbounded growth.
    for idx in 0..(CONSOLE_LOG_MAX_LINES + 50) {
        h.state
            .push_console_log(Tone::Neutral, format!("line-{idx}"));
    }
    assert_eq!(h.state.console_log.len(), CONSOLE_LOG_MAX_LINES);
    assert_eq!(
        h.state.console_log.last().map(|l| l.text.as_str()),
        Some(format!("line-{}", CONSOLE_LOG_MAX_LINES + 49).as_str())
    );

    h.worker.shutdown();
}
