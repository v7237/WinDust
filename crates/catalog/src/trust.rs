use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::schema::CatalogError;

/// Schema version for detached Ed25519 catalog signature envelopes (`catalog.toml.sig`).
pub const CATALOG_SIGNATURE_SCHEMA_VERSION: u32 = 1;

/// Default maximum size for a synced remote `catalog.toml` (5 MiB).
pub const DEFAULT_MAX_CATALOG_BYTES: u64 = 5 * 1024 * 1024;

/// Default maximum size for a detached `catalog.toml.sig` envelope (8 KiB).
pub const DEFAULT_MAX_SIGNATURE_BYTES: u64 = 8 * 1024;

/// Default remote catalog URL (fetched ONLY on explicit `catalog sync`, never at startup).
pub const DEFAULT_CATALOG_SYNC_URL: &str =
    "https://raw.githubusercontent.com/v7237/WinDust/main/crates/catalog/catalog.toml";

/// Default detached signature URL paired with [`DEFAULT_CATALOG_SYNC_URL`].
pub const DEFAULT_CATALOG_SIGNATURE_URL: &str =
    "https://raw.githubusercontent.com/v7237/WinDust/main/crates/catalog/catalog.toml.sig";

/// Key identifier for the embedded release verifying public key.
pub const EMBEDDED_CATALOG_KEY_ID: &str = "windust-catalog-2026-v1";

/// Embedded Ed25519 verifying public key (32-byte compressed Edwards point encoded in standard Base64).
///
/// Paired with the offline maintainer signing key (`windust-catalog-2026-v1`, stored outside Git).
/// Tests can still override trusted keys via [`CatalogSyncConfig::with_trusted_keys`] using ephemeral keypairs.
pub const EMBEDDED_CATALOG_PUBLIC_KEY_B64: &str = "74CgT+BkUZg7yGbHJH8ng3hVW3Nxr8wUMVUYYpIiiy0=";

/// Strict allowlist of HTTPS hosts permitted for explicit `catalog sync`.
pub const DEFAULT_SYNC_ALLOWED_HOSTS: &[&str] = &["github.com", "raw.githubusercontent.com"];

/// Trusted Ed25519 public verifying key identified by `key_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPublicKey {
    pub key_id: String,
    /// Standard Base64 encoding of the 32-byte compressed Ed25519 verifying key.
    pub public_key_base64: String,
}

impl TrustedPublicKey {
    /// Returns the built-in verifying key embedded in the binary.
    #[must_use]
    pub fn embedded_default() -> Self {
        Self {
            key_id: EMBEDDED_CATALOG_KEY_ID.to_owned(),
            public_key_base64: EMBEDDED_CATALOG_PUBLIC_KEY_B64.to_owned(),
        }
    }

    /// Constructs a trusted key record from a key identifier and raw 32-byte Ed25519 verifying key.
    #[must_use]
    pub fn from_verifying_key(key_id: impl Into<String>, key: &VerifyingKey) -> Self {
        Self {
            key_id: key_id.into(),
            public_key_base64: BASE64_STANDARD.encode(key.to_bytes()),
        }
    }

    /// Decodes and validates the Ed25519 [`VerifyingKey`], rejecting weak/small-order keys.
    pub fn decode_verifying_key(&self) -> Result<VerifyingKey, CatalogError> {
        let raw = BASE64_STANDARD
            .decode(self.public_key_base64.trim())
            .map_err(|err| {
                CatalogError::SignatureVerification(format!(
                    "invalid Base64 public key for '{}': {err}",
                    self.key_id
                ))
            })?;
        let bytes: [u8; 32] = raw.try_into().map_err(|v: Vec<u8>| {
            CatalogError::SignatureVerification(format!(
                "invalid Ed25519 public key length for '{}': expected 32 bytes, got {}",
                self.key_id,
                v.len()
            ))
        })?;
        let key = VerifyingKey::from_bytes(&bytes).map_err(|err| {
            CatalogError::SignatureVerification(format!(
                "invalid Ed25519 public key point for '{}': {err}",
                self.key_id
            ))
        })?;
        if key.is_weak() {
            return Err(CatalogError::SignatureVerification(format!(
                "rejected weak/small-order Ed25519 public key '{}'",
                self.key_id
            )));
        }
        Ok(key)
    }
}

