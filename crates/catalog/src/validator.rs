use std::collections::HashSet;
use std::path::{Component, Path};

use url::Url;

use crate::schema::{
    AppEntry, AutostartSpec, Catalog, CatalogError, GitHubReleaseSource, IfeoCapability,
    ProfileDef, SCHEMA_VERSION, TweakId, UserProfileFile, WinGetSource,
};

/// Executables permitted as Image File Execution Options (IFEO) targets in MVP v0.1.
/// `explorer.exe` and all other system binaries are strictly forbidden.
pub const ALLOWED_IFEO_TARGETS: &[&str] = &["taskmgr.exe"];

/// Validates an entire [`Catalog`] (whether embedded or loaded via `--catalog`).
pub fn validate_catalog(catalog: &Catalog) -> Result<(), CatalogError> {
    if catalog.schema_version != SCHEMA_VERSION {
        return Err(CatalogError::UnsupportedSchemaVersion {
            found: catalog.schema_version,
            expected: SCHEMA_VERSION,
        });
    }

    let mut errors = Vec::new();
    let mut seen_app_ids = HashSet::new();

    for (idx, app) in catalog.apps.iter().enumerate() {
        validate_app(app, idx, &mut seen_app_ids, &mut errors);
    }

    let mut seen_profile_ids = HashSet::new();
    for (idx, profile) in catalog.profiles.iter().enumerate() {
        validate_profile(profile, idx, catalog, &mut seen_profile_ids, &mut errors);
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(CatalogError::Validation(errors.join("\n")))
    }
}

/// Validates a user-exported or user-supplied [`UserProfileFile`] against an active [`Catalog`].
pub fn validate_user_profile(
    profile: &UserProfileFile,
    catalog: &Catalog,
) -> Result<(), CatalogError> {
    if profile.schema_version != SCHEMA_VERSION {
        return Err(CatalogError::UnsupportedSchemaVersion {
            found: profile.schema_version,
            expected: SCHEMA_VERSION,
        });
    }

    let mut errors = Vec::new();

    if profile.name.trim().is_empty() {
        errors.push("user profile 'name' must not be empty".to_string());
    }

    if let Some(base_id) = &profile.base_profile
        && catalog.find_profile(base_id).is_none()
    {
        errors.push(format!(
            "user profile references unknown base_profile '{base_id}'"
        ));
    }

    let mut seen_apps = HashSet::new();
    for app_id in &profile.apps {
        if !seen_apps.insert(app_id.as_str()) {
            errors.push(format!("user profile lists duplicate app '{app_id}'"));
        }
        if catalog.find_app(app_id).is_none() {
            errors.push(format!("user profile references unknown app '{app_id}'"));
        }
    }

    let mut seen_tweaks = HashSet::new();
    for tweak in &profile.tweaks {
        if !seen_tweaks.insert(*tweak) {
            errors.push(format!(
                "user profile lists duplicate tweak '{}'",
                tweak.as_str()
            ));
        }
    }

    validate_optimization_ids("user profile", &profile.optimizations, &mut errors);

    validate_ifeo_profile_link(
        "user profile",
        &profile.apps,
        &profile.tweaks,
        profile.ifeo_taskmgr_app.as_deref(),
        catalog,
        &mut errors,
    );

    if errors.is_empty() {
        Ok(())
    } else {
        Err(CatalogError::Validation(errors.join("\n")))
    }
}

/// Returns `true` if `id` is a non-empty safe identifier matching `[a-z0-9_-]+`
/// (with no path traversal or path separators).
#[must_use]
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains("..")
        && !id.contains('/')
        && !id.contains('\\')
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

/// Returns `true` if `path` is a safe relative path (no `..`, no `.`, no drive letter,
/// no leading slash, no colon, no control characters).
#[must_use]
pub fn is_safe_relative_path(raw: &str) -> bool {
    if raw.is_empty() || raw.trim() != raw {
        return false;
    }
    if raw.starts_with('/') || raw.starts_with('\\') || raw.contains(':') {
        return false;
    }
    if raw.chars().any(char::is_control) {
        return false;
    }

    let mut segment_count = 0usize;
    for segment in raw.split(['/', '\\']) {
        if segment.is_empty() || segment == "." || segment == ".." {
            return false;
        }
        segment_count += 1;
    }
    if segment_count == 0 {
        return false;
    }

    Path::new(raw)
        .components()
        .all(|comp| matches!(comp, Component::Normal(_)))
}

