use std::path::Path;

use crate::traits::{
    ALLOWED_IFEO_TARGETS, RegHive, RegValue, RegistryKeySpec, RegistryOps, WinOpsError,
    is_allowed_ifeo_target, quote_windows_path,
};

/// Base HKLM Registry path for Image File Execution Options.
pub const IFEO_BASE_PATH: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";

/// Registry value name used by Windows IFEO to redirect executable launches.
pub const IFEO_DEBUGGER_VALUE_NAME: &str = "Debugger";

/// Builds the HKLM IFEO `Debugger` registry key for `target_exe` after strictly validating
/// against `ALLOWED_IFEO_TARGETS` (`taskmgr.exe` only in MVP v0.1).
///
/// Rejects `explorer.exe` and every executable outside the allowlist with
/// `WinOpsError::IfeoTargetNotAllowed`.
pub fn ifeo_debugger_key(target_exe: &str) -> Result<RegistryKeySpec, WinOpsError> {
    let trimmed = target_exe.trim();
    if !is_allowed_ifeo_target(trimmed) {
        return Err(WinOpsError::IfeoTargetNotAllowed(trimmed.to_owned()));
    }

    let canonical = ALLOWED_IFEO_TARGETS
        .iter()
        .copied()
        .find(|allowed| allowed.eq_ignore_ascii_case(trimmed))
        .unwrap_or(trimmed);

    Ok(RegistryKeySpec {
        hive: RegHive::Hklm,
        path: format!(r"{IFEO_BASE_PATH}\{canonical}"),
        name: IFEO_DEBUGGER_VALUE_NAME.to_owned(),
    })
}

/// Formats the IFEO `Debugger` value for `launcher_path`, always quoting the path with `"..."`
/// via `quote_windows_path`.
pub fn format_ifeo_debugger_value(launcher_path: &Path) -> Result<String, WinOpsError> {
    quote_windows_path(launcher_path)
}

/// Reads the current IFEO `Debugger` string value for an allowlisted target executable.
pub fn read_ifeo_debugger(
    registry: &dyn RegistryOps,
    target_exe: &str,
) -> Result<Option<String>, WinOpsError> {
    let key = ifeo_debugger_key(target_exe)?;
    match registry.read_value(&key)? {
        None => Ok(None),
        Some(RegValue::String(val) | RegValue::ExpandString(val)) => Ok(Some(val)),
        Some(RegValue::Dword(other)) => Err(WinOpsError::Registry(format!(
            "unexpected REG_DWORD ({other}) for IFEO Debugger at {}",
            key.path
        ))),
    }
}

/// Writes the quoted IFEO `Debugger` value for an allowlisted target executable and returns
/// the exact quoted string that was stored.
pub fn write_ifeo_debugger(
    registry: &dyn RegistryOps,
    target_exe: &str,
    launcher_path: &Path,
) -> Result<String, WinOpsError> {
    let key = ifeo_debugger_key(target_exe)?;
    let quoted = format_ifeo_debugger_value(launcher_path)?;
    registry.write_value(&key, &RegValue::String(quoted.clone()))?;
    Ok(quoted)
}

/// Restores an allowlisted target's IFEO `Debugger` value to `prior` (or deletes it if `None`).
pub fn restore_ifeo_debugger(
    registry: &dyn RegistryOps,
    target_exe: &str,
    prior: Option<&str>,
) -> Result<(), WinOpsError> {
    let key = ifeo_debugger_key(target_exe)?;
    match prior {
        Some(prev) => registry.write_value(&key, &RegValue::String(prev.to_owned())),
        None => registry.delete_value(&key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ifeo_key_allows_taskmgr_and_blocks_explorer_and_others() {
        let key = ifeo_debugger_key("taskmgr.exe").unwrap();
        assert_eq!(key.hive, RegHive::Hklm);
        assert_eq!(
            key.path,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe"
        );
        assert_eq!(key.name, "Debugger");

        let upper = ifeo_debugger_key("TaskMgr.EXE").unwrap();
        assert_eq!(upper, key);

        assert!(matches!(
            ifeo_debugger_key("explorer.exe"),
            Err(WinOpsError::IfeoTargetNotAllowed(_))
        ));
        assert!(matches!(
            ifeo_debugger_key("EXPLORER.EXE"),
            Err(WinOpsError::IfeoTargetNotAllowed(_))
        ));
        assert!(matches!(
            ifeo_debugger_key("notepad.exe"),
            Err(WinOpsError::IfeoTargetNotAllowed(_))
        ));
        assert!(matches!(
            ifeo_debugger_key(""),
            Err(WinOpsError::IfeoTargetNotAllowed(_))
        ));
    }

    #[test]
    fn ifeo_debugger_value_always_quotes_paths_including_spaces() {
        let spaced = Path::new(
            r"C:\Users\Jane Doe\AppData\Local\WinDust\apps\argus\argus-taskmgr-launcher.exe",
        );
        assert_eq!(
            format_ifeo_debugger_value(spaced).unwrap(),
            r#""C:\Users\Jane Doe\AppData\Local\WinDust\apps\argus\argus-taskmgr-launcher.exe""#
        );

        let no_spaces = Path::new(r"C:\WinDust\argus-taskmgr-launcher.exe");
        assert_eq!(
            format_ifeo_debugger_value(no_spaces).unwrap(),
            r#""C:\WinDust\argus-taskmgr-launcher.exe""#
        );

        let embedded_quote = Path::new(r#"C:\WinDust\bad"launcher.exe"#);
        assert!(matches!(
            format_ifeo_debugger_value(embedded_quote),
            Err(WinOpsError::InvalidPath(_))
        ));
    }
}
