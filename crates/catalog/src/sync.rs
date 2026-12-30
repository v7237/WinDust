use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::blocking::Client;
use reqwest::redirect;

use crate::schema::{Catalog, CatalogError};
use crate::trust::{
    CatalogSignature, CatalogSyncConfig, CatalogTrustState, DEFAULT_MAX_CATALOG_BYTES,
    DEFAULT_MAX_SIGNATURE_BYTES, is_allowed_sync_url_for_hosts, verify_catalog_signature,
};

/// Filename of the locally cached signed catalog inside the WinDust cache directory.
pub const CACHED_CATALOG_FILENAME: &str = "catalog.toml";

/// Filename of the detached Ed25519 signature envelope paired with [`CACHED_CATALOG_FILENAME`].
pub const CACHED_SIGNATURE_FILENAME: &str = "catalog.toml.sig";

/// Maximum redirect hops permitted during explicit `catalog sync` HTTPS downloads.
const MAX_REDIRECT_HOPS: usize = 10;

/// Monotonic counter used to guarantee unique sibling temp filenames for atomic cache writes.
static ATOMIC_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returns the expected path to the cached `catalog.toml` inside `cache_dir`.
#[must_use]
pub fn cached_catalog_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(CACHED_CATALOG_FILENAME)
}

/// Returns the expected path to the cached `catalog.toml.sig` inside `cache_dir`.
#[must_use]
pub fn cached_signature_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(CACHED_SIGNATURE_FILENAME)
}

/// Result of loading the best available local catalog (`SignedCache` or safe `Embedded` fallback).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedCatalog {
    pub catalog: Catalog,
    pub trust: CatalogTrustState,
    pub source_path: Option<PathBuf>,
    pub fallback_reason: Option<String>,
}

/// Result of an explicit, user-triggered signed catalog synchronization (`catalog sync`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSyncOutcome {
    pub catalog: Catalog,
    pub trust: CatalogTrustState,
    pub cached_catalog_path: PathBuf,
    pub cached_signature_path: PathBuf,
}

impl Catalog {
    /// Loads the best locally available catalog without performing any network traffic.
    ///
    /// Inspects `cache_dir/catalog.toml` and `cache_dir/catalog.toml.sig` in read-only mode.
    /// The cached catalog is accepted ONLY if:
    /// 1. Both files exist and are within size limits (`max_catalog_bytes`, `max_signature_bytes`).
    /// 2. The detached [`CatalogSignature`] parses and passes strict Ed25519 verification
    ///    (`verify_strict`) against `config.trusted_keys`.
    /// 3. The catalog TOML passes full strict schema, URL, IFEO, and SHA-256 validation.
    ///
    /// On ANY missing file, I/O error, size overflow, tampered byte, invalid signature, or schema
    /// error, this method safely falls back to [`Catalog::load_embedded`] with
    /// [`CatalogTrustState::Embedded`] and a clean human-readable `fallback_reason`.
    #[must_use]
    pub fn load_best(cache_dir: &Path, config: &CatalogSyncConfig) -> LoadedCatalog {
        match try_load_verified_cache(cache_dir, config) {
            Ok(loaded) => loaded,
            Err(reason) => LoadedCatalog {
                catalog: Self::load_embedded()
                    .expect("embedded catalog.toml compiled into WinDust must always be valid"),
                trust: CatalogTrustState::Embedded,
                source_path: None,
                fallback_reason: Some(reason),
            },
        }
    }
}