/// Returns `true` if `digest` is a non-trivial, non-placeholder 64-character hex SHA-256 string.
#[must_use]
pub fn is_valid_sha256(digest: &str) -> bool {
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }

    let lower = digest.to_ascii_lowercase();
    let bytes = lower.as_bytes();

    // Reject single-character placeholders (e.g. all zeros, all 'a', all 'f') and
    // short repeating patterns (e.g. "deadbeef" x8, "0123456789abcdef" x4).
    for period in [1usize, 2, 4, 8, 16] {
        if bytes.chunks(period).all(|chunk| chunk == &bytes[..period]) {
            return false;
        }
    }

    // A genuine 256-bit cryptographic digest spans many distinct hex nibbles;
    // reject low-entropy placeholder strings with fewer than 6 unique hex chars.
    let distinct: HashSet<u8> = bytes.iter().copied().collect();
    distinct.len() >= 6
}

/// Returns `true` if `repo` has strict `owner/name` format suitable for GitHub URLs.
#[must_use]
pub fn is_valid_github_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let Some(owner) = parts.next() else {
        return false;
    };
    let Some(name) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }

    is_valid_github_segment(owner) && is_valid_github_segment(name)
}

fn is_valid_github_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && !seg.contains("..")
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Returns `true` if `id` is a non-empty WinGet package identifier without whitespace,
/// control characters, leading hyphens, or shell metacharacters.
#[must_use]
pub fn is_valid_winget_id(id: &str) -> bool {
    if id.is_empty() || id.starts_with('-') {
        return false;
    }

    const FORBIDDEN_METACHARS: &[char] = &[
        '&', '|', ';', '<', '>', '^', '%', '!', '"', '\'', '`', '$', '(', ')', '{', '}', '\\', '/',
        '*', '?', ':', ',', '=', '@', '#', '~', '[', ']',
    ];

    !id.chars()
        .any(|c| c.is_whitespace() || c.is_control() || FORBIDDEN_METACHARS.contains(&c))
}

/// Returns `true` if `target` is in [`ALLOWED_IFEO_TARGETS`].
#[must_use]
pub fn is_allowed_ifeo_target(target: &str) -> bool {
    ALLOWED_IFEO_TARGETS
        .iter()
        .any(|allowed| target.eq_ignore_ascii_case(allowed))
}

fn validate_app(
    app: &AppEntry,
    idx: usize,
    seen_ids: &mut HashSet<String>,
    errors: &mut Vec<String>,
) {
    let label = if app.id.is_empty() {
        format!("apps[{idx}]")
    } else {
        format!("app '{}'", app.id)
    };

    if !is_valid_id(&app.id) {
        errors.push(format!(
            "{label}: invalid id '{}' (must match [a-z0-9_-]+ with no path traversal or separators)",
            app.id
        ));
    } else if !seen_ids.insert(app.id.clone()) {
        errors.push(format!("{label}: duplicate app id '{}'", app.id));
    }

    if app.name.trim().is_empty() {
        errors.push(format!("{label}: name must not be empty"));
    }

    if app.rank == 0 {
        errors.push(format!("{label}: rank must be >= 1"));
    }

    if let Some(repo) = &app.github_repo
        && !is_valid_github_repo(repo)
    {
        errors.push(format!(
            "{label}: invalid github_repo '{repo}' (expected 'owner/name')"
        ));
    }

    if app.winget.is_none() && app.github_release.is_none() {
        errors.push(format!(
            "{label}: must declare at least one package source ('winget' or 'github_release')"
        ));
    }

    if let Some(winget) = &app.winget {
        validate_winget(&label, winget, errors);
    }

    if let Some(gh) = &app.github_release {
        validate_github_release(&label, gh, errors);
    }

    if let Some(autostart) = &app.autostart {
        validate_autostart(&label, autostart, errors);
    }

    if let Some(ifeo) = &app.ifeo {
        validate_ifeo_capability(&label, ifeo, errors);
    }
}

