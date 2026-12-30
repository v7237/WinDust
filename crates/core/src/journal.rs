use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use windust_winops::{
    DnsConfig, DnsPreset, InstalledArtifact, RegValue, RegistryKeySpec, ServiceStartType,
};

use crate::error::CoreError;
use crate::{SessionKind, SessionStatus};

/// Current supported JSON schema version for Write-Ahead Journal files.
pub const JOURNAL_SCHEMA_VERSION: u32 = 1;

/// Atomic, versioned transactional journal for a single `apply` or `doctor --fix` session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalSession {
    pub schema_version: u32,
    pub id: String,
    pub created_at: DateTime<Utc>,
    pub profile_name: String,
    pub session_kind: SessionKind,
    #[serde(default)]
    pub parent_apply_session_id: Option<String>,
    pub status: SessionStatus,
    #[serde(default)]
    pub entries: Vec<JournalEntry>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl JournalSession {
    /// Creates a new `InProgress` journal session with a chronologically sortable unique ID.
    #[must_use]
    pub fn new(
        profile_name: impl Into<String>,
        session_kind: SessionKind,
        parent_apply_session_id: Option<String>,
    ) -> Self {
        let created_at = Utc::now();
        let short_uuid = Uuid::new_v4().simple().to_string();
        let id = format!(
            "{}-{}",
            created_at.format("%Y%m%dT%H%M%S%.3fZ"),
            &short_uuid[..8]
        );
        Self {
            schema_version: JOURNAL_SCHEMA_VERSION,
            id,
            created_at,
            profile_name: profile_name.into(),
            session_kind,
            parent_apply_session_id,
            status: SessionStatus::InProgress,
            entries: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// Returns true if this session still represents active state on the system
    /// (`Applied` or `PartialFailed`) and has not been rolled back.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(
            self.status,
            SessionStatus::Applied | SessionStatus::PartialFailed
        )
    }

    /// Returns true if rolling back any entry in this session requires Administrator privileges.
    #[must_use]
    pub fn rollback_requires_admin(&self) -> bool {
        self.entries
            .iter()
            .any(JournalEntry::rollback_requires_admin)
    }
}

/// Exact write-ahead record capturing both `prior` and `applied` states so rollback is lossless.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JournalEntry {
    RegistryChange {
        key: RegistryKeySpec,
        prior: Option<RegValue>,
        applied: Option<RegValue>,
        #[serde(default)]
        description: String,
    },
    ServiceChange {
        service: String,
        prior_start_type: ServiceStartType,
        prior_running: bool,
        applied_start_type: ServiceStartType,
        applied_running: bool,
    },
    IfeoChange {
        target_exe: String,
        prior_debugger: Option<String>,
        applied_debugger: String,
    },
    PackageInstall {
        app_id: String,
        provider: String,
        preexisting: bool,
        #[serde(default)]
        installed_artifact: Option<InstalledArtifact>,
    },
    AutostartChange {
        name: String,
        prior_command: Option<String>,
        applied_command: String,
    },
    RestorePoint {
        description: String,
        created: bool,
        #[serde(default)]
        reason: Option<String>,
    },
    ScheduledTaskChange {
        task_path: String,
        prior_enabled: bool,
        applied_enabled: bool,
        #[serde(default)]
        optimization_id: String,
    },
    AppxRemoval {
        #[serde(default)]
        optimization_id: String,
        package_name: String,
        package_family_name: String,
        store_id: String,
        prior_installed: bool,
        prior_provisioned: bool,
    },
    OptionalFeatureChange {
        #[serde(default)]
        optimization_id: String,
        feature_name: String,
        prior_enabled: bool,
        applied_enabled: bool,
        reboot_required: bool,
    },
    PowerSchemeChange {
        prior_guid: String,
        applied_guid: String,
        #[serde(default)]
        optimization_id: String,
    },
    DnsChange {
        prior: DnsConfig,
        applied_preset: DnsPreset,
        #[serde(default)]
        optimization_id: String,
    },
    AppPresetChange {
        app_id: String,
        config_path: PathBuf,
        #[serde(default)]
        backup_path: Option<PathBuf>,
        existed_before: bool,
    },
}

