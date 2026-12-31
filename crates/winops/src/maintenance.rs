use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::traits::{
    MaintenanceLogEvent, MaintenanceResult, MaintenanceTaskId, ServiceOps, WinOpsError,
};

/// Non-destructively renames `dir` to `<dir>.bak.<timestamp>` if `dir` exists.
///
/// Safety invariant: NEVER deletes `SoftwareDistribution` or `catroot2` destructively;
/// always preserves a timestamped `.bak.<timestamp>` backup sibling.
pub fn rename_dir_with_backup_suffix(
    dir: &Path,
    timestamp: u64,
) -> Result<Option<PathBuf>, WinOpsError> {
    if !dir.exists() {
        return Ok(None);
    }
    let Some(file_name) = dir.file_name().and_then(|n| n.to_str()) else {
        return Err(WinOpsError::InvalidPath(format!(
            "cannot determine directory name for '{}'",
            dir.display()
        )));
    };
    let backup_path = dir.with_file_name(format!("{file_name}.bak.{timestamp}"));
    fs::rename(dir, &backup_path).map_err(|err| {
        WinOpsError::Maintenance(format!(
            "failed to rename '{}' to '{}': {err}",
            dir.display(),
            backup_path.display()
        ))
    })?;
    Ok(Some(backup_path))
}

/// Returns current Unix timestamp in seconds for `.bak.<timestamp>` naming.
#[must_use]
pub fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// RAII guard guaranteeing Windows Update services (`wuauserv`, `bits`) are restarted
/// on scope exit even when an intermediate step errors or is cancelled.
pub struct ServiceRestartGuard<'a> {
    services: &'a dyn ServiceOps,
    service_names: Vec<&'static str>,
    restarted: bool,
}

impl<'a> ServiceRestartGuard<'a> {
    #[must_use]
    pub fn new(services: &'a dyn ServiceOps, service_names: Vec<&'static str>) -> Self {
        Self {
            services,
            service_names,
            restarted: false,
        }
    }

    /// Explicitly restarts all tracked services, reporting any errors while still attempting
    /// every remaining service.
    pub fn restart_now(
        &mut self,
        task: MaintenanceTaskId,
        on_log: &mut dyn FnMut(MaintenanceLogEvent),
    ) -> Vec<String> {
        if self.restarted {
            return Vec::new();
        }
        self.restarted = true;
        let mut errors = Vec::new();
        for name in &self.service_names {
            on_log(MaintenanceLogEvent {
                task,
                line: format!("Restarting service '{name}'..."),
                is_stderr: false,
            });
            if let Err(err) = self.services.start_service(name) {
                let msg = format!("Failed to restart service '{name}': {err}");
                on_log(MaintenanceLogEvent {
                    task,
                    line: msg.clone(),
                    is_stderr: true,
                });
                errors.push(msg);
            }
        }
        errors
    }
}

impl Drop for ServiceRestartGuard<'_> {
    fn drop(&mut self) {
        if self.restarted {
            return;
        }
        self.restarted = true;
        for name in &self.service_names {
            let _ = self.services.start_service(name);
        }
    }
}