fn validate_winget(label: &str, winget: &WinGetSource, errors: &mut Vec<String>) {
    if !is_valid_winget_id(&winget.id) {
        errors.push(format!(
            "{label}: invalid winget id '{}' (must be non-empty without whitespace, leading '-', or shell metacharacters)",
            winget.id
        ));
    }
}

fn validate_github_release(label: &str, gh: &GitHubReleaseSource, errors: &mut Vec<String>) {
    let repo_valid = is_valid_github_repo(&gh.repo);
    if !repo_valid {
        errors.push(format!(
            "{label}: invalid github_release.repo '{}' (expected 'owner/name')",
            gh.repo
        ));
    }

    if gh.tag.is_empty()
        || gh.tag.chars().any(|c| c.is_whitespace() || c.is_control())
        || gh.tag.contains('/')
        || gh.tag.contains('\\')
        || gh.tag.contains("..")
    {
        errors.push(format!("{label}: invalid github_release.tag '{}'", gh.tag));
    }

    let expected_prefix = format!("https://github.com/{}/releases/download/", gh.repo);
    match Url::parse(&gh.url) {
        Ok(parsed) => {
            let strict_host = parsed.scheme() == "https"
                && parsed.host_str() == Some("github.com")
                && parsed.port().is_none()
                && parsed.username().is_empty()
                && parsed.password().is_none();

            let has_traversal_segment = gh.url.contains("..")
                || gh.url.contains('\\')
                || parsed
                    .path_segments()
                    .map(|mut segs| segs.any(|s| s.is_empty() || s == "." || s == ".."))
                    .unwrap_or(true);

            let canonical_matches_raw = parsed.as_str() == gh.url;
            let starts_with_prefix = repo_valid
                && gh.url.starts_with(&expected_prefix)
                && parsed.as_str().starts_with(&expected_prefix);
            let remainder = parsed.as_str().strip_prefix(&expected_prefix).unwrap_or("");
            let has_tag_and_asset = remainder.split('/').count() >= 2;

            if !strict_host
                || !canonical_matches_raw
                || !starts_with_prefix
                || !has_tag_and_asset
                || has_traversal_segment
                || parsed.query().is_some()
                || parsed.fragment().is_some()
            {
                errors.push(format!(
                    "{label}: invalid github_release.url '{}' (must strictly start with '{expected_prefix}' and point directly to a release asset)",
                    gh.url
                ));
            }
        }
        Err(err) => {
            errors.push(format!(
                "{label}: malformed github_release.url '{}': {err}",
                gh.url
            ));
        }
    }

    if !is_valid_sha256(&gh.sha256) {
        errors.push(format!(
            "{label}: invalid github_release.sha256 '{}' (must be 64 non-placeholder hex chars)",
            gh.sha256
        ));
    }

    if !is_safe_relative_path(&gh.executable) {
        errors.push(format!(
            "{label}: invalid github_release.executable '{}' (must be a safe relative path without '..', drive letters, or leading slashes)",
            gh.executable
        ));
    }
}

fn validate_autostart(label: &str, autostart: &AutostartSpec, errors: &mut Vec<String>) {
    if autostart.run_value_name.trim().is_empty()
        || autostart
            .run_value_name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | '/'))
    {
        errors.push(format!(
            "{label}: invalid autostart.run_value_name '{}'",
            autostart.run_value_name
        ));
    }

    if !is_safe_relative_path(&autostart.relative_executable) {
        errors.push(format!(
            "{label}: invalid autostart.relative_executable '{}'",
            autostart.relative_executable
        ));
    }
}

fn validate_ifeo_capability(label: &str, ifeo: &IfeoCapability, errors: &mut Vec<String>) {
    if !is_allowed_ifeo_target(&ifeo.target_exe) {
        errors.push(format!(
            "{label}: forbidden ifeo.target_exe '{}' (allowed: {})",
            ifeo.target_exe,
            ALLOWED_IFEO_TARGETS.join(", ")
        ));
    }

    if !ifeo.supports_argv1_passthrough {
        errors.push(format!(
            "{label}: ifeo.supports_argv1_passthrough must be true to declare an IFEO capability"
        ));
    }

    if !is_safe_relative_path(&ifeo.launcher_executable) {
        errors.push(format!(
            "{label}: invalid ifeo.launcher_executable '{}' (must be a safe relative path)",
            ifeo.launcher_executable
        ));
    }
}