fn try_load_verified_cache(
    cache_dir: &Path,
    config: &CatalogSyncConfig,
) -> Result<LoadedCatalog, String> {
    let catalog_path = cached_catalog_path(cache_dir);
    let signature_path = cached_signature_path(cache_dir);

    let catalog_exists = catalog_path.is_file();
    let sig_exists = signature_path.is_file();
    if !catalog_exists && !sig_exists {
        return Err("no cached catalog present; using embedded catalog".to_owned());
    }
    if !catalog_exists {
        return Err(format!(
            "cached catalog file missing at {}; using embedded catalog",
            catalog_path.display()
        ));
    }
    if !sig_exists {
        return Err(format!(
            "cached catalog signature missing at {}; using embedded catalog",
            signature_path.display()
        ));
    }

    let max_catalog_bytes = config.max_catalog_bytes.min(DEFAULT_MAX_CATALOG_BYTES);
    let max_signature_bytes = config.max_signature_bytes.min(DEFAULT_MAX_SIGNATURE_BYTES);

    let raw_catalog_bytes = read_file_bounded(&catalog_path, max_catalog_bytes).map_err(|err| {
        format!("cached catalog rejected ({err}); falling back to embedded catalog")
    })?;
    let raw_sig_bytes = read_file_bounded(&signature_path, max_signature_bytes).map_err(|err| {
        format!("cached catalog signature rejected ({err}); falling back to embedded catalog")
    })?;

    let sig_str = std::str::from_utf8(&raw_sig_bytes).map_err(|err| {
        format!("cached catalog signature is not valid UTF-8 ({err}); falling back to embedded")
    })?;
    let sig = CatalogSignature::from_toml_str(sig_str).map_err(|err| {
        format!("cached catalog signature failed to parse ({err}); falling back to embedded")
    })?;

    let synced_at = fs::metadata(&catalog_path)
        .and_then(|meta| meta.modified())
        .ok()
        .map(DateTime::<Utc>::from)
        .unwrap_or(sig.signed_at);

    let trust = verify_catalog_signature(&raw_catalog_bytes, &sig, &config.trusted_keys, synced_at)
        .map_err(|err| {
            format!(
                "cached catalog signature verification failed ({err}); falling back to embedded"
            )
        })?;

    let catalog_str = std::str::from_utf8(&raw_catalog_bytes).map_err(|err| {
        format!("cached catalog is not valid UTF-8 ({err}); falling back to embedded")
    })?;
    let catalog = Catalog::load_from_str(catalog_str).map_err(|err| {
        format!("cached catalog failed strict validation ({err}); falling back to embedded")
    })?;

    Ok(LoadedCatalog {
        catalog,
        trust,
        source_path: Some(catalog_path),
        fallback_reason: None,
    })
}

/// Synchronizes a signed remote catalog using a caller-supplied fetcher function.
///
/// Security invariants:
/// 1. Validates `config.validate_urls()` (strictly HTTPS on `config.allowed_hosts`) BEFORE
///    calling `fetcher`.
/// 2. Enforces `config.max_catalog_bytes` (capped at 5 MiB) and `config.max_signature_bytes`
///    (capped at 8 KiB).
/// 3. Verifies the detached Ed25519 signature (`verify_strict`) AND runs full strict schema +
///    SHA-256 catalog validation BEFORE writing anything to `cache_dir`.
/// 4. Writes `cache_dir/catalog.toml` and `cache_dir/catalog.toml.sig` atomically via
///    `tmp -> sync_all -> rename`, preserving any previously valid cache on failure.
pub fn sync_catalog_with_fetcher<F>(
    config: &CatalogSyncConfig,
    cache_dir: &Path,
    fetcher: F,
) -> Result<CatalogSyncOutcome, CatalogError>
where
    F: Fn(&str, u64) -> Result<Vec<u8>, CatalogError>,
{
    config.validate_urls()?;

    let max_catalog_bytes = config.max_catalog_bytes.min(DEFAULT_MAX_CATALOG_BYTES);
    let max_signature_bytes = config.max_signature_bytes.min(DEFAULT_MAX_SIGNATURE_BYTES);

    let raw_catalog_bytes = fetcher(&config.catalog_url, max_catalog_bytes)?;
    if (raw_catalog_bytes.len() as u64) > max_catalog_bytes {
        return Err(CatalogError::PayloadTooLarge {
            url: config.catalog_url.clone(),
            max_bytes: max_catalog_bytes,
        });
    }

    let raw_sig_bytes = fetcher(&config.signature_url, max_signature_bytes)?;
    if (raw_sig_bytes.len() as u64) > max_signature_bytes {
        return Err(CatalogError::PayloadTooLarge {
            url: config.signature_url.clone(),
            max_bytes: max_signature_bytes,
        });
    }

    let sig_str = std::str::from_utf8(&raw_sig_bytes).map_err(|err| {
        CatalogError::SignatureVerification(format!("signature envelope is not valid UTF-8: {err}"))
    })?;
    let sig = CatalogSignature::from_toml_str(sig_str)?;

    let synced_at = Utc::now();
    let trust =
        verify_catalog_signature(&raw_catalog_bytes, &sig, &config.trusted_keys, synced_at)?;

    let catalog_str = std::str::from_utf8(&raw_catalog_bytes).map_err(|err| {
        CatalogError::Validation(format!("downloaded catalog is not valid UTF-8: {err}"))
    })?;
    let catalog = Catalog::load_from_str(catalog_str)?;

    let catalog_dest = cached_catalog_path(cache_dir);
    let sig_dest = cached_signature_path(cache_dir);
    write_verified_cache_atomically(cache_dir, &raw_catalog_bytes, &raw_sig_bytes)?;

    Ok(CatalogSyncOutcome {
        catalog,
        trust,
        cached_catalog_path: catalog_dest,
        cached_signature_path: sig_dest,
    })
}

