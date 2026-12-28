use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use tempfile::tempdir;
use windust_catalog::{AppCategory, Catalog, Tier};
use windust_core::{
    CheckSeverity, DriftItem, PlanStep, ResolvedProvider, RollbackTarget, SessionKind,
    SessionStatus, WinDustPaths,
};
use windust_winops::{
    InstallProbe, MockSystemBackend, OptimizationCategory, OptimizationSafety, RegHive, RegValue,
    RegistryKeySpec, ServiceStartType, all_optimizations, find_optimization,
    optimizations_by_category,
};

use crate::present::{
    contains_emoji, describe_drift_item, describe_optimization_details, describe_plan_step,
    format_app_sources, format_preset_title, format_probe, format_provider, format_rank_badge,
    format_reg_value, format_safety, format_service_start, format_session_kind,
    format_session_status, format_severity, format_stars, format_tier, plan_step_group,
};
use crate::state::{AppTierFilter, GuiState, NavTab, OptSafetyFilter};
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
        let dir = tempdir().expect("create tempdir");
        let dir_path = dir.path().to_path_buf();
        let paths = WinDustPaths::from_home(dir_path.join("windust_home"));
        let catalog = Arc::new(Catalog::load_embedded().expect("embedded catalog"));
        let backend = Arc::new(MockSystemBackend::new());
        let repaints = Arc::new(AtomicUsize::new(0));
        let (repaint_tx, repaint_rx) = mpsc::channel();
        let repaints_clone = Arc::clone(&repaints);
        let notifier: RepaintNotifier = Arc::new(move || {
            repaints_clone.fetch_add(1, Ordering::SeqCst);
            let _ = repaint_tx.send(());
        });

        let worker = WorkerHandle::spawn(
            Arc::clone(&backend) as Arc<dyn windust_winops::SystemBackend>,
            Arc::clone(&catalog),
            paths.clone(),
            notifier,
        );
        let state = GuiState::new(catalog, paths, "glow");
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
        windust_winops::OptimizationAction::Service { .. } => unreachable!(),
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
    let mut state = GuiState::new(Arc::clone(&catalog), paths, "glow");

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

    for tab in [
        NavTab::Optimizations,
        NavTab::AppReplacements,
        NavTab::PlanApply,
        NavTab::Doctor,
        NavTab::Rollback,
    ] {
        assert!(!contains_emoji(tab.title()));
        assert!(!contains_emoji(tab.subtitle()));
    }

    for safety in [OptimizationSafety::Safe, OptimizationSafety::OptIn] {
        assert!(!contains_emoji(format_safety(safety).0));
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

    let sample_step = PlanStep::ConfigureService {
        optimization_id: "svc_wsearch_disable".to_owned(),
        title: "Disable Windows Search (WSearch)".to_owned(),
        service_name: "WSearch".to_owned(),
        desired_start_type: ServiceStartType::Disabled,
        desired_running: false,
        requires_app: Some("everything".to_owned()),
    };
    assert!(!contains_emoji(plan_step_group(&sample_step)));
    let (step_title, step_detail) = describe_plan_step(&sample_step);
    assert!(!contains_emoji(&step_title));
    assert!(!contains_emoji(&step_detail));
    assert!(!contains_emoji(&format_service_start(
        ServiceStartType::Disabled
    )));
    assert!(!contains_emoji(&format_reg_value(Some(&RegValue::Dword(
        1
    )))));

    let sample_drift = DriftItem::RegistryPolicy {
        key: RegistryKeySpec {
            hive: RegHive::Hklm,
            path: r"SOFTWARE\Policies\Microsoft\Edge".to_owned(),
            name: "HubsSidebarEnabled".to_owned(),
        },
        expected: Some(RegValue::Dword(0)),
        actual: None,
        description: "Disable Edge sidebar".to_owned(),
        requires_admin: true,
    };
    let (pill, title, expected, actual) = describe_drift_item(&sample_drift);
    assert!(!contains_emoji(pill));
    assert!(!contains_emoji(&title));
    assert!(!contains_emoji(&expected));
    assert!(!contains_emoji(&actual));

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