/// Executes the non-destructive Windows Update cache reset workflow over any `ServiceOps`
/// and target directories (`SoftwareDistribution` and `catroot2`), guaranteeing service
/// restart via [`ServiceRestartGuard`] even on error or cancellation.
pub fn run_windows_update_cache_reset_with(
    services: &dyn ServiceOps,
    software_distribution_dir: &Path,
    catroot2_dir: &Path,
    timestamp: u64,
    cancel: &AtomicBool,
    on_log: &mut dyn FnMut(MaintenanceLogEvent),
) -> Result<MaintenanceResult, WinOpsError> {
    let task = MaintenanceTaskId::WindowsUpdateCacheReset;

    if cancel.load(Ordering::Relaxed) {
        return Err(WinOpsError::Maintenance(format!(
            "{} cancelled before start",
            task.title()
        )));
    }

    let target_services = vec!["wuauserv", "bits"];
    let mut stopped_services: Vec<&'static str> = Vec::new();

    for svc in &target_services {
        on_log(MaintenanceLogEvent {
            task,
            line: format!("Stopping service '{svc}'..."),
            is_stderr: false,
        });
        if let Err(err) = services.stop_service(svc) {
            // Restart any services already stopped before returning error.
            let mut guard = ServiceRestartGuard::new(services, stopped_services);
            let _ = guard.restart_now(task, on_log);
            return Err(WinOpsError::Maintenance(format!(
                "failed to stop service '{svc}': {err}"
            )));
        }
        stopped_services.push(svc);
    }

    // RAII guard ensures `bits` and `wuauserv` are ALWAYS restarted even on early error or panic.
    let mut restart_guard = ServiceRestartGuard::new(services, vec!["bits", "wuauserv"]);

    let rename_result: Result<Vec<PathBuf>, WinOpsError> = (|| {
        if cancel.load(Ordering::Relaxed) {
            return Err(WinOpsError::Maintenance(format!(
                "{} cancelled by user",
                task.title()
            )));
        }

        let mut backups = Vec::new();
        for dir in [software_distribution_dir, catroot2_dir] {
            if cancel.load(Ordering::Relaxed) {
                return Err(WinOpsError::Maintenance(format!(
                    "{} cancelled by user",
                    task.title()
                )));
            }
            match rename_dir_with_backup_suffix(dir, timestamp)? {
                Some(bak) => {
                    on_log(MaintenanceLogEvent {
                        task,
                        line: format!("Renamed '{}' -> '{}'", dir.display(), bak.display()),
                        is_stderr: false,
                    });
                    backups.push(bak);
                }
                None => {
                    on_log(MaintenanceLogEvent {
                        task,
                        line: format!("Directory '{}' not found; skipped.", dir.display()),
                        is_stderr: false,
                    });
                }
            }
        }
        Ok(backups)
    })();

    let restart_errors = restart_guard.restart_now(task, on_log);

    let backups = rename_result?;
    if !restart_errors.is_empty() {
        return Err(WinOpsError::Maintenance(format!(
            "Windows Update cache renamed, but service restart reported errors: {}",
            restart_errors.join("; ")
        )));
    }

    let summary = if backups.is_empty() {
        "Windows Update services cycled; cache directories were already absent.".to_owned()
    } else {
        format!(
            "Windows Update cache reset non-destructively ({} folder(s) backed up as .bak.{timestamp}) and wuauserv/bits restarted.",
            backups.len()
        )
    };

    Ok(MaintenanceResult {
        task,
        succeeded: true,
        exit_code: Some(0),
        reboot_recommended: task.reboot_recommended(),
        summary,
    })
}

/// Decodes a single streamed output chunk/line from Windows console tools (`DISM`, `SFC`, `netsh`, `winget`),
/// properly decoding UTF-16 LE lines (including non-ASCII accented characters and stray leading NUL bytes
/// after `\r\0\n\0` splits) emitted by `sfc.exe /scannow`.
#[must_use]
pub fn clean_streamed_console_line(raw: &[u8]) -> String {
    if raw.contains(&0) {
        // When a byte-oriented splitter splits `\r\0\n\0` on `\r` and `\n`, the next chunk often
        // begins with the trailing `0x00` high byte from `\n\0`. Strip one leading NUL if needed.
        let mut slice = raw;
        if slice.len() >= 3 && slice[0] == 0 && slice[1] != 0 {
            slice = &slice[1..];
        }
        let mut owned: Option<Vec<u8>> = None;
        if slice.len() % 2 == 1 {
            let mut padded = slice.to_vec();
            padded.push(0);
            owned = Some(padded);
        }
        let aligned = owned.as_deref().unwrap_or(slice);
        let units: Vec<u16> = aligned
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        if let Ok(decoded) = String::from_utf16(&units) {
            return decoded
                .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                .to_owned();
        }
    }
    let stripped: Vec<u8> = raw.iter().copied().filter(|&b| b != 0).collect();
    String::from_utf8_lossy(&stripped).trim().to_owned()
}

/// Production streaming runner for the 5 Windows 11 1-click maintenance tasks.
///
/// Every subprocess is spawned with `CREATE_NO_WINDOW` (`0x0800_0000`), streams stdout/stderr
/// line-by-line via `on_log`, and respects `cancel` (`AtomicBool`) by killing any active child.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealMaintenanceRunner;