impl JournalEntry {
    /// Returns true if reverting this entry touches HKLM, SCM, or IFEO.
    #[must_use]
    pub const fn rollback_requires_admin(&self) -> bool {
        match self {
            Self::RegistryChange { key, .. } => matches!(key.hive, windust_winops::RegHive::Hklm),
            Self::ServiceChange { .. }
            | Self::IfeoChange { .. }
            | Self::ScheduledTaskChange { .. }
            | Self::OptionalFeatureChange { .. }
            | Self::DnsChange { .. } => true,
            Self::AppxRemoval {
                prior_provisioned, ..
            } => *prior_provisioned,
            Self::PackageInstall { .. }
            | Self::AutostartChange { .. }
            | Self::RestorePoint { .. }
            | Self::PowerSchemeChange { .. }
            | Self::AppPresetChange { .. } => false,
        }
    }
}

/// Persistent store for Write-Ahead Journal sessions backed by atomic `tmp` -> `sync_all` -> `rename`.
#[derive(Debug, Clone)]
pub struct JournalStore {
    dir: PathBuf,
}

impl JournalStore {
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Validates that a session ID cannot traverse paths or escape the journal directory.
    pub fn validate_session_id(session_id: &str) -> Result<(), CoreError> {
        if session_id.is_empty()
            || session_id.contains("..")
            || session_id.contains('/')
            || session_id.contains('\\')
            || session_id.contains('\0')
            || !session_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(CoreError::InvalidSessionId(session_id.to_owned()));
        }
        Ok(())
    }

    /// Atomically persists a journal session (`<id>.json.tmp` -> `sync_all()` -> `rename()`).
    pub fn save_atomic(&self, session: &JournalSession) -> Result<PathBuf, CoreError> {
        Self::validate_session_id(&session.id)?;
        fs::create_dir_all(&self.dir)?;

        let final_path = self.dir.join(format!("{}.json", session.id));
        let tmp_path = self.dir.join(format!("{}.json.tmp", session.id));
        let payload = serde_json::to_vec_pretty(session)?;

        {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&payload)?;
            file.sync_all()?;
        }

        fs::rename(&tmp_path, &final_path)?;
        Ok(final_path)
    }

    /// Loads a single journal session by ID.
    pub fn load_session(&self, session_id: &str) -> Result<JournalSession, CoreError> {
        Self::validate_session_id(session_id)?;
        let path = self.dir.join(format!("{session_id}.json"));
        if !path.is_file() {
            return Err(CoreError::SessionNotFound(session_id.to_owned()));
        }
        self.load_from_path(&path)
    }

    /// Loads all persisted journal sessions ordered chronologically (oldest first).
    /// Read-only: returns an empty list if the journal directory does not exist yet.
    pub fn list_sessions(&self) -> Result<Vec<JournalSession>, CoreError> {
        if !self.dir.exists() {
            return Ok(Vec::new());
        }

        let mut sessions = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            sessions.push(self.load_from_path(&path)?);
        }

        sessions.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(sessions)
    }

    /// Returns all active (`Applied` or `PartialFailed`) sessions ordered chronologically.
    pub fn active_sessions(&self) -> Result<Vec<JournalSession>, CoreError> {
        Ok(self
            .list_sessions()?
            .into_iter()
            .filter(JournalSession::is_active)
            .collect())
    }

    /// Returns the most recent active `Apply` session, if any.
    pub fn latest_active_apply(&self) -> Result<Option<JournalSession>, CoreError> {
        Ok(self
            .active_sessions()?
            .into_iter()
            .rev()
            .find(|s| s.session_kind == SessionKind::Apply))
    }

    fn load_from_path(&self, path: &Path) -> Result<JournalSession, CoreError> {
        let raw = fs::read_to_string(path)?;
        let session: JournalSession = serde_json::from_str(&raw)?;
        if session.schema_version != JOURNAL_SCHEMA_VERSION {
            return Err(CoreError::UnsupportedJournalSchema {
                found: session.schema_version,
                expected: JOURNAL_SCHEMA_VERSION,
            });
        }
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windust_winops::RegHive;

    #[test]
    fn atomic_save_and_chronological_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JournalStore::new(tmp.path().join("journal"));

        // Non-existent dir returns empty list without creating directories.
        assert!(store.list_sessions().unwrap().is_empty());
        assert!(!store.dir().exists());

        let mut s1 = JournalSession::new("stable", SessionKind::Apply, None);
        s1.entries.push(JournalEntry::RegistryChange {
            key: RegistryKeySpec {
                hive: RegHive::Hkcu,
                path: r"Software\WinDustTest".to_owned(),
                name: "Flag".to_owned(),
            },
            prior: None,
            applied: Some(RegValue::Dword(1)),
            description: "test".to_owned(),
        });
        let p1 = store.save_atomic(&s1).unwrap();
        assert!(p1.is_file());
        assert!(
            !tmp.path()
                .join("journal")
                .join(format!("{}.json.tmp", s1.id))
                .exists()
        );

        // Overwriting existing session atomically succeeds on Windows.
        s1.status = SessionStatus::Applied;
        store.save_atomic(&s1).unwrap();

        let mut s2 = JournalSession::new("doctor-repair", SessionKind::Repair, Some(s1.id.clone()));
        s2.status = SessionStatus::Applied;
        s2.created_at = s1.created_at + chrono::Duration::seconds(5);
        store.save_atomic(&s2).unwrap();

        let loaded = store.list_sessions().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, s1.id);
        assert_eq!(loaded[0].status, SessionStatus::Applied);
        assert_eq!(loaded[1].id, s2.id);
        assert_eq!(loaded[1].session_kind, SessionKind::Repair);
        assert_eq!(
            loaded[1].parent_apply_session_id.as_deref(),
            Some(s1.id.as_str())
        );
    }

    #[test]
    fn rejects_path_traversal_session_ids() {
        assert!(JournalStore::validate_session_id("../evil").is_err());
        assert!(JournalStore::validate_session_id("a\\b").is_err());
        assert!(JournalStore::validate_session_id("").is_err());
    }

    #[test]
    fn v04_journal_entries_round_trip_and_stay_compatible_with_legacy_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JournalStore::new(tmp.path().join("journal"));

        // Legacy v0.1/v0.3 JSON without v0.4 variants still loads cleanly.
        let legacy_json = r#"{
            "schema_version": 1,
            "id": "20260101T000000.000Z-legacy01",
            "created_at": "2026-01-01T00:00:00Z",
            "profile_name": "safe-debloat",
            "session_kind": "apply",
            "status": "applied",
            "entries": [
                {
                    "kind": "restore_point",
                    "description": "WinDust",
                    "created": false,
                    "reason": "cooldown"
                }
            ]
        }"#;
        fs::create_dir_all(store.dir()).unwrap();
        fs::write(
            store.dir().join("20260101T000000.000Z-legacy01.json"),
            legacy_json,
        )
        .unwrap();
        let legacy = store.load_session("20260101T000000.000Z-legacy01").unwrap();
        assert_eq!(legacy.schema_version, JOURNAL_SCHEMA_VERSION);
        assert_eq!(legacy.entries.len(), 1);

        // v0.4 entries serialize/deserialize losslessly under schema_version = 1.
        let mut s = JournalSession::new("ecosystem-v04", SessionKind::Apply, None);
        s.entries.push(JournalEntry::PowerSchemeChange {
            prior_guid: windust_winops::POWER_SCHEME_BALANCED_GUID.to_owned(),
            applied_guid: windust_winops::POWER_SCHEME_HIGH_PERFORMANCE_GUID.to_owned(),
            optimization_id: "power-high-performance".to_owned(),
        });
        s.entries.push(JournalEntry::DnsChange {
            prior: DnsConfig::dhcp("Ethernet"),
            applied_preset: DnsPreset::Cloudflare,
            optimization_id: "dns-cloudflare".to_owned(),
        });
        s.entries.push(JournalEntry::AppPresetChange {
            app_id: "mpv".to_owned(),
            config_path: PathBuf::from(r"C:\Users\Demo\AppData\Roaming\mpv\mpv.conf"),
            backup_path: Some(PathBuf::from(
                r"C:\Users\Demo\AppData\Local\WinDust\journal\backups\s1-mpv.conf",
            )),
            existed_before: true,
        });
        assert!(s.rollback_requires_admin());
        store.save_atomic(&s).unwrap();

        let reloaded = store.load_session(&s.id).unwrap();
        assert_eq!(reloaded.entries, s.entries);
    }
}