/// Performs an explicit, user-triggered HTTPS catalog sync with per-hop redirect allowlist
/// validation, streaming byte caps, strict Ed25519 signature verification, and atomic cache writes.
///
/// Invariant: WinDust MUST NEVER call this automatically at startup; invoke strictly on explicit
/// user action (`windust catalog sync` or GUI `Sync Catalog`).
pub fn sync_catalog(
    config: &CatalogSyncConfig,
    cache_dir: &Path,
) -> Result<CatalogSyncOutcome, CatalogError> {
    config.validate_urls()?;

    let allowed_hosts = config.allowed_hosts.clone();
    let policy = redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("too many redirects");
        }
        let next_url = attempt.url().as_str().to_owned();
        if !is_allowed_sync_url_for_hosts(&next_url, &allowed_hosts) {
            return attempt.error(format!("redirect to disallowed host or scheme: {next_url}"));
        }
        attempt.follow()
    });

    let client = Client::builder()
        .user_agent(concat!("WinDust/", env!("CARGO_PKG_VERSION")))
        .redirect(policy)
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|err| {
            CatalogError::SyncNetwork(format!("failed to initialize HTTPS client: {err}"))
        })?;

    sync_catalog_with_fetcher(config, cache_dir, |url, max_bytes| {
        fetch_https_bounded(&client, config, url, max_bytes)
    })
}

fn fetch_https_bounded(
    client: &Client,
    config: &CatalogSyncConfig,
    url: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, CatalogError> {
    if !config.is_allowed_sync_url(url) {
        return Err(CatalogError::SyncUrlRejected(format!(
            "URL '{url}' must use HTTPS on an allowed host ({:?})",
            config.allowed_hosts
        )));
    }

    let response = client
        .get(url)
        .send()
        .map_err(|err| CatalogError::SyncNetwork(format!("request to '{url}' failed: {err}")))?;

    let final_url = response.url().as_str().to_owned();
    if !config.is_allowed_sync_url(&final_url) {
        return Err(CatalogError::SyncUrlRejected(format!(
            "final URL '{final_url}' after redirects is outside allowed hosts ({:?})",
            config.allowed_hosts
        )));
    }

    if !response.status().is_success() {
        return Err(CatalogError::SyncNetwork(format!(
            "unexpected HTTP status {} fetching '{url}'",
            response.status()
        )));
    }

    if let Some(content_len) = response.content_length()
        && content_len > max_bytes
    {
        return Err(CatalogError::PayloadTooLarge {
            url: url.to_owned(),
            max_bytes,
        });
    }

    read_stream_bounded(response, url, max_bytes)
}

fn read_stream_bounded<R: Read>(
    mut reader: R,
    source_label: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, CatalogError> {
    let mut out = Vec::new();
    let mut buf = [0_u8; 16 * 1024];
    let mut total: u64 = 0;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            return Err(CatalogError::PayloadTooLarge {
                url: source_label.to_owned(),
                max_bytes,
            });
        }
        out.extend_from_slice(&buf[..n]);
    }

    Ok(out)
}