fn validate_profile(
    profile: &ProfileDef,
    idx: usize,
    catalog: &Catalog,
    seen_ids: &mut HashSet<String>,
    errors: &mut Vec<String>,
) {
    let label = if profile.id.is_empty() {
        format!("profiles[{idx}]")
    } else {
        format!("profile '{}'", profile.id)
    };

    if !is_valid_id(&profile.id) {
        errors.push(format!(
            "{label}: invalid id '{}' (must match [a-z0-9_-]+ with no path traversal or separators)",
            profile.id
        ));
    } else if !seen_ids.insert(profile.id.clone()) {
        errors.push(format!("{label}: duplicate profile id '{}'", profile.id));
    }

    if profile.name.trim().is_empty() {
        errors.push(format!("{label}: name must not be empty"));
    }

    let mut seen_apps = HashSet::new();
    for app_id in &profile.apps {
        if !seen_apps.insert(app_id.as_str()) {
            errors.push(format!("{label}: lists duplicate app '{app_id}'"));
        }
        if catalog.find_app(app_id).is_none() {
            errors.push(format!("{label}: references unknown app '{app_id}'"));
        }
    }

    let mut seen_tweaks = HashSet::new();
    for tweak in &profile.tweaks {
        if !seen_tweaks.insert(*tweak) {
            errors.push(format!(
                "{label}: lists duplicate tweak '{}'",
                tweak.as_str()
            ));
        }
    }

    validate_optimization_ids(&label, &profile.optimizations, errors);

    validate_ifeo_profile_link(
        &label,
        &profile.apps,
        &profile.tweaks,
        profile.ifeo_taskmgr_app.as_deref(),
        catalog,
        errors,
    );
}

fn validate_ifeo_profile_link(
    label: &str,
    apps: &[String],
    tweaks: &[TweakId],
    ifeo_taskmgr_app: Option<&str>,
    catalog: &Catalog,
    errors: &mut Vec<String>,
) {
    let has_ifeo_tweak = tweaks.contains(&TweakId::IfeoTaskmgr);

    if has_ifeo_tweak && ifeo_taskmgr_app.is_none() {
        errors.push(format!(
            "{label}: includes tweak '{}' but does not specify 'ifeo_taskmgr_app'",
            TweakId::IfeoTaskmgr.as_str()
        ));
    }

    if let Some(app_id) = ifeo_taskmgr_app {
        if !apps.iter().any(|id| id == app_id) {
            errors.push(format!(
                "{label}: ifeo_taskmgr_app '{app_id}' must also be listed in profile apps"
            ));
        }

        match catalog.find_app(app_id) {
            None => {
                errors.push(format!(
                    "{label}: ifeo_taskmgr_app references unknown app '{app_id}'"
                ));
            }
            Some(app) => match &app.ifeo {
                None => {
                    errors.push(format!(
                        "{label}: ifeo_taskmgr_app '{app_id}' does not declare an IFEO capability"
                    ));
                }
                Some(cap) => {
                    if !is_allowed_ifeo_target(&cap.target_exe) {
                        errors.push(format!(
                            "{label}: ifeo_taskmgr_app '{app_id}' targets disallowed executable '{}'",
                            cap.target_exe
                        ));
                    }
                    if !cap.supports_argv1_passthrough {
                        errors.push(format!(
                            "{label}: ifeo_taskmgr_app '{app_id}' does not support argv[1] passthrough"
                        ));
                    }
                }
            },
        }
    }
}

fn validate_optimization_ids(label: &str, optimizations: &[String], errors: &mut Vec<String>) {
    let mut seen = HashSet::new();
    for opt_id in optimizations {
        if !is_valid_id(opt_id) {
            errors.push(format!(
                "{label}: invalid optimization id '{opt_id}' (must match [a-z0-9_-]+)"
            ));
        } else if !seen.insert(opt_id.as_str()) {
            errors.push(format!("{label}: lists duplicate optimization '{opt_id}'"));
        }
    }
}