impl RealMaintenanceRunner {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
mod win32_maintenance {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::{
        RealMaintenanceRunner, clean_streamed_console_line, run_windows_update_cache_reset_with,
        unix_timestamp_secs,
    };
    use crate::real_windows::RealServiceOps;
    use crate::traits::{
        MaintenanceLogEvent, MaintenanceResult, MaintenanceRunner, MaintenanceTaskId, WinOpsError,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn spawn_pipe_reader<R: Read + Send + 'static>(
        mut reader: R,
        is_stderr: bool,
        tx: mpsc::Sender<(bool, String)>,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let mut buf = [0_u8; 4096];
            let mut pending = Vec::new();
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                for &byte in &buf[..n] {
                    if byte == b'\n' || byte == b'\r' {
                        if !pending.is_empty() {
                            let line = clean_streamed_console_line(&pending);
                            pending.clear();
                            if !line.is_empty() && tx.send((is_stderr, line)).is_err() {
                                return;
                            }
                        }
                    } else {
                        pending.push(byte);
                    }
                }
            }
            if !pending.is_empty() {
                let line = clean_streamed_console_line(&pending);
                if !line.is_empty() {
                    let _ = tx.send((is_stderr, line));
                }
            }
        })
    }

    fn run_streaming_command(
        task: MaintenanceTaskId,
        program: &str,
        args: &[&str],
        cancel: &AtomicBool,
        on_log: &mut dyn FnMut(MaintenanceLogEvent),
    ) -> Result<Option<i32>, WinOpsError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(WinOpsError::Maintenance(format!(
                "{} cancelled by user",
                task.title()
            )));
        }

        on_log(MaintenanceLogEvent {
            task,
            line: format!("> {program} {}", args.join(" ")),
            is_stderr: false,
        });

        let mut child = Command::new(program)
            .creation_flags(CREATE_NO_WINDOW)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                WinOpsError::Maintenance(format!("failed to start '{program}': {err}"))
            })?;

        let (tx, rx) = mpsc::channel::<(bool, String)>();
        let stdout_handle = child
            .stdout
            .take()
            .map(|stdout| spawn_pipe_reader(stdout, false, tx.clone()));
        let stderr_handle = child
            .stderr
            .take()
            .map(|stderr| spawn_pipe_reader(stderr, true, tx.clone()));
        drop(tx);

        let mut cancelled = false;
        loop {
            if cancel.load(Ordering::Relaxed) {
                cancelled = true;
                let _ = child.kill();
                break;
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok((is_stderr, line)) => {
                    on_log(MaintenanceLogEvent {
                        task,
                        line,
                        is_stderr,
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        let status = child.wait().map_err(|err| {
            WinOpsError::Maintenance(format!("failed waiting on '{program}': {err}"))
        })?;

        if let Some(handle) = stdout_handle {
            let _ = handle.join();
        }
        if let Some(handle) = stderr_handle {
            let _ = handle.join();
        }

        if cancelled || cancel.load(Ordering::Relaxed) {
            return Err(WinOpsError::Maintenance(format!(
                "{} cancelled by user",
                task.title()
            )));
        }

        Ok(status.code())
    }

    fn run_command_sequence(
        task: MaintenanceTaskId,
        commands: &[(&str, &[&str])],
        cancel: &AtomicBool,
        on_log: &mut dyn FnMut(MaintenanceLogEvent),
    ) -> Result<MaintenanceResult, WinOpsError> {
        let mut last_code = Some(0);
        for (program, args) in commands {
            let code = run_streaming_command(task, program, args, cancel, on_log)?;
            last_code = code;
            if code != Some(0) && code != Some(3010) {
                return Ok(MaintenanceResult {
                    task,
                    succeeded: false,
                    exit_code: code,
                    reboot_recommended: task.reboot_recommended(),
                    summary: format!(
                        "{} exited with code {:?} during '{}'",
                        task.title(),
                        code,
                        program
                    ),
                });
            }
        }

        let reboot_recommended = task.reboot_recommended() || last_code == Some(3010);
        Ok(MaintenanceResult {
            task,
            succeeded: true,
            exit_code: last_code,
            reboot_recommended,
            summary: format!("{} completed successfully.", task.title()),
        })
    }

    impl MaintenanceRunner for RealMaintenanceRunner {
        fn run_maintenance(
            &self,
            task: MaintenanceTaskId,
            cancel: &AtomicBool,
            on_log: &mut dyn FnMut(MaintenanceLogEvent),
        ) -> Result<MaintenanceResult, WinOpsError> {
            match task {
                MaintenanceTaskId::DismRestoreHealth => run_command_sequence(
                    task,
                    &[(
                        "dism.exe",
                        &["/Online", "/Cleanup-Image", "/RestoreHealth", "/English"],
                    )],
                    cancel,
                    on_log,
                ),
                MaintenanceTaskId::SfcScanNow => {
                    run_command_sequence(task, &[("sfc.exe", &["/scannow"])], cancel, on_log)
                }
                MaintenanceTaskId::NetworkReset => run_command_sequence(
                    task,
                    &[
                        ("ipconfig.exe", &["/flushdns"]),
                        ("netsh.exe", &["winsock", "reset"]),
                        ("netsh.exe", &["int", "ip", "reset"]),
                    ],
                    cancel,
                    on_log,
                ),
                MaintenanceTaskId::WindowsUpdateCacheReset => {
                    let system_root = std::env::var_os("SystemRoot")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
                    let sw_dist = system_root.join("SoftwareDistribution");
                    let catroot2 = system_root.join("System32").join("catroot2");
                    let services = RealServiceOps::new();
                    run_windows_update_cache_reset_with(
                        &services,
                        &sw_dist,
                        &catroot2,
                        unix_timestamp_secs(),
                        cancel,
                        on_log,
                    )
                }
                MaintenanceTaskId::StoreAndWingetRepair => run_command_sequence(
                    task,
                    &[
                        ("winget.exe", &["source", "reset", "--force"]),
                        ("winget.exe", &["source", "update"]),
                        (
                            "powershell.exe",
                            &[
                                "-NoProfile",
                                "-NonInteractive",
                                "-ExecutionPolicy",
                                "Bypass",
                                "-Command",
                                "Get-AppxPackage -Name Microsoft.WindowsStore -ErrorAction SilentlyContinue | ForEach-Object { Add-AppxPackage -DisableDevelopmentMode -Register ($_.InstallLocation + '\\AppXManifest.xml') -ErrorAction SilentlyContinue }",
                            ],
                        ),
                    ],
                    cancel,
                    on_log,
                ),
            }
        }
    }
}

#[cfg(not(windows))]
mod non_windows_maintenance {
    use std::sync::atomic::AtomicBool;

    use super::RealMaintenanceRunner;
    use crate::traits::{
        MaintenanceLogEvent, MaintenanceResult, MaintenanceRunner, MaintenanceTaskId, WinOpsError,
    };

    impl MaintenanceRunner for RealMaintenanceRunner {
        fn run_maintenance(
            &self,
            _task: MaintenanceTaskId,
            _cancel: &AtomicBool,
            _on_log: &mut dyn FnMut(MaintenanceLogEvent),
        ) -> Result<MaintenanceResult, WinOpsError> {
            Err(WinOpsError::Maintenance(
                "RealMaintenanceRunner is only supported on Windows".to_owned(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{MockFaultRule, MockSystemBackend};
    use crate::traits::{ServiceStartType, ServiceState, SystemBackend};
    use tempfile::tempdir;

    #[test]
    fn wu_cache_reset_renames_non_destructively_and_restarts_services() {
        let dir = tempdir().unwrap();
        let sw_dist = dir.path().join("SoftwareDistribution");
        let catroot2 = dir.path().join("catroot2");
        fs::create_dir_all(&sw_dist).unwrap();
        fs::create_dir_all(&catroot2).unwrap();
        fs::write(sw_dist.join("download.dat"), b"cache").unwrap();
        fs::write(catroot2.join("edb.log"), b"cat").unwrap();

        let mock = MockSystemBackend::new();
        mock.set_service_state(
            "wuauserv",
            ServiceState {
                start_type: ServiceStartType::Manual,
                running: true,
            },
        );
        mock.set_service_state(
            "bits",
            ServiceState {
                start_type: ServiceStartType::Manual,
                running: true,
            },
        );

        let cancel = AtomicBool::new(false);
        let mut logs = Vec::new();
        let res = run_windows_update_cache_reset_with(
            mock.services(),
            &sw_dist,
            &catroot2,
            1_735_500_000,
            &cancel,
            &mut |evt| logs.push(evt),
        )
        .unwrap();

        assert!(res.succeeded);
        assert!(!sw_dist.exists());
        assert!(!catroot2.exists());
        assert!(
            dir.path()
                .join("SoftwareDistribution.bak.1735500000")
                .join("download.dat")
                .is_file()
        );
        assert!(
            dir.path()
                .join("catroot2.bak.1735500000")
                .join("edb.log")
                .is_file()
        );
        // Both services MUST be running again!
        assert!(mock.services().query_service("wuauserv").unwrap().running);
        assert!(mock.services().query_service("bits").unwrap().running);
        assert!(!logs.is_empty());
    }

    #[test]
    fn wu_cache_reset_restarts_services_via_raii_guard_even_when_cancelled() {
        let dir = tempdir().unwrap();
        let sw_dist = dir.path().join("SoftwareDistribution");
        let catroot2 = dir.path().join("catroot2");
        fs::create_dir_all(&sw_dist).unwrap();

        let mock = MockSystemBackend::new();
        mock.set_service_state(
            "wuauserv",
            ServiceState {
                start_type: ServiceStartType::Manual,
                running: true,
            },
        );
        mock.set_service_state(
            "bits",
            ServiceState {
                start_type: ServiceStartType::Manual,
                running: true,
            },
        );

        // Trigger cancel as soon as bits is stopped.
        let cancel = AtomicBool::new(false);
        let err = run_windows_update_cache_reset_with(
            mock.services(),
            &sw_dist,
            &catroot2,
            1_735_500_001,
            &cancel,
            &mut |evt| {
                if evt.line.contains("Stopping service 'bits'") {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
        )
        .unwrap_err();
        assert!(matches!(err, WinOpsError::Maintenance(_)));
        // RAII guard MUST have restarted both services even after cancellation!
        assert!(mock.services().query_service("wuauserv").unwrap().running);
        assert!(mock.services().query_service("bits").unwrap().running);
        // Directory was NOT renamed because cancel fired before rename.
        assert!(sw_dist.exists());
    }

    #[test]
    fn wu_cache_reset_restarts_wuauserv_if_bits_stop_fails() {
        let dir = tempdir().unwrap();
        let mock = MockSystemBackend::new();
        mock.set_service_state(
            "wuauserv",
            ServiceState {
                start_type: ServiceStartType::Manual,
                running: true,
            },
        );
        mock.set_service_state(
            "bits",
            ServiceState {
                start_type: ServiceStartType::Manual,
                running: true,
            },
        );
        mock.inject_fault(
            MockFaultRule::FailServiceOp {
                service_name: "bits".to_owned(),
                message: "simulated bits stop failure".to_owned(),
            },
            true,
        );

        let cancel = AtomicBool::new(false);
        let err = run_windows_update_cache_reset_with(
            mock.services(),
            &dir.path().join("SoftwareDistribution"),
            &dir.path().join("catroot2"),
            1_735_500_002,
            &cancel,
            &mut |_| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("bits"));
        assert!(mock.services().query_service("wuauserv").unwrap().running);
    }

    #[test]
    fn clean_streamed_console_line_handles_utf16_nul_bytes() {
        let utf16_like = b"B\0e\0g\0i\0n\0n\0i\0n\0g\0 \0s\0c\0a\0n\0";
        assert_eq!(clean_streamed_console_line(utf16_like), "Beginning scan");

        // UTF-16 LE with a stray leading 0x00 from previous `\n\0` split and Spanish accented `á`/`ú`.
        let mut spanish_utf16 = vec![0u8];
        for unit in "Este proceso tardará algún tiempo.".encode_utf16() {
            spanish_utf16.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(
            clean_streamed_console_line(&spanish_utf16),
            "Este proceso tardará algún tiempo."
        );

        // Plain UTF-8 line passes through cleanly.
        assert_eq!(
            clean_streamed_console_line("Operación completada.\n".as_bytes()),
            "Operación completada."
        );
    }
}