/// Configuration for explicit, user-triggered `catalog sync` with Ed25519 signature verification.
///
/// Invariant: WinDust MUST NEVER perform silent background catalog sync at startup; network
/// requests occur strictly when the user explicitly invokes `catalog sync`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSyncConfig {
    pub catalog_url: String,
    pub signature_url: String,
    pub allowed_hosts: Vec<String>,
    pub max_catalog_bytes: u64,
    pub max_signature_bytes: u64,
    pub trusted_keys: Vec<TrustedPublicKey>,
}

impl Default for CatalogSyncConfig {
    fn default() -> Self {
        Self {
            catalog_url: DEFAULT_CATALOG_SYNC_URL.to_owned(),
            signature_url: DEFAULT_CATALOG_SIGNATURE_URL.to_owned(),
            allowed_hosts: DEFAULT_SYNC_ALLOWED_HOSTS
                .iter()
                .map(|host| (*host).to_owned())
                .collect(),
            max_catalog_bytes: DEFAULT_MAX_CATALOG_BYTES,
            max_signature_bytes: DEFAULT_MAX_SIGNATURE_BYTES,
            trusted_keys: vec![TrustedPublicKey::embedded_default()],
        }
    }
}

impl CatalogSyncConfig {
    /// Replaces the trusted verifying keys (intended for tests using ephemeral Ed25519 keypairs).
    #[must_use]
    pub fn with_trusted_keys(mut self, trusted_keys: Vec<TrustedPublicKey>) -> Self {
        self.trusted_keys = trusted_keys;
        self
    }

    /// Validates that `raw_url` uses HTTPS and targets one of [`Self::allowed_hosts`]
    /// (default: strictly `github.com` or `raw.githubusercontent.com`).
    #[must_use]
    pub fn is_allowed_sync_url(&self, raw_url: &str) -> bool {
        is_allowed_sync_url_for_hosts(raw_url, &self.allowed_hosts)
    }

    /// Validates both `catalog_url` and `signature_url` against the HTTPS host allowlist.
    pub fn validate_urls(&self) -> Result<(), CatalogError> {
        if !self.is_allowed_sync_url(&self.catalog_url) {
            return Err(CatalogError::SyncUrlRejected(format!(
                "catalog_url '{}' must use HTTPS on an allowed host ({:?})",
                self.catalog_url, self.allowed_hosts
            )));
        }
        if !self.is_allowed_sync_url(&self.signature_url) {
            return Err(CatalogError::SyncUrlRejected(format!(
                "signature_url '{}' must use HTTPS on an allowed host ({:?})",
                self.signature_url, self.allowed_hosts
            )));
        }
        Ok(())
    }
}

/// Trust provenance of the active catalog loaded by WinDust.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum CatalogTrustState {
    /// Compiled-in catalog (`include_str!("../catalog.toml")`), always available offline as safe fallback.
    #[default]
    Embedded,
    /// Locally cached catalog whose detached Ed25519 signature passed strict verification.
    SignedCache {
        synced_at: DateTime<Utc>,
        key_id: String,
    },
}

/// Detached Ed25519 signature envelope (`catalog.toml.sig`, TOML format) authenticating the exact
/// raw bytes of a synced `catalog.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSignature {
    pub schema_version: u32,
    pub key_id: String,
    pub signed_at: DateTime<Utc>,
    /// Standard Base64 encoding of the 64-byte Ed25519 signature over raw `catalog.toml` bytes.
    pub signature_base64: String,
}

impl CatalogSignature {
    /// Parses a detached TOML signature envelope (`catalog.toml.sig`).
    pub fn from_toml_str(contents: &str) -> Result<Self, CatalogError> {
        let sig: Self = toml::from_str(contents)?;
        if sig.schema_version != CATALOG_SIGNATURE_SCHEMA_VERSION {
            return Err(CatalogError::UnsupportedSchemaVersion {
                found: sig.schema_version,
                expected: CATALOG_SIGNATURE_SCHEMA_VERSION,
            });
        }
        if sig.key_id.trim().is_empty() {
            return Err(CatalogError::SignatureVerification(
                "signature key_id cannot be empty".to_owned(),
            ));
        }
        Ok(sig)
    }

