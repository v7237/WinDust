use std::env;
use std::path::{Path, PathBuf};

use windust_winops::SystemBackend;

use crate::error::CoreError;
use crate::journal::{JournalEntry, JournalSession, JournalStore};
use crate::paths::WinDustPaths;
use crate::v04_contracts::{AppPresetApplyResult, AppPresetId};

/// Standard Windows user-profile root directory for an application configuration preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PresetBaseDir {
    /// `%APPDATA%` (`AppData\Roaming`).
    AppData,
    /// `%LOCALAPPDATA%` (`AppData\Local`).
    LocalAppData,
}

/// Deterministic specification for a reversible application cohesion preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppPresetSpec {
    pub id: AppPresetId,
    pub app_id: &'static str,
    pub file_name: &'static str,
    pub base_dir: PresetBaseDir,
    pub relative_path: &'static str,
    pub contents: &'static str,
}

impl AppPresetSpec {
    /// Resolves the target configuration path using an optional test override base directory
    /// (so isolated tests never touch host user directories) or standard `APPDATA`/`LOCALAPPDATA`.
    pub fn resolve_target_path(&self, base_override: Option<&Path>) -> Result<PathBuf, CoreError> {
        let root = match base_override {
            Some(override_root) => match self.base_dir {
                PresetBaseDir::AppData => override_root.join("Roaming"),
                PresetBaseDir::LocalAppData => override_root.join("Local"),
            },
            None => resolve_env_base_dir(self.base_dir)?,
        };
        Ok(root.join(self.relative_path))
    }
}

const SUMATRA_PDF_PRESET: &str = "\
# WinDust Cohesion Preset: SumatraPDF (Dark Theme)\n\
Theme = Dark\n\
FixedPageUI [\n\
\tTextColor = #e6e6e6\n\
\tBackgroundColor = #18181b\n\
\tSelectionColor = #3b82f6\n\
\tWindowMargin = 2 4 2 4\n\
\tPageSpacing = 4 4\n\
\tInvertColors = false\n\
]\n\
ShowStartPage = false\n\
UseTabs = true\n\
CheckForUpdates = false\n\
ReloadModifiedDocuments = true\n";

const MPV_PRESET: &str = "\
# WinDust Cohesion Preset: mpv (Hardware Decode + gpu-next)\n\
vo=gpu-next\n\
hwdec=auto-safe\n\
profile=high-quality\n\
save-position-on-quit=yes\n\
keep-open=yes\n\
osc=yes\n";

const EVERYTHING_PRESET: &str = "\
; WinDust Cohesion Preset: Everything + Flux Launcher (IPC & Tray)\n\
[Everything]\n\
run_in_background=1\n\
show_tray_icon=1\n\
minimize_to_tray=1\n\
close_to_tray=1\n\
start_menu_shortcuts=1\n\
allow_multiple_instances=0\n\
ipc=1\n\
service_pipe_name=\\\\.\\PIPE\\Everything Service\n";

const WINDOWS_TERMINAL_PRESET: &str = "\
{\n\
  \"$schema\": \"https://aka.ms/terminal-profiles-schema\",\n\
  \"theme\": \"dark\",\n\
  \"copyOnSelect\": true,\n\
  \"copyFormatting\": \"none\",\n\
  \"launchMode\": \"default\",\n\
  \"profiles\": {\n\
    \"defaults\": {\n\
      \"colorScheme\": \"One Half Dark\",\n\
      \"cursorShape\": \"bar\",\n\
      \"font\": {\n\
        \"face\": \"Cascadia Mono\",\n\
        \"size\": 10\n\
      },\n\
      \"padding\": \"10, 10, 10, 10\",\n\
      \"useAcrylic\": false\n\
    }\n\
  }\n\
}\n";

const NILESOFT_SHELL_PRESET: &str = "\
// WinDust Cohesion Preset: Nilesoft Shell (Clean Modern Context Menu)\n\
theme\n\
{\n\
    name = \"modern\"\n\
    dark = true\n\
    background\n\
    {\n\
        color = #18181b\n\
        opacity = 96\n\
    }\n\
    border\n\
    {\n\
        enabled = true\n\
        size = 1\n\
        color = #2e2e36\n\
        radius = 2\n\
    }\n\
}\n";

const ZED_PRESET: &str = "\
{\n\
  \"telemetry\": {\n\
    \"diagnostics\": false,\n\
    \"metrics\": false\n\
  },\n\
  \"theme\": {\n\
    \"mode\": \"dark\",\n\
    \"dark\": \"One Dark\",\n\
    \"light\": \"One Light\"\n\
  },\n\
  \"format_on_save\": \"on\",\n\
  \"buffer_font_size\": 13,\n\
  \"ui_font_size\": 14,\n\
  \"tab_size\": 4\n\
}\n";