fn read_file_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, CatalogError> {
    let meta = fs::metadata(path)?;
    if meta.len() > max_bytes {
        return Err(CatalogError::PayloadTooLarge {
            url: path.display().to_string(),
            max_bytes,
        });
    }
    let file = File::open(path)?;
    read_stream_bounded(file, &path.display().to_string(), max_bytes)
}

fn unique_temp_path(cache_dir: &Path, filename: &str) -> PathBuf {
    let seq = ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    cache_dir.join(format!(".{filename}.{pid}.{seq}.tmp"))
}

fn write_temp_and_sync(tmp_path: &Path, bytes: &[u8]) -> Result<(), CatalogError> {
    let write_result = (|| -> std::io::Result<()> {
        let mut file = File::create(tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(tmp_path);
        return Err(CatalogError::Io(err));
    }
    Ok(())
}

fn write_verified_cache_atomically(
    cache_dir: &Path,
    raw_catalog_bytes: &[u8],
    raw_sig_bytes: &[u8],
) -> Result<(), CatalogError> {
    fs::create_dir_all(cache_dir)?;

    let catalog_tmp = unique_temp_path(cache_dir, CACHED_CATALOG_FILENAME);
    let sig_tmp = unique_temp_path(cache_dir, CACHED_SIGNATURE_FILENAME);

    write_temp_and_sync(&catalog_tmp, raw_catalog_bytes)?;
    if let Err(err) = write_temp_and_sync(&sig_tmp, raw_sig_bytes) {
        let _ = fs::remove_file(&catalog_tmp);
        return Err(err);
    }

    let catalog_dest = cached_catalog_path(cache_dir);
    let sig_dest = cached_signature_path(cache_dir);

    if let Err(err) = fs::rename(&catalog_tmp, &catalog_dest) {
        let _ = fs::remove_file(&catalog_tmp);
        let _ = fs::remove_file(&sig_tmp);
        return Err(CatalogError::Io(err));
    }

    if let Err(err) = fs::rename(&sig_tmp, &sig_dest) {
        let _ = fs::remove_file(&sig_tmp);
        return Err(CatalogError::Io(err));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use ed25519_dalek::SigningKey;
    use tempfile::tempdir;

    use super::*;
    use crate::trust::{TrustedPublicKey, sign_catalog_bytes};

    const VALID_SIGNED_CATALOG_TOML: &str = r#"
schema_version = 1

[[apps]]
id = "everything"
name = "Everything Signed Update"
description = "Signed catalog update test entry"
tier = "stable"
category = "search-launcher"
homepage = "https://www.voidtools.com"
license = "Freeware"

[apps.winget]
id = "voidtools.Everything"

[[profiles]]
id = "stable"
name = "Stable"
description = "Signed test profile"
tier = "stable"
apps = ["everything"]
tweaks = []
"#;

    const ALTERNATE_SIGNED_CATALOG_TOML: &str = r#"
schema_version = 1

[[apps]]
id = "sumatrapdf"
name = "SumatraPDF Signed v2"
description = "Second signed catalog entry"
tier = "stable"
category = "pdf-viewer"
homepage = "https://www.sumatrapdfreader.org"
license = "GPL-3.0"

[apps.winget]
id = "SumatraPDF.SumatraPDF"

[[profiles]]
id = "stable"
name = "Stable"
description = "Signed test profile v2"
tier = "stable"
apps = ["sumatrapdf"]
tweaks = []
"#;

    fn test_signing_key(seed_byte: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed_byte; 32])
    }

    fn config_for_key(key_id: &str, signing_key: &SigningKey) -> CatalogSyncConfig {
        CatalogSyncConfig::default().with_trusted_keys(vec![TrustedPublicKey::from_verifying_key(
            key_id,
            &signing_key.verifying_key(),
        )])
    }

    #[test]
    fn default_max_catalog_bytes_is_five_mib() {
        assert_eq!(DEFAULT_MAX_CATALOG_BYTES, 5 * 1024 * 1024);
        assert_eq!(
            CatalogSyncConfig::default().max_catalog_bytes,
            5 * 1024 * 1024
        );
    }

    #[test]
    fn sync_accepts_valid_signed_catalog_and_load_best_uses_signed_cache() {
        let dir = tempdir().expect("create tempdir");
        let signing_key = test_signing_key(0x11);
        let config = config_for_key("test-key-v1", &signing_key);

        let catalog_bytes = VALID_SIGNED_CATALOG_TOML.as_bytes().to_vec();
        let sig = sign_catalog_bytes(&catalog_bytes, &signing_key, "test-key-v1");
        let sig_bytes = sig
            .to_toml_string()
            .expect("serialize signature")
            .into_bytes();

        let catalog_url = config.catalog_url.clone();
        let sig_url = config.signature_url.clone();

        let outcome = sync_catalog_with_fetcher(&config, dir.path(), |url, _max| {
            if url == catalog_url {
                Ok(catalog_bytes.clone())
            } else if url == sig_url {
                Ok(sig_bytes.clone())
            } else {
                panic!("unexpected URL requested: {url}");
            }
        })
        .expect("valid signed catalog must sync");

        assert!(outcome.cached_catalog_path.is_file());
        assert!(outcome.cached_signature_path.is_file());
        assert_eq!(outcome.catalog.apps.len(), 1);
        assert_eq!(outcome.catalog.apps[0].name, "Everything Signed Update");
        assert!(matches!(
            &outcome.trust,
            CatalogTrustState::SignedCache { key_id, .. } if key_id == "test-key-v1"
        ));

        let loaded = Catalog::load_best(dir.path(), &config);
        assert!(matches!(
            &loaded.trust,
            CatalogTrustState::SignedCache { key_id, .. } if key_id == "test-key-v1"
        ));
        assert_eq!(loaded.source_path, Some(cached_catalog_path(dir.path())));
        assert!(loaded.fallback_reason.is_none());
        assert_eq!(loaded.catalog.apps.len(), 1);
        assert_eq!(loaded.catalog.apps[0].name, "Everything Signed Update");
    }

    #[test]
    fn tampered_cached_catalog_is_rejected_and_falls_back_to_embedded() {
        let dir = tempdir().expect("create tempdir");
        let signing_key = test_signing_key(0x22);
        let config = config_for_key("test-key-v1", &signing_key);

        let catalog_bytes = VALID_SIGNED_CATALOG_TOML.as_bytes().to_vec();
        let sig_bytes = sign_catalog_bytes(&catalog_bytes, &signing_key, "test-key-v1")
            .to_toml_string()
            .expect("serialize signature")
            .into_bytes();

        sync_catalog_with_fetcher(&config, dir.path(), |url, _max| {
            if url == config.catalog_url {
                Ok(catalog_bytes.clone())
            } else {
                Ok(sig_bytes.clone())
            }
        })
        .expect("initial sync succeeds");

        // Tamper with a single byte of the cached catalog.toml on disk.
        let mut tampered = fs::read(cached_catalog_path(dir.path())).expect("read cached catalog");
        tampered.extend_from_slice(b"\n# tampered\n");
        fs::write(cached_catalog_path(dir.path()), tampered).expect("write tampered catalog");

        let loaded = Catalog::load_best(dir.path(), &config);
        assert_eq!(loaded.trust, CatalogTrustState::Embedded);
        assert!(loaded.source_path.is_none());
        let reason = loaded
            .fallback_reason
            .expect("fallback reason must explain rejection");
        assert!(
            reason.contains("signature verification failed"),
            "unexpected fallback reason: {reason}"
        );
        assert_eq!(loaded.catalog, Catalog::load_embedded().expect("embedded"));
    }

    #[test]
    fn invalid_signature_rejected_before_touching_existing_valid_cache() {
        let dir = tempdir().expect("create tempdir");
        let trusted_key = test_signing_key(0x33);
        let rogue_key = test_signing_key(0x99);
        let config = config_for_key("test-key-v1", &trusted_key);

        // First, populate a valid signed cache.
        let good_catalog = VALID_SIGNED_CATALOG_TOML.as_bytes().to_vec();
        let good_sig = sign_catalog_bytes(&good_catalog, &trusted_key, "test-key-v1")
            .to_toml_string()
            .expect("serialize good sig")
            .into_bytes();

        sync_catalog_with_fetcher(&config, dir.path(), |url, _max| {
            if url == config.catalog_url {
                Ok(good_catalog.clone())
            } else {
                Ok(good_sig.clone())
            }
        })
        .expect("initial valid sync");

        // Now attempt to sync a new catalog signed by an untrusted rogue key.
        let rogue_catalog = ALTERNATE_SIGNED_CATALOG_TOML.as_bytes().to_vec();
        let rogue_sig = sign_catalog_bytes(&rogue_catalog, &rogue_key, "test-key-v1")
            .to_toml_string()
            .expect("serialize rogue sig")
            .into_bytes();

        let err = sync_catalog_with_fetcher(&config, dir.path(), |url, _max| {
            if url == config.catalog_url {
                Ok(rogue_catalog.clone())
            } else {
                Ok(rogue_sig.clone())
            }
        })
        .expect_err("forged signature must be rejected");

        assert!(matches!(err, CatalogError::SignatureVerification(_)));

        // Existing valid cache MUST remain completely untouched and loadable.
        assert_eq!(
            fs::read(cached_catalog_path(dir.path())).expect("read catalog"),
            good_catalog
        );
        assert_eq!(
            fs::read(cached_signature_path(dir.path())).expect("read sig"),
            good_sig
        );
        let loaded = Catalog::load_best(dir.path(), &config);
        assert!(matches!(
            loaded.trust,
            CatalogTrustState::SignedCache { ref key_id, .. } if key_id == "test-key-v1"
        ));
        assert_eq!(loaded.catalog.apps[0].id, "everything");
    }

    #[test]
    fn signed_catalog_with_invalid_sha256_is_rejected_before_touching_cache() {
        let dir = tempdir().expect("create tempdir");
        let trusted_key = test_signing_key(0x44);
        let config = config_for_key("test-key-v1", &trusted_key);

        let bad_catalog = br#"
schema_version = 1

[[apps]]
id = "bad-app"
name = "Bad SHA256"
description = "Signed but invalid SHA-256"
tier = "experimental"
category = "hardware-utility"
homepage = "https://github.com/owner/repo"
license = "MIT"

[apps.github_release]
repo = "owner/repo"
tag = "v1.0.0"
url = "https://github.com/owner/repo/releases/download/v1.0.0/app.exe"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
install_kind = "portable_exe"
executable = "app.exe"
"#;
        let valid_sig_for_bad_catalog =
            sign_catalog_bytes(bad_catalog, &trusted_key, "test-key-v1")
                .to_toml_string()
                .expect("serialize sig")
                .into_bytes();

        let err = sync_catalog_with_fetcher(&config, dir.path(), |url, _max| {
            if url == config.catalog_url {
                Ok(bad_catalog.to_vec())
            } else {
                Ok(valid_sig_for_bad_catalog.clone())
            }
        })
        .expect_err("invalid catalog must be rejected even with valid signature");

        assert!(matches!(err, CatalogError::Validation(_)));
        assert!(!cached_catalog_path(dir.path()).exists());
        assert!(!cached_signature_path(dir.path()).exists());
    }

    #[test]
    fn missing_cache_falls_back_cleanly_to_embedded() {
        let dir = tempdir().expect("create tempdir");
        let missing_subdir = dir.path().join("does-not-exist");

        let loaded = Catalog::load_best(&missing_subdir, &CatalogSyncConfig::default());
        assert_eq!(loaded.trust, CatalogTrustState::Embedded);
        assert!(loaded.source_path.is_none());
        assert!(loaded.fallback_reason.is_some());
        assert_eq!(loaded.catalog, Catalog::load_embedded().expect("embedded"));
        assert!(!missing_subdir.exists(), "load_best must remain read-only");
    }

    #[test]
    fn rejects_oversized_payload_and_disallowed_host_urls() {
        let dir = tempdir().expect("create tempdir");
        let signing_key = test_signing_key(0x55);
        let config = config_for_key("test-key-v1", &signing_key);

        // 1. Oversized catalog (> 5 MiB) rejected before cache write.
        let oversized = vec![b' '; (DEFAULT_MAX_CATALOG_BYTES as usize) + 1];
        let err = sync_catalog_with_fetcher(&config, dir.path(), |url, _max| {
            if url == config.catalog_url {
                Ok(oversized.clone())
            } else {
                Ok(Vec::new())
            }
        })
        .expect_err("oversized catalog must fail");
        assert!(matches!(
            err,
            CatalogError::PayloadTooLarge {
                max_bytes,
                ..
            } if max_bytes == DEFAULT_MAX_CATALOG_BYTES
        ));
        assert!(!cached_catalog_path(dir.path()).exists());

        // 2. Streaming reader itself enforces exact byte cap without reading past limit.
        let stream_err = read_stream_bounded(Cursor::new(vec![b'a'; 65]), "https://example", 64)
            .expect_err("stream over cap must fail");
        assert!(matches!(
            stream_err,
            CatalogError::PayloadTooLarge { max_bytes: 64, .. }
        ));

        // 3. Disallowed host / non-HTTPS URL rejected BEFORE fetcher is ever invoked.
        let fetch_calls = AtomicUsize::new(0);
        let bad_host_cfg = CatalogSyncConfig {
            catalog_url: "https://evil.example/catalog.toml".to_owned(),
            ..config.clone()
        };
        let url_err = sync_catalog_with_fetcher(&bad_host_cfg, dir.path(), |_url, _max| {
            fetch_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        })
        .expect_err("disallowed host must fail");
        assert!(matches!(url_err, CatalogError::SyncUrlRejected(_)));
        assert_eq!(fetch_calls.load(Ordering::SeqCst), 0);

        let http_cfg = CatalogSyncConfig {
            signature_url:
                "http://raw.githubusercontent.com/v7237/WinDust/main/crates/catalog/catalog.toml.sig"
                    .to_owned(),
            ..config
        };
        let http_err = sync_catalog_with_fetcher(&http_cfg, dir.path(), |_url, _max| {
            fetch_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        })
        .expect_err("plain HTTP signature_url must fail");
        assert!(matches!(http_err, CatalogError::SyncUrlRejected(_)));
        assert_eq!(fetch_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn cached_file_exceeding_cap_falls_back_to_embedded() {
        let dir = tempdir().expect("create tempdir");
        let signing_key = test_signing_key(0x66);
        let mut config = config_for_key("test-key-v1", &signing_key);
        config.max_catalog_bytes = 64;

        let catalog_bytes = VALID_SIGNED_CATALOG_TOML.as_bytes();
        let sig_bytes = sign_catalog_bytes(catalog_bytes, &signing_key, "test-key-v1")
            .to_toml_string()
            .expect("serialize sig");

        fs::write(cached_catalog_path(dir.path()), catalog_bytes).expect("write catalog");
        fs::write(cached_signature_path(dir.path()), sig_bytes).expect("write sig");

        let loaded = Catalog::load_best(dir.path(), &config);
        assert_eq!(loaded.trust, CatalogTrustState::Embedded);
        assert!(
            loaded
                .fallback_reason
                .as_deref()
                .unwrap_or_default()
                .contains("exceeded maximum size")
        );
    }
}