    /// Serializes this signature envelope as canonical TOML.
    pub fn to_toml_string(&self) -> Result<String, CatalogError> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Decodes the 64-byte Ed25519 signature from [`Self::signature_base64`].
    pub fn decode_signature(&self) -> Result<Signature, CatalogError> {
        let raw = BASE64_STANDARD
            .decode(self.signature_base64.trim())
            .map_err(|err| {
                CatalogError::SignatureVerification(format!("invalid Base64 signature: {err}"))
            })?;
        let bytes: [u8; 64] = raw.try_into().map_err(|v: Vec<u8>| {
            CatalogError::SignatureVerification(format!(
                "invalid Ed25519 signature length: expected 64 bytes, got {}",
                v.len()
            ))
        })?;
        Ok(Signature::from_bytes(&bytes))
    }
}

/// Validates that `raw_url` uses HTTPS (without credentials or non-default port) and targets one
/// of `allowed_hosts`.
#[must_use]
pub(crate) fn is_allowed_sync_url_for_hosts(raw_url: &str, allowed_hosts: &[String]) -> bool {
    let Ok(parsed) = Url::parse(raw_url) else {
        return false;
    };
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_lower = host.to_ascii_lowercase();
    allowed_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&host_lower))
}

/// Signs `raw_catalog_bytes` using an Ed25519 [`SigningKey`] and produces a detached
/// [`CatalogSignature`] envelope timestamped at `Utc::now()`.
#[must_use]
pub fn sign_catalog_bytes(
    raw_catalog_bytes: &[u8],
    signing_key: &SigningKey,
    key_id: &str,
) -> CatalogSignature {
    let signature = signing_key.sign(raw_catalog_bytes);
    CatalogSignature {
        schema_version: CATALOG_SIGNATURE_SCHEMA_VERSION,
        key_id: key_id.to_owned(),
        signed_at: Utc::now(),
        signature_base64: BASE64_STANDARD.encode(signature.to_bytes()),
    }
}