/// Returns the deterministic specification and contents for a curated [`AppPresetId`].
#[must_use]
pub const fn preset_spec(id: AppPresetId) -> AppPresetSpec {
    match id {
        AppPresetId::SumatraPdf => AppPresetSpec {
            id,
            app_id: id.app_id(),
            file_name: "SumatraPDF-settings.txt",
            base_dir: PresetBaseDir::LocalAppData,
            relative_path: r"SumatraPDF\SumatraPDF-settings.txt",
            contents: SUMATRA_PDF_PRESET,
        },
        AppPresetId::Mpv => AppPresetSpec {
            id,
            app_id: id.app_id(),
            file_name: "mpv.conf",
            base_dir: PresetBaseDir::AppData,
            relative_path: r"mpv\mpv.conf",
            contents: MPV_PRESET,
        },
        AppPresetId::Everything => AppPresetSpec {
            id,
            app_id: id.app_id(),
            file_name: "Everything.ini",
            base_dir: PresetBaseDir::AppData,
            relative_path: r"Everything\Everything.ini",
            contents: EVERYTHING_PRESET,
        },
        AppPresetId::WindowsTerminal => AppPresetSpec {
            id,
            app_id: id.app_id(),
            file_name: "settings.json",
            base_dir: PresetBaseDir::LocalAppData,
            relative_path: r"Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json",
            contents: WINDOWS_TERMINAL_PRESET,
        },
        AppPresetId::NilesoftShell => AppPresetSpec {
            id,
            app_id: id.app_id(),
            file_name: "theme.nss",
            base_dir: PresetBaseDir::LocalAppData,
            relative_path: r"Nilesoft\Shell\theme.nss",
            contents: NILESOFT_SHELL_PRESET,
        },
        AppPresetId::Zed => AppPresetSpec {
            id,
            app_id: id.app_id(),
            file_name: "settings.json",
            base_dir: PresetBaseDir::AppData,
            relative_path: r"Zed\settings.json",
            contents: ZED_PRESET,
        },
    }
}

/// Resolves the target config file path for `preset`, using `base_override` when supplied
/// (ideal for isolated tests) or falling back to standard Windows `APPDATA`/`LOCALAPPDATA`.
pub fn resolve_preset_path(
    preset: AppPresetId,
    base_override: Option<&Path>,
) -> Result<PathBuf, CoreError> {
    preset_spec(preset).resolve_target_path(base_override)
}

/// Applies a reversible application cohesion preset with mandatory Write-Ahead backup:
///
/// 1. Calls `backend.file_backup().backup_file(target_path, backup_path)` into
///    `paths.preset_backup_file(...)` (`%LOCALAPPDATA%\WinDust\journal\backups\`) BEFORE any write.
/// 2. Records [`JournalEntry::AppPresetChange`] in `session` and persists the WAL atomically.
/// 3. Pushes an explicit warning to `session.warnings` whenever `existed_before == true`.
/// 4. Writes the deterministic preset file bytes via `backend.file_backup().write_file_bytes(...)`.
pub fn apply_app_preset(
    preset: AppPresetId,
    target_path: &Path,
    session: &mut JournalSession,
    backend: &dyn SystemBackend,
    paths: &WinDustPaths,
    journal: &JournalStore,
) -> Result<AppPresetApplyResult, CoreError> {
    let spec = preset_spec(preset);
    let backup_dest = paths.preset_backup_file(&session.id, spec.app_id, spec.file_name);

    let backup = backend
        .file_backup()
        .backup_file(target_path, &backup_dest)?;
    if backup.existed_before && backup.backup_path.is_none() {
        return Err(CoreError::WinOps(windust_winops::WinOpsError::FileBackup(
            format!(
                "refusing to overwrite preexisting '{}' without a valid backup path",
                target_path.display()
            ),
        )));
    }

    session.entries.push(JournalEntry::AppPresetChange {
        app_id: spec.app_id.to_owned(),
        config_path: target_path.to_path_buf(),
        backup_path: backup.backup_path.clone(),
        existed_before: backup.existed_before,
    });

    if backup.existed_before {
        let saved_at = backup.backup_path.as_ref().map_or_else(
            || backup_dest.display().to_string(),
            |p| p.display().to_string(),
        );
        session.warnings.push(format!(
            "App preset '{}' backed up and replaced preexisting config '{}' (backup saved to '{}')",
            preset.title(),
            target_path.display(),
            saved_at
        ));
    }

    journal.save_atomic(session)?;
    backend
        .file_backup()
        .write_file_bytes(target_path, spec.contents.as_bytes())?;

    Ok(AppPresetApplyResult {
        preset,
        config_path: target_path.to_path_buf(),
        existed_before: backup.existed_before,
        backup_path: backup.backup_path,
        warning_overwrote_existing: backup.existed_before,
    })
}

fn resolve_env_base_dir(base_dir: PresetBaseDir) -> Result<PathBuf, CoreError> {
    let primary_var = match base_dir {
        PresetBaseDir::AppData => "APPDATA",
        PresetBaseDir::LocalAppData => "LOCALAPPDATA",
    };

    if let Some(val) = env::var_os(primary_var)
        && !val.is_empty()
    {
        return Ok(PathBuf::from(val));
    }

    if let Some(user_profile) = env::var_os("USERPROFILE")
        && !user_profile.is_empty()
    {
        let sub = match base_dir {
            PresetBaseDir::AppData => "Roaming",
            PresetBaseDir::LocalAppData => "Local",
        };
        return Ok(PathBuf::from(user_profile).join("AppData").join(sub));
    }

    Err(CoreError::HomeResolution(format!(
        "neither {primary_var} nor USERPROFILE is set"
    )))
}
