pub mod profile_io;
pub mod schema;
pub mod sync;
pub mod trust;
pub mod validator;

use std::fs;
use std::path::Path;

pub use profile_io::{
    load_user_profile, load_user_profile_from_str, save_user_profile, user_profile_from_builtin,
};
pub use schema::*;
pub use sync::{
    CACHED_CATALOG_FILENAME, CACHED_SIGNATURE_FILENAME, CatalogSyncOutcome, LoadedCatalog,
    cached_catalog_path, cached_signature_path, sync_catalog, sync_catalog_with_fetcher,
};
pub use trust::{
    CATALOG_SIGNATURE_SCHEMA_VERSION, CatalogSignature, CatalogSyncConfig, CatalogTrustState,
    DEFAULT_CATALOG_SIGNATURE_URL, DEFAULT_CATALOG_SYNC_URL, DEFAULT_MAX_CATALOG_BYTES,
    DEFAULT_MAX_SIGNATURE_BYTES, DEFAULT_SYNC_ALLOWED_HOSTS, EMBEDDED_CATALOG_KEY_ID,
    EMBEDDED_CATALOG_PUBLIC_KEY_B64, TrustedPublicKey, sign_catalog_bytes,
    verify_catalog_signature,
};
pub use validator::{ALLOWED_IFEO_TARGETS, validate_catalog, validate_user_profile};

/// Default catalog embedded directly into the WinDust binary at compile time.
pub const EMBEDDED_CATALOG_TOML: &str = include_str!("../catalog.toml");

impl Catalog {
    /// Loads and strictly validates the embedded default `catalog.toml`.
    pub fn load_embedded() -> Result<Self, CatalogError> {
        Self::load_from_str(EMBEDDED_CATALOG_TOML)
    }

    /// Parses and strictly validates a catalog from a TOML string.
    pub fn load_from_str(contents: &str) -> Result<Self, CatalogError> {
        let mut catalog: Self = toml::from_str(contents)?;
        normalize_catalog_display_strings(&mut catalog);
        validate_catalog(&catalog)?;
        Ok(catalog)
    }

    /// Reads, parses, and strictly validates an external `catalog.toml` (e.g. via `--catalog`).
    pub fn load_from_path(path: &Path) -> Result<Self, CatalogError> {
        let contents = fs::read_to_string(path)?;
        Self::load_from_str(&contents)
    }

    /// Returns all catalog applications belonging to the given stability [`Tier`].
    #[must_use]
    pub fn apps_by_tier(&self, tier: Tier) -> Vec<&AppEntry> {
        self.apps.iter().filter(|app| app.tier == tier).collect()
    }

    /// Resolves all [`AppEntry`] records referenced by a built-in profile ID.
    #[must_use]
    pub fn profile_apps(&self, profile_id: &str) -> Option<Vec<&AppEntry>> {
        let profile = self.find_profile(profile_id)?;
        let apps = profile
            .apps
            .iter()
            .filter_map(|app_id| self.find_app(app_id))
            .collect();
        Some(apps)
    }

    /// Returns all catalog applications in `category`, sorted by `(rank, name)`.
    #[must_use]
    pub fn apps_in_category(&self, category: AppCategory) -> Vec<&AppEntry> {
        let mut apps: Vec<&AppEntry> = self
            .apps
            .iter()
            .filter(|app| app.category == category)
            .collect();
        apps.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.name.cmp(&b.name)));
        apps
    }

    /// Returns all [`AppCategory`] variants present in the catalog in curated [`AppCategory::ALL`] order.
    #[must_use]
    pub fn categories_present(&self) -> Vec<AppCategory> {
        AppCategory::ALL
            .iter()
            .copied()
            .filter(|cat| self.apps.iter().any(|app| app.category == *cat))
            .collect()
    }
}