/// Strictly verifies a detached Ed25519 [`CatalogSignature`] over `raw_catalog_bytes` using the
/// matching key in `trusted_keys`.
///
/// Uses `VerifyingKey::verify_strict` to reject malleable or small-order signatures.
pub fn verify_catalog_signature(
    raw_catalog_bytes: &[u8],
    sig: &CatalogSignature,
    trusted_keys: &[TrustedPublicKey],
    synced_at: DateTime<Utc>,
) -> Result<CatalogTrustState, CatalogError> {
    if sig.schema_version != CATALOG_SIGNATURE_SCHEMA_VERSION {
        return Err(CatalogError::UnsupportedSchemaVersion {
            found: sig.schema_version,
            expected: CATALOG_SIGNATURE_SCHEMA_VERSION,
        });
    }

    let trusted = trusted_keys
        .iter()
        .find(|k| k.key_id == sig.key_id)
        .ok_or_else(|| {
            CatalogError::SignatureVerification(format!(
                "untrusted catalog signing key_id '{}'",
                sig.key_id
            ))
        })?;

    let verifying_key = trusted.decode_verifying_key()?;
    let signature = sig.decode_signature()?;

    verifying_key
        .verify_strict(raw_catalog_bytes, &signature)
        .map_err(|err| {
            CatalogError::SignatureVerification(format!(
                "Ed25519 signature mismatch for key '{}': {err}",
                sig.key_id
            ))
        })?;

    Ok(CatalogTrustState::SignedCache {
        synced_at,
        key_id: sig.key_id.clone(),
    })
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;

    use super::*;

    fn ephemeral_signing_key() -> SigningKey {
        // Deterministic test-only seed; never used outside unit tests.
        SigningKey::from_bytes(&[0x42u8; 32])
    }

    #[test]
    fn sync_config_enforces_https_and_allowed_github_hosts() {
        let cfg = CatalogSyncConfig::default();
        assert!(cfg.validate_urls().is_ok());
        assert!(cfg.is_allowed_sync_url(
            "https://github.com/v7237/WinDust/releases/download/v1/catalog.toml"
        ));
        assert!(cfg.is_allowed_sync_url(
            "https://raw.githubusercontent.com/v7237/WinDust/main/crates/catalog/catalog.toml"
        ));
        assert!(!cfg.is_allowed_sync_url(
            "http://raw.githubusercontent.com/v7237/WinDust/main/catalog.toml"
        ));
        assert!(!cfg.is_allowed_sync_url("https://evil.example/catalog.toml"));

        let bad = CatalogSyncConfig {
            catalog_url: "https://evil.example/catalog.toml".to_owned(),
            ..CatalogSyncConfig::default()
        };
        assert!(matches!(
            bad.validate_urls(),
            Err(CatalogError::SyncUrlRejected(_))
        ));
    }

    #[test]
    fn ed25519_verify_accepts_valid_and_rejects_tampered_or_unknown_key() {
        let signing_key = ephemeral_signing_key();
        let verifying_key = signing_key.verifying_key();
        let trusted = vec![TrustedPublicKey::from_verifying_key(
            "test-ephemeral-v1",
            &verifying_key,
        )];

        let payload = b"schema_version = 1\napps = []\nprofiles = []\n";
        let raw_sig = signing_key.sign(payload);
        let now = Utc::now();
        let envelope = CatalogSignature {
            schema_version: CATALOG_SIGNATURE_SCHEMA_VERSION,
            key_id: "test-ephemeral-v1".to_owned(),
            signed_at: now,
            signature_base64: BASE64_STANDARD.encode(raw_sig.to_bytes()),
        };

        // Round-trip through TOML envelope format
        let serialized = envelope.to_toml_string().expect("serialize signature");
        let parsed = CatalogSignature::from_toml_str(&serialized).expect("parse signature");

        let trust = verify_catalog_signature(payload, &parsed, &trusted, now)
            .expect("valid signature must verify");
        assert_eq!(
            trust,
            CatalogTrustState::SignedCache {
                synced_at: now,
                key_id: "test-ephemeral-v1".to_owned(),
            }
        );

        // Tampered payload MUST fail
        let tampered = b"schema_version = 1\napps = []\nprofiles = [] # tampered\n";
        assert!(matches!(
            verify_catalog_signature(tampered, &parsed, &trusted, now),
            Err(CatalogError::SignatureVerification(_))
        ));

        // Unknown key_id MUST fail
        assert!(matches!(
            verify_catalog_signature(payload, &parsed, &[], now),
            Err(CatalogError::SignatureVerification(_))
        ));
    }

    #[test]
    fn embedded_public_key_decodes_as_non_weak_verifying_key() {
        let key = TrustedPublicKey::embedded_default();
        let vk = key
            .decode_verifying_key()
            .expect("embedded catalog public key must be a valid non-weak Ed25519 point");
        assert!(!vk.is_weak());
    }

    #[test]
    fn sign_catalog_bytes_helper_produces_verifiable_envelope() {
        let signing_key = ephemeral_signing_key();
        let trusted = vec![TrustedPublicKey::from_verifying_key(
            "helper-key-v1",
            &signing_key.verifying_key(),
        )];
        let payload = b"schema_version = 1\napps = []\nprofiles = []\n";
        let envelope = sign_catalog_bytes(payload, &signing_key, "helper-key-v1");
        assert_eq!(envelope.schema_version, CATALOG_SIGNATURE_SCHEMA_VERSION);
        assert_eq!(envelope.key_id, "helper-key-v1");

        let trust = verify_catalog_signature(payload, &envelope, &trusted, Utc::now())
            .expect("envelope from sign_catalog_bytes must verify");
        assert!(matches!(
            trust,
            CatalogTrustState::SignedCache { ref key_id, .. } if key_id == "helper-key-v1"
        ));
    }

    #[test]
    fn embedded_catalog_verifies_against_production_signature_file() {
        let raw_catalog: &[u8] = include_bytes!("../catalog.toml");
        assert!(
            !raw_catalog.windows(2).any(|w| w == b"\r\n"),
            "catalog.toml must use LF line endings so raw bytes match raw.githubusercontent.com"
        );
        let sig_toml = include_str!("../catalog.toml.sig");
        let sig = CatalogSignature::from_toml_str(sig_toml)
            .expect("production catalog.toml.sig must parse");
        let trusted = vec![TrustedPublicKey::embedded_default()];
        let trust = verify_catalog_signature(raw_catalog, &sig, &trusted, Utc::now())
            .expect("embedded catalog.toml must verify against production Ed25519 public key");
        assert!(matches!(
            trust,
            CatalogTrustState::SignedCache { ref key_id, .. } if key_id == EMBEDDED_CATALOG_KEY_ID
        ));
    }
}