/// Normalizes legacy mixed-language display labels in memory without altering signed raw
/// `catalog.toml` bytes (preserving Ed25519 signature verification against `catalog.toml.sig`).
fn normalize_catalog_display_strings(catalog: &mut Catalog) {
    for app in &mut catalog.apps {
        if app.id == "everything" && app.name == "Everything (1.4 estable)" {
            app.name = "Everything (1.4 Stable)".to_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    const SAMPLE_VALID_SHA256: &str =
        "8f7a86405e7ac0cd9d9dcf28151a664c95ab430f9cb5025bc734effc5550e3e4";

    fn minimal_github_catalog(
        id: &str,
        repo: &str,
        url: &str,
        sha256: &str,
        executable: &str,
    ) -> String {
        format!(
            r#"
schema_version = 1

[[apps]]
id = "{id}"
name = "Test App"
description = "Unit test entry"
tier = "experimental"
category = "utility"
homepage = "https://github.com/{repo}"
license = "MIT"

[apps.github_release]
repo = "{repo}"
tag = "v1.0.0"
url = "{url}"
sha256 = "{sha256}"
install_kind = "portable_exe"
executable = "{executable}"

[[profiles]]
id = "test"
name = "Test Profile"
description = "Profile for tests"
tier = "experimental"
apps = ["{id}"]
tweaks = []
"#
        )
    }

    #[test]
    fn embedded_catalog_parses_and_validates() {
        let catalog = Catalog::load_embedded().expect("embedded catalog must be valid");
        assert_eq!(catalog.schema_version, SCHEMA_VERSION);

        let safe = catalog
            .find_profile("safe-debloat")
            .expect("safe-debloat profile missing");
        assert!(safe.apps.is_empty());
        assert!(!safe.tweaks.is_empty());
        assert!(!safe.optimizations.is_empty());
        assert!(
            !safe
                .optimizations
                .iter()
                .any(|id| id == "svc_wsearch_disable")
        );

        let stable = catalog
            .find_profile("stable")
            .expect("stable profile missing");
        assert!(stable.apps.contains(&"everything".to_string()));
        assert!(stable.apps.contains(&"krokiet".to_string()));
        assert!(stable.tweaks.contains(&TweakId::WSearchDisable));
        assert!(
            stable
                .optimizations
                .iter()
                .any(|id| id == "svc_wsearch_disable")
        );

        let performance = catalog
            .find_profile("performance")
            .expect("performance profile missing");
        assert!(performance.apps.contains(&"file-pilot".to_string()));
        assert!(performance.apps.contains(&"system-informer".to_string()));
        assert!(
            performance
                .optimizations
                .iter()
                .any(|id| id == "perf_enable_hags")
        );

        let everything = catalog
            .find_app("everything")
            .expect("everything app missing");
        // Raw embedded catalog.toml bytes remain untouched to preserve the offline-signed
        // production Ed25519 signature; load_from_str normalizes the legacy mixed-language label.
        assert_eq!(everything.name, "Everything (1.4 Stable)");
        assert_eq!(
            everything.winget.as_ref().map(|w| w.id.as_str()),
            Some("voidtools.Everything")
        );

        let rust_edge = catalog
            .find_profile("rust-edge")
            .expect("rust-edge profile missing");
        assert!(rust_edge.apps.contains(&"argus".to_string()));
        assert!(rust_edge.apps.contains(&"arke".to_string()));
        assert!(rust_edge.apps.contains(&"rustshot".to_string()));
        assert!(rust_edge.apps.contains(&"oculante".to_string()));
        assert!(
            rust_edge.ifeo_taskmgr_app.is_none(),
            "Argus portable exe does not ship argus-taskmgr-launcher.exe; ifeo_taskmgr_app must remain None"
        );

        let argus = catalog.find_app("argus").expect("argus app missing");
        assert!(
            argus.ifeo.is_none(),
            "Argus portable asset must not declare IFEO without verified launcher binary"
        );

        assert_eq!(catalog.apps.len(), 39);
        assert_eq!(catalog.categories_present().len(), AppCategory::ALL.len());

        for app in &catalog.apps {
            assert!(
                !app.author.trim().is_empty(),
                "missing author on {}",
                app.id
            );
            assert!(!app.stack.trim().is_empty(), "missing stack on {}", app.id);
            assert!(app.rank >= 1, "rank must be >= 1 on {}", app.id);
            assert!(
                !app.impact_note.trim().is_empty(),
                "missing impact_note on {}",
                app.id
            );
            if let Some(gh) = &app.github_release {
                assert!(validator::is_valid_sha256(&gh.sha256));
                assert!(gh.url.starts_with(&format!(
                    "https://github.com/{}/releases/download/",
                    gh.repo
                )));
            }
        }
    }

    #[test]
    fn rejects_unsupported_schema_version() {
        let raw = r#"
schema_version = 99
apps = []
profiles = []
"#;
        let err = Catalog::load_from_str(raw).expect_err("must reject wrong schema_version");
        assert!(matches!(
            err,
            CatalogError::UnsupportedSchemaVersion {
                found: 99,
                expected: SCHEMA_VERSION
            }
        ));
    }

    #[test]
    fn rejects_non_github_and_malformed_release_urls() {
        let bad_urls = [
            "https://evil.example.com/owner/repo/releases/download/v1.0.0/app.exe",
            "http://github.com/owner/repo/releases/download/v1.0.0/app.exe",
            "https://github.com/other/repo/releases/download/v1.0.0/app.exe",
            "https://github.com/owner/repo/archive/refs/tags/v1.0.0.zip",
            "https://github.com/owner/repo/releases/download/v1.0.0/../../evil/app.exe",
            "https://github.com/owner/repo/releases/download/v1.0.0/app.exe?token=abc",
            "https://user@github.com/owner/repo/releases/download/v1.0.0/app.exe",
        ];

        for bad_url in bad_urls {
            let toml = minimal_github_catalog(
                "demo",
                "owner/repo",
                bad_url,
                SAMPLE_VALID_SHA256,
                "app.exe",
            );
            let err = Catalog::load_from_str(&toml)
                .expect_err(&format!("URL must be rejected: {bad_url}"));
            assert!(
                matches!(err, CatalogError::Validation(_)),
                "expected Validation error for {bad_url}, got {err:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_short_and_placeholder_sha256() {
        let url = "https://github.com/owner/repo/releases/download/v1.0.0/app.exe";
        let bad_hashes = [
            "",
            "1234abcd",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
            "0000000000000000000000000000000000000000000000000000000000000000",
            "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "0101010101010101010101010101010101010101010101010101010101010101",
            "8f7a86405e7ac0cd9d9dcf28151a664c95ab430f9cb5025bc734effc5550e3e", // 63 chars
            "8f7a86405e7ac0cd9d9dcf28151a664c95ab430f9cb5025bc734effc5550e3e40", // 65 chars
        ];

        for bad_hash in bad_hashes {
            let toml = minimal_github_catalog("demo", "owner/repo", url, bad_hash, "app.exe");
            let err = Catalog::load_from_str(&toml)
                .expect_err(&format!("SHA-256 must be rejected: {bad_hash}"));
            assert!(
                matches!(err, CatalogError::Validation(_)),
                "expected Validation error for {bad_hash}, got {err:?}"
            );
        }
    }

    #[test]
    fn rejects_path_traversal_in_id_and_executable() {
        let url = "https://github.com/owner/repo/releases/download/v1.0.0/app.exe";

        for bad_id in [
            "../evil",
            "foo/bar",
            "foo\\bar",
            "UpperCase",
            "has space",
            "",
        ] {
            let toml =
                minimal_github_catalog(bad_id, "owner/repo", url, SAMPLE_VALID_SHA256, "app.exe");
            assert!(
                Catalog::load_from_str(&toml).is_err(),
                "ID must be rejected: {bad_id}"
            );
        }

        for bad_exe in [
            "../evil.exe",
            "sub/../evil.exe",
            "C:\\Windows\\System32\\cmd.exe",
            "C:evil.exe",
            "/evil.exe",
            "\\evil.exe",
            "./evil.exe",
            "",
        ] {
            let toml =
                minimal_github_catalog("demo", "owner/repo", url, SAMPLE_VALID_SHA256, bad_exe);
            assert!(
                Catalog::load_from_str(&toml).is_err(),
                "executable must be rejected: {bad_exe}"
            );
        }

        // Safe nested relative path must be accepted.
        let valid_nested = minimal_github_catalog(
            "demo",
            "owner/repo",
            url,
            SAMPLE_VALID_SHA256,
            "bin/app.exe",
        );
        assert!(Catalog::load_from_str(&valid_nested).is_ok());
    }

    #[test]
    fn rejects_invalid_winget_ids() {
        let bad_ids = [
            "",
            "voidtools.Everything --override evil",
            "-flag.inject",
            "pkg&calc.exe",
            "pkg|whoami",
            "pkg;dir",
            "pkg\"quote",
        ];

        for bad_id in bad_ids {
            assert!(
                !validator::is_valid_winget_id(bad_id),
                "winget id must be rejected: {bad_id}"
            );
        }

        for good_id in [
            "voidtools.Everything",
            "mpv-player.mpv-CI.MSVC",
            "M2Team.NanaZip",
            "SumatraPDF.SumatraPDF",
        ] {
            assert!(
                validator::is_valid_winget_id(good_id),
                "winget id must be accepted: {good_id}"
            );
        }
    }

    #[test]
    fn validates_ifeo_allowlist_and_argv1_passthrough() {
        let disallowed_target = r#"
schema_version = 1

[[apps]]
id = "shell-replacer"
name = "Bad Replacer"
description = "Attempts explorer.exe IFEO"
tier = "experimental"
category = "shell"
homepage = "https://example.com"
license = "MIT"

[apps.winget]
id = "Example.Shell"

[apps.ifeo]
target_exe = "explorer.exe"
launcher_executable = "launcher.exe"
supports_argv1_passthrough = true
"#;
        assert!(Catalog::load_from_str(disallowed_target).is_err());

        let missing_passthrough = r#"
schema_version = 1

[[apps]]
id = "taskmgr-bad"
name = "Bad TaskMgr"
description = "No argv1 passthrough"
tier = "experimental"
category = "system"
homepage = "https://example.com"
license = "MIT"

[apps.winget]
id = "Example.TaskMgr"

[apps.ifeo]
target_exe = "taskmgr.exe"
launcher_executable = "launcher.exe"
supports_argv1_passthrough = false
"#;
        assert!(Catalog::load_from_str(missing_passthrough).is_err());

        let valid_ifeo = r#"
schema_version = 1

[[apps]]
id = "taskmgr-good"
name = "Good TaskMgr"
description = "Supports argv1 passthrough"
tier = "experimental"
category = "system"
homepage = "https://example.com"
license = "MIT"

[apps.winget]
id = "Example.TaskMgr"

[apps.ifeo]
target_exe = "taskmgr.exe"
launcher_executable = "taskmgr-launcher.exe"
supports_argv1_passthrough = true

[[profiles]]
id = "custom"
name = "Custom"
description = "Uses verified IFEO launcher"
tier = "experimental"
apps = ["taskmgr-good"]
tweaks = ["ifeo_taskmgr"]
ifeo_taskmgr_app = "taskmgr-good"
"#;
        assert!(Catalog::load_from_str(valid_ifeo).is_ok());
    }

    #[test]
    fn rejects_external_catalog_with_invalid_entries() {
        let dir = tempdir().expect("create tempdir");
        let path = dir.path().join("custom-catalog.toml");
        let invalid = minimal_github_catalog(
            "demo",
            "owner/repo",
            "https://not-github.example/app.exe",
            "0000000000000000000000000000000000000000000000000000000000000000",
            "app.exe",
        );
        fs::write(&path, invalid).expect("write temp catalog");

        let err = Catalog::load_from_path(&path)
            .expect_err("external --catalog must enforce strict validation");
        assert!(matches!(err, CatalogError::Validation(_)));
    }

    #[test]
    fn user_profile_export_import_roundtrip() {
        let catalog = Catalog::load_embedded().expect("embedded catalog");
        let dir = tempdir().expect("create tempdir");

        for profile_id in ["safe-debloat", "stable", "performance", "rust-edge"] {
            let exported =
                user_profile_from_builtin(&catalog, profile_id).expect("build user profile");
            assert!(
                !exported.optimizations.is_empty(),
                "built-in profile {profile_id} must carry granular optimizations"
            );
            let file_path = dir.path().join(format!("{profile_id}.profile.toml"));
            save_user_profile(&file_path, &exported, &catalog).expect("save user profile");

            let loaded = load_user_profile(&file_path, &catalog).expect("load user profile");
            assert_eq!(loaded, exported);
        }

        // Reject user profile referencing unknown app.
        let bad_profile = UserProfileFile {
            schema_version: SCHEMA_VERSION,
            name: "Broken".to_string(),
            base_profile: Some("stable".to_string()),
            apps: vec!["does-not-exist".to_string()],
            tweaks: vec![TweakId::Win11Debloat],
            optimizations: vec![],
            ifeo_taskmgr_app: None,
        };
        let bad_path = dir.path().join("bad.profile.toml");
        assert!(save_user_profile(&bad_path, &bad_profile, &catalog).is_err());
    }

    #[test]
    fn query_helpers_filter_by_tier_and_profile() {
        let catalog = Catalog::load_embedded().expect("embedded catalog");
        let stable_apps = catalog.apps_by_tier(Tier::Stable);
        let exp_apps = catalog.apps_by_tier(Tier::Experimental);

        assert!(!stable_apps.is_empty());
        assert!(!exp_apps.is_empty());
        assert!(stable_apps.iter().all(|a| a.tier == Tier::Stable));
        assert!(exp_apps.iter().all(|a| a.tier == Tier::Experimental));

        let resolved = catalog
            .profile_apps("stable")
            .expect("stable profile exists");
        assert!(!resolved.is_empty());
        assert!(catalog.profile_apps("nonexistent").is_none());
    }

    #[test]
    fn rejects_duplicate_ids_and_broken_profile_references() {
        let dup_apps = r#"
schema_version = 1

[[apps]]
id = "dup"
name = "First"
description = "First"
tier = "stable"
category = "utility"
homepage = "https://example.com"
license = "MIT"
[apps.winget]
id = "Example.First"

[[apps]]
id = "dup"
name = "Second"
description = "Second"
tier = "stable"
category = "utility"
homepage = "https://example.com"
license = "MIT"
[apps.winget]
id = "Example.Second"
"#;
        assert!(Catalog::load_from_str(dup_apps).is_err());

        let unknown_ref = r#"
schema_version = 1

[[apps]]
id = "tool"
name = "Tool"
description = "Tool"
tier = "stable"
category = "utility"
homepage = "https://example.com"
license = "MIT"
[apps.winget]
id = "Example.Tool"

[[profiles]]
id = "broken"
name = "Broken"
description = "References missing app"
tier = "stable"
apps = ["tool", "ghost"]
tweaks = []
"#;
        assert!(Catalog::load_from_str(unknown_ref).is_err());

        let missing_ifeo_app = r#"
schema_version = 1

[[apps]]
id = "tool"
name = "Tool"
description = "No IFEO"
tier = "stable"
category = "utility"
homepage = "https://example.com"
license = "MIT"
[apps.winget]
id = "Example.Tool"

[[profiles]]
id = "broken-ifeo"
name = "Broken IFEO"
description = "Enables ifeo_taskmgr without app"
tier = "stable"
apps = ["tool"]
tweaks = ["ifeo_taskmgr"]
"#;
        assert!(Catalog::load_from_str(missing_ifeo_app).is_err());

        let incapable_ifeo_app = r#"
schema_version = 1

[[apps]]
id = "tool"
name = "Tool"
description = "No IFEO"
tier = "stable"
category = "utility"
homepage = "https://example.com"
license = "MIT"
[apps.winget]
id = "Example.Tool"

[[profiles]]
id = "broken-ifeo-2"
name = "Broken IFEO 2"
description = "Points ifeo_taskmgr_app to app lacking ifeo capability"
tier = "stable"
apps = ["tool"]
tweaks = ["ifeo_taskmgr"]
ifeo_taskmgr_app = "tool"
"#;
        assert!(Catalog::load_from_str(incapable_ifeo_app).is_err());
    }

    #[test]
    fn category_helpers_aliases_and_ranking_work() {
        let catalog = Catalog::load_embedded().expect("embedded catalog");

        for &cat in AppCategory::ALL {
            assert!(!cat.title().is_empty());
            assert!(!cat.replaces_label().is_empty());
            assert!(!cat.as_str().is_empty());

            let ranked = catalog.apps_in_category(cat);
            assert!(
                !ranked.is_empty(),
                "category {:?} must have at least one app",
                cat
            );
            assert!(
                ranked.windows(2).all(|w| w[0].rank <= w[1].rank),
                "category {:?} apps must be sorted by rank",
                cat
            );
        }

        // Verify legacy v0.1 category names still deserialize via serde aliases.
        let legacy_toml = r#"
schema_version = 1

[[apps]]
id = "legacy-viewer"
name = "Legacy Viewer"
description = "Uses legacy category alias"
tier = "stable"
category = "viewer"
homepage = "https://example.com"
license = "MIT"
[apps.winget]
id = "Example.Viewer"
"#;
        let parsed = Catalog::load_from_str(legacy_toml).expect("legacy category alias must parse");
        assert_eq!(parsed.apps[0].category, AppCategory::PhotoViewer);
        assert_eq!(parsed.apps[0].rank, 1);

        // Reject rank = 0 and invalid optimization IDs.
        let bad_rank = r#"
schema_version = 1

[[apps]]
id = "zero-rank"
name = "Zero Rank"
description = "Invalid rank"
tier = "stable"
category = "editor"
homepage = "https://example.com"
license = "MIT"
rank = 0
[apps.winget]
id = "Example.Zero"
"#;
        assert!(Catalog::load_from_str(bad_rank).is_err());

        let bad_opt = r#"
schema_version = 1
apps = []

[[profiles]]
id = "bad-opt"
name = "Bad Opt"
description = "Invalid optimization id"
tier = "stable"
apps = []
tweaks = []
optimizations = ["../escape"]
"#;
        assert!(Catalog::load_from_str(bad_opt).is_err());
    }
}
