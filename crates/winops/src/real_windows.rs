use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::redirect;
use sha2::{Digest, Sha256};

use crate::providers::{GitHubReleaseProvider, WinGetProvider};
use crate::traits::{
    AutostartOps, DownloadedFile, Downloader, MAX_DOWNLOAD_BYTES, PackageProvider, RegHive,
    RegValue, RegistryKeySpec, RegistryOps, ServiceOps, SystemBackend, SystemInspector,
    WinOpsError, format_command_line, is_allowed_download_url,
};

/// HKCU Registry path for per-user Run autostart entries.
pub const HKCU_RUN_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Maximum redirect hops permitted during artifact downloads.
const MAX_REDIRECT_HOPS: usize = 10;

/// Validates a download or redirect URL against the strict HTTPS GitHub allowlist.
pub fn validate_download_url(raw_url: &str) -> Result<(), WinOpsError> {
    if is_allowed_download_url(raw_url) {
        Ok(())
    } else {
        Err(WinOpsError::DownloadRejected {
            url: raw_url.to_owned(),
            reason: "URL must use HTTPS on github.com or *.githubusercontent.com".to_owned(),
        })
    }
}

/// Ensures an autostart command line has its executable path quoted (`"..."`) and contains
/// no forbidden control characters.
///
/// If `command_line` is already wrapped with leading `"` and a closing `"`, it is validated
/// and returned trimmed. Otherwise it is treated as a path and quoted via `format_command_line`.
pub fn ensure_quoted_run_command(command_line: &str) -> Result<String, WinOpsError> {
    let trimmed = command_line.trim();
    if trimmed.is_empty() {
        return Err(WinOpsError::InvalidPath(
            "autostart command line cannot be empty".to_owned(),
        ));
    }
    if trimmed.contains('\0') || trimmed.contains('\r') || trimmed.contains('\n') {
        return Err(WinOpsError::InvalidPath(
            "autostart command line contains forbidden control characters".to_owned(),
        ));
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let Some(end_quote) = rest.find('"') else {
            return Err(WinOpsError::InvalidPath(format!(
                "autostart command line has unclosed quote: {trimmed}"
            )));
        };
        if end_quote == 0 {
            return Err(WinOpsError::InvalidPath(
                "autostart executable path inside quotes cannot be empty".to_owned(),
            ));
        }
        return Ok(trimmed.to_owned());
    }

    format_command_line(Path::new(trimmed), &[])
}

fn part_path_for(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn validate_sha256_hex(expected_sha256: &str) -> Result<String, WinOpsError> {
    let trimmed = expected_sha256.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(WinOpsError::Other(format!(
            "invalid expected SHA-256 digest '{trimmed}'"
        )));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Streams `reader` to a `.part` sibling of `dest`, enforces `max_bytes` (capped at
/// `MAX_DOWNLOAD_BYTES`), computes SHA-256 in streaming, deletes `.part` on any error,
/// mismatch, or size overflow, and atomically moves the verified file to `dest`.
pub fn stream_and_verify<R: Read>(
    mut reader: R,
    url: &str,
    dest: &Path,
    expected_sha256: &str,
    max_bytes: u64,
) -> Result<DownloadedFile, WinOpsError> {
    let expected_lower = validate_sha256_hex(expected_sha256)?;
    let effective_max = max_bytes.min(MAX_DOWNLOAD_BYTES);

    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let part_path = part_path_for(dest);
    let _ = fs::remove_file(&part_path);

    let stream_res: Result<(u64, String), WinOpsError> = (|| {
        let mut out = File::create(&part_path)?;
        let mut hasher = Sha256::new();
        let mut buf = [0_u8; 64 * 1024];
        let mut total: u64 = 0;

        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > effective_max {
                return Err(WinOpsError::DownloadTooLarge {
                    url: url.to_owned(),
                    max_bytes: effective_max,
                });
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])?;
        }

        out.sync_all()?;
        Ok((total, hex::encode(hasher.finalize())))
    })();

    let (size_bytes, actual_sha256) = match stream_res {
        Ok(res) => res,
        Err(err) => {
            let _ = fs::remove_file(&part_path);
            return Err(err);
        }
    };

    if actual_sha256 != expected_lower {
        let _ = fs::remove_file(&part_path);
        return Err(WinOpsError::Sha256Mismatch {
            expected: expected_lower,
            actual: actual_sha256,
        });
    }

    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    if let Err(err) = fs::rename(&part_path, dest) {
        let _ = fs::remove_file(&part_path);
        return Err(WinOpsError::Io(err));
    }

    Ok(DownloadedFile {
        path: dest.to_path_buf(),
        sha256: actual_sha256,
        size_bytes,
    })
}

/// Hardened HTTP downloader using `reqwest` (`native-tls` / Windows Schannel) with
/// per-hop HTTPS redirect validation, streaming 250 MiB cap, and streaming SHA-256 verification.
#[derive(Debug, Clone)]
pub struct RealDownloader {
    client: Client,
}

impl RealDownloader {
    pub fn new() -> Result<Self, WinOpsError> {
        let policy = redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECT_HOPS {
                return attempt.error("too many redirects");
            }
            let next_url = attempt.url().as_str().to_owned();
            if !is_allowed_download_url(&next_url) {
                return attempt.error(format!("redirect to disallowed host or scheme: {next_url}"));
            }
            attempt.follow()
        });

        let client = Client::builder()
            .user_agent(concat!("WinDust/", env!("CARGO_PKG_VERSION")))
            .redirect(policy)
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|err| WinOpsError::Other(format!("failed to build HTTP client: {err}")))?;

        Ok(Self { client })
    }
}

impl Downloader for RealDownloader {
    fn download_and_verify(
        &self,
        url: &str,
        dest: &Path,
        expected_sha256: &str,
        max_bytes: u64,
    ) -> Result<DownloadedFile, WinOpsError> {
        validate_download_url(url)?;
        let effective_max = max_bytes.min(MAX_DOWNLOAD_BYTES);

        let response =
            self.client
                .get(url)
                .send()
                .map_err(|err| WinOpsError::DownloadRejected {
                    url: url.to_owned(),
                    reason: err.to_string(),
                })?;

        validate_download_url(response.url().as_str())?;

        if !response.status().is_success() {
            return Err(WinOpsError::DownloadRejected {
                url: url.to_owned(),
                reason: format!("unexpected HTTP status {}", response.status()),
            });
        }

        if let Some(content_len) = response.content_length()
            && content_len > effective_max
        {
            return Err(WinOpsError::DownloadTooLarge {
                url: url.to_owned(),
                max_bytes: effective_max,
            });
        }

        stream_and_verify(response, url, dest, expected_sha256, effective_max)
    }
}

/// Real Windows Registry operations backed by `winreg`.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealRegistryOps;

impl RealRegistryOps {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// Real Windows Service Control Manager (SCM) operations backed by `windows-sys`.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealServiceOps;

impl RealServiceOps {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// Real HKCU Run autostart operations ensuring executable paths are always quoted.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealAutostartOps {
    registry: RealRegistryOps,
}

impl RealAutostartOps {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            registry: RealRegistryOps::new(),
        }
    }

    fn run_key(value_name: &str) -> RegistryKeySpec {
        RegistryKeySpec {
            hive: RegHive::Hkcu,
            path: HKCU_RUN_PATH.to_owned(),
            name: value_name.to_owned(),
        }
    }
}

impl AutostartOps for RealAutostartOps {
    fn read_run_entry(&self, value_name: &str) -> Result<Option<String>, WinOpsError> {
        match self.registry.read_value(&Self::run_key(value_name))? {
            None => Ok(None),
            Some(RegValue::String(s) | RegValue::ExpandString(s)) => Ok(Some(s)),
            Some(RegValue::Dword(v)) => Err(WinOpsError::Registry(format!(
                "unexpected REG_DWORD ({v}) in HKCU\\...\\Run\\{value_name}"
            ))),
        }
    }

    fn write_run_entry(&self, value_name: &str, command_line: &str) -> Result<(), WinOpsError> {
        let quoted = ensure_quoted_run_command(command_line)?;
        self.registry
            .write_value(&Self::run_key(value_name), &RegValue::String(quoted))
    }

    fn write_raw_run_entry(
        &self,
        value_name: &str,
        raw_command_line: &str,
    ) -> Result<(), WinOpsError> {
        self.registry.write_value(
            &Self::run_key(value_name),
            &RegValue::String(raw_command_line.to_owned()),
        )
    }

    fn delete_run_entry(&self, value_name: &str) -> Result<(), WinOpsError> {
        self.registry.delete_value(&Self::run_key(value_name))
    }
}

/// Real Windows 11 system inspector (build, elevation, disk space, pending reboot, restore point, settings).
#[derive(Debug, Default, Clone, Copy)]
pub struct RealSystemInspector;

impl RealSystemInspector {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// Production Windows 11 `SystemBackend` combining real OS operations and package providers.
#[derive(Debug)]
pub struct RealSystemBackend {
    registry: RealRegistryOps,
    services: RealServiceOps,
    autostart: RealAutostartOps,
    downloader: RealDownloader,
    inspector: RealSystemInspector,
    winget: WinGetProvider,
    github: GitHubReleaseProvider,
}

impl RealSystemBackend {
    pub fn new() -> Result<Self, WinOpsError> {
        Ok(Self {
            registry: RealRegistryOps::new(),
            services: RealServiceOps::new(),
            autostart: RealAutostartOps::new(),
            downloader: RealDownloader::new()?,
            inspector: RealSystemInspector::new(),
            winget: WinGetProvider::new(),
            github: GitHubReleaseProvider::new(),
        })
    }
}

impl SystemBackend for RealSystemBackend {
    fn registry(&self) -> &dyn RegistryOps {
        &self.registry
    }

    fn services(&self) -> &dyn ServiceOps {
        &self.services
    }

    fn autostart(&self) -> &dyn AutostartOps {
        &self.autostart
    }

    fn downloader(&self) -> &dyn Downloader {
        &self.downloader
    }

    fn inspector(&self) -> &dyn SystemInspector {
        &self.inspector
    }

    fn provider(&self, name: &str) -> Option<&dyn PackageProvider> {
        match name {
            "winget" => Some(&self.winget),
            "github_release" => Some(&self.github),
            _ => None,
        }
    }

    fn providers(&self) -> Vec<&dyn PackageProvider> {
        vec![&self.winget, &self.github]
    }
}

#[cfg(windows)]
mod win32_impl {
    use std::ffi::OsStr;
    use std::io::ErrorKind;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;
    use std::ptr;
    use std::thread;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{
        BOOL, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_SERVICE_ALREADY_RUNNING,
        ERROR_SERVICE_NOT_ACTIVE, FALSE, GetLastError,
    };
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, CheckTokenMembership, FreeSid, PSID, SECURITY_NT_AUTHORITY,
    };
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::Services::{
        ChangeServiceConfigW, CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW,
        QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatus, SC_HANDLE,
        SC_MANAGER_CONNECT, SERVICE_AUTO_START, SERVICE_BOOT_START, SERVICE_CHANGE_CONFIG,
        SERVICE_CONTROL_STOP, SERVICE_DEMAND_START, SERVICE_DISABLED, SERVICE_NO_CHANGE,
        SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
        SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED,
        SERVICE_SYSTEM_START, StartServiceW,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use winreg::RegKey;
    use winreg::RegValue as WinRegRawValue;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, RegType};

    use super::{RealRegistryOps, RealServiceOps, RealSystemInspector};
    use crate::providers::WinGetProvider;
    use crate::traits::{
        PackageProvider, PendingRebootStatus, RegHive, RegValue, RegistryKeySpec, RegistryOps,
        RestorePointOutcome, ServiceOps, ServiceStartType, ServiceState, SystemInspector,
        WinOpsError,
    };

    const SECURITY_BUILTIN_DOMAIN_RID: u32 = 0x0000_0020;
    const DOMAIN_ALIAS_RID_ADMINS: u32 = 0x0000_0220;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    struct SidGuard(PSID);

    impl Drop for SidGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by `AllocateAndInitializeSid`.
                unsafe {
                    FreeSid(self.0);
                }
            }
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn path_to_wide_null(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    fn map_reg_io_err(context: &str, err: std::io::Error) -> WinOpsError {
        if err.kind() == ErrorKind::PermissionDenied {
            WinOpsError::AccessDenied(format!("{context}: {err}"))
        } else {
            WinOpsError::Registry(format!("{context}: {err}"))
        }
    }

    fn map_win32_service_err(context: &str, code: u32) -> WinOpsError {
        if code == ERROR_ACCESS_DENIED {
            WinOpsError::AccessDenied(format!("{context} (Win32 error {code})"))
        } else {
            WinOpsError::Service(format!("{context} (Win32 error {code})"))
        }
    }

    fn root_key(hive: RegHive) -> RegKey {
        match hive {
            RegHive::Hklm => RegKey::predef(HKEY_LOCAL_MACHINE),
            RegHive::Hkcu => RegKey::predef(HKEY_CURRENT_USER),
        }
    }

    fn encode_utf16_reg_string(s: &str) -> Vec<u8> {
        let wide = to_wide_null(s);
        let mut bytes = Vec::with_capacity(wide.len() * 2);
        for unit in wide {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    impl RegistryOps for RealRegistryOps {
        fn read_value(&self, key: &RegistryKeySpec) -> Result<Option<RegValue>, WinOpsError> {
            let root = root_key(key.hive);
            let subkey = match root.open_subkey_with_flags(&key.path, KEY_READ) {
                Ok(k) => k,
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
                Err(err) => {
                    return Err(map_reg_io_err(
                        &format!("open {:?}\\{}", key.hive, key.path),
                        err,
                    ));
                }
            };

            let raw = match subkey.get_raw_value(&key.name) {
                Ok(v) => v,
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
                Err(err) => {
                    return Err(map_reg_io_err(
                        &format!("read {:?}\\{}\\{}", key.hive, key.path, key.name),
                        err,
                    ));
                }
            };

            match raw.vtype {
                RegType::REG_DWORD => {
                    if raw.bytes.len() < 4 {
                        return Err(WinOpsError::Registry(format!(
                            "malformed REG_DWORD at {:?}\\{}\\{}",
                            key.hive, key.path, key.name
                        )));
                    }
                    let val = u32::from_le_bytes([
                        raw.bytes[0],
                        raw.bytes[1],
                        raw.bytes[2],
                        raw.bytes[3],
                    ]);
                    Ok(Some(RegValue::Dword(val)))
                }
                RegType::REG_SZ => {
                    let val: String = subkey.get_value(&key.name).map_err(|err| {
                        map_reg_io_err(
                            &format!("decode REG_SZ {:?}\\{}\\{}", key.hive, key.path, key.name),
                            err,
                        )
                    })?;
                    Ok(Some(RegValue::String(val)))
                }
                RegType::REG_EXPAND_SZ => {
                    let val: String = subkey.get_value(&key.name).map_err(|err| {
                        map_reg_io_err(
                            &format!(
                                "decode REG_EXPAND_SZ {:?}\\{}\\{}",
                                key.hive, key.path, key.name
                            ),
                            err,
                        )
                    })?;
                    Ok(Some(RegValue::ExpandString(val)))
                }
                other => Err(WinOpsError::Registry(format!(
                    "unsupported registry value type {other:?} at {:?}\\{}\\{}",
                    key.hive, key.path, key.name
                ))),
            }
        }

        fn write_value(&self, key: &RegistryKeySpec, value: &RegValue) -> Result<(), WinOpsError> {
            let root = root_key(key.hive);
            let (subkey, _) = root.create_subkey(&key.path).map_err(|err| {
                map_reg_io_err(&format!("create {:?}\\{}", key.hive, key.path), err)
            })?;

            let res = match value {
                RegValue::Dword(v) => subkey.set_value(&key.name, v),
                RegValue::String(s) => subkey.set_value(&key.name, s),
                RegValue::ExpandString(s) => {
                    let raw = WinRegRawValue {
                        bytes: encode_utf16_reg_string(s),
                        vtype: RegType::REG_EXPAND_SZ,
                    };
                    subkey.set_raw_value(&key.name, &raw)
                }
            };

            res.map_err(|err| {
                map_reg_io_err(
                    &format!("write {:?}\\{}\\{}", key.hive, key.path, key.name),
                    err,
                )
            })
        }

        fn delete_value(&self, key: &RegistryKeySpec) -> Result<(), WinOpsError> {
            let root = root_key(key.hive);
            let subkey = match root.open_subkey_with_flags(&key.path, KEY_SET_VALUE) {
                Ok(k) => k,
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
                Err(err) => {
                    return Err(map_reg_io_err(
                        &format!("open for delete {:?}\\{}", key.hive, key.path),
                        err,
                    ));
                }
            };

            match subkey.delete_value(&key.name) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
                Err(err) => Err(map_reg_io_err(
                    &format!("delete {:?}\\{}\\{}", key.hive, key.path, key.name),
                    err,
                )),
            }
        }
    }

    struct ScHandleGuard(SC_HANDLE);

    impl Drop for ScHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is a valid handle returned by `OpenSCManagerW` or `OpenServiceW`.
                unsafe {
                    CloseServiceHandle(self.0);
                }
            }
        }
    }

    fn open_scm() -> Result<ScHandleGuard, WinOpsError> {
        // SAFETY: Passing null pointers opens the local active SCM database.
        let handle = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
        if handle.is_null() {
            // SAFETY: Immediately retrieves last Win32 error on this thread.
            let code = unsafe { GetLastError() };
            return Err(map_win32_service_err("OpenSCManagerW failed", code));
        }
        Ok(ScHandleGuard(handle))
    }

    fn open_service(
        scm: &ScHandleGuard,
        service_name: &str,
        desired_access: u32,
    ) -> Result<ScHandleGuard, WinOpsError> {
        let wide = to_wide_null(service_name);
        // SAFETY: `scm.0` is valid and `wide` is null-terminated UTF-16.
        let handle = unsafe { OpenServiceW(scm.0, wide.as_ptr(), desired_access) };
        if handle.is_null() {
            // SAFETY: Retrieves last Win32 error on this thread.
            let code = unsafe { GetLastError() };
            return Err(map_win32_service_err(
                &format!("OpenServiceW('{service_name}') failed"),
                code,
            ));
        }
        Ok(ScHandleGuard(handle))
    }

    fn win32_to_start_type(raw: u32) -> ServiceStartType {
        match raw {
            SERVICE_AUTO_START => ServiceStartType::Automatic,
            SERVICE_DEMAND_START => ServiceStartType::Manual,
            SERVICE_DISABLED => ServiceStartType::Disabled,
            SERVICE_BOOT_START => ServiceStartType::Boot,
            SERVICE_SYSTEM_START => ServiceStartType::System,
            other => ServiceStartType::Unknown(other),
        }
    }

    fn start_type_to_win32(start_type: ServiceStartType) -> u32 {
        match start_type {
            ServiceStartType::Automatic => SERVICE_AUTO_START,
            ServiceStartType::Manual => SERVICE_DEMAND_START,
            ServiceStartType::Disabled => SERVICE_DISABLED,
            ServiceStartType::Boot => SERVICE_BOOT_START,
            ServiceStartType::System => SERVICE_SYSTEM_START,
            ServiceStartType::Unknown(raw) => raw,
        }
    }

    fn query_status(
        svc: &ScHandleGuard,
        service_name: &str,
    ) -> Result<SERVICE_STATUS, WinOpsError> {
        let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: `svc.0` is valid and `status` is properly aligned writable memory.
        let ok = unsafe { QueryServiceStatus(svc.0, &mut status) };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(map_win32_service_err(
                &format!("QueryServiceStatus('{service_name}') failed"),
                code,
            ));
        }
        Ok(status)
    }

    impl ServiceOps for RealServiceOps {
        fn query_service(&self, service_name: &str) -> Result<ServiceState, WinOpsError> {
            let scm = open_scm()?;
            let svc = open_service(
                &scm,
                service_name,
                SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS,
            )?;

            let mut needed: u32 = 0;
            // SAFETY: Probes required buffer size with null buffer / 0 length.
            let ok = unsafe { QueryServiceConfigW(svc.0, ptr::null_mut(), 0, &mut needed) };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                if code != ERROR_INSUFFICIENT_BUFFER || needed == 0 {
                    return Err(map_win32_service_err(
                        &format!("QueryServiceConfigW('{service_name}') probe failed"),
                        code,
                    ));
                }
            }

            let min_config_size = std::mem::size_of::<QUERY_SERVICE_CONFIGW>();
            if (needed as usize) < min_config_size {
                return Err(WinOpsError::Service(format!(
                    "QueryServiceConfigW('{service_name}') reported buffer size {needed} smaller than QUERY_SERVICE_CONFIGW ({min_config_size})"
                )));
            }

            let mut buf = vec![0_u8; needed as usize];
            let mut returned: u32 = 0;
            // SAFETY: `buf` has at least `needed >= size_of::<QUERY_SERVICE_CONFIGW>()` bytes; `QUERY_SERVICE_CONFIGW` is filled by Win32.
            let ok = unsafe {
                QueryServiceConfigW(
                    svc.0,
                    buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>(),
                    needed,
                    &mut returned,
                )
            };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(map_win32_service_err(
                    &format!("QueryServiceConfigW('{service_name}') failed"),
                    code,
                ));
            }
            if (returned as usize) < min_config_size {
                return Err(WinOpsError::Service(format!(
                    "QueryServiceConfigW('{service_name}') returned {returned} bytes, smaller than QUERY_SERVICE_CONFIGW ({min_config_size})"
                )));
            }

            // SAFETY: `QueryServiceConfigW` succeeded and initialized the struct at the start of `buf`.
            let config =
                unsafe { ptr::read_unaligned(buf.as_ptr().cast::<QUERY_SERVICE_CONFIGW>()) };
            let status = query_status(&svc, service_name)?;
            let running = status.dwCurrentState == SERVICE_RUNNING
                || status.dwCurrentState == SERVICE_START_PENDING;

            Ok(ServiceState {
                start_type: win32_to_start_type(config.dwStartType),
                running,
            })
        }

        fn set_start_type(
            &self,
            service_name: &str,
            start_type: ServiceStartType,
        ) -> Result<(), WinOpsError> {
            let scm = open_scm()?;
            let svc = open_service(&scm, service_name, SERVICE_CHANGE_CONFIG)?;
            let win32_start = start_type_to_win32(start_type);

            // SAFETY: Only `dwStartType` is modified; all other parameters are `SERVICE_NO_CHANGE` / null.
            let ok = unsafe {
                ChangeServiceConfigW(
                    svc.0,
                    SERVICE_NO_CHANGE,
                    win32_start,
                    SERVICE_NO_CHANGE,
                    ptr::null(),
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                )
            };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(map_win32_service_err(
                    &format!("ChangeServiceConfigW('{service_name}') failed"),
                    code,
                ));
            }
            Ok(())
        }

        fn stop_service(&self, service_name: &str) -> Result<(), WinOpsError> {
            let scm = open_scm()?;
            let svc = open_service(&scm, service_name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;

            let current = query_status(&svc, service_name)?;
            if current.dwCurrentState == SERVICE_STOPPED {
                return Ok(());
            }

            if current.dwCurrentState != SERVICE_STOP_PENDING {
                let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
                // SAFETY: Sends `SERVICE_CONTROL_STOP` to the valid service handle.
                let ok = unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut status) };
                if ok == 0 {
                    let code = unsafe { GetLastError() };
                    if code == ERROR_SERVICE_NOT_ACTIVE {
                        return Ok(());
                    }
                    return Err(map_win32_service_err(
                        &format!("ControlService(STOP, '{service_name}') failed"),
                        code,
                    ));
                }
            }

            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                let st = query_status(&svc, service_name)?;
                if st.dwCurrentState == SERVICE_STOPPED {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(200));
            }

            Err(WinOpsError::Service(format!(
                "timed out waiting for service '{service_name}' to stop"
            )))
        }

        fn start_service(&self, service_name: &str) -> Result<(), WinOpsError> {
            let scm = open_scm()?;
            let svc = open_service(&scm, service_name, SERVICE_START | SERVICE_QUERY_STATUS)?;

            let current = query_status(&svc, service_name)?;
            if current.dwCurrentState == SERVICE_RUNNING {
                return Ok(());
            }

            if current.dwCurrentState != SERVICE_START_PENDING {
                // SAFETY: Starts the valid service handle with zero arguments.
                let ok = unsafe { StartServiceW(svc.0, 0, ptr::null()) };
                if ok == 0 {
                    let code = unsafe { GetLastError() };
                    if code == ERROR_SERVICE_ALREADY_RUNNING {
                        return Ok(());
                    }
                    return Err(map_win32_service_err(
                        &format!("StartServiceW('{service_name}') failed"),
                        code,
                    ));
                }
            }

            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                let st = query_status(&svc, service_name)?;
                if st.dwCurrentState == SERVICE_RUNNING {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(200));
            }

            Err(WinOpsError::Service(format!(
                "timed out waiting for service '{service_name}' to start"
            )))
        }
    }

    fn key_exists(hive: RegHive, path: &str) -> bool {
        root_key(hive)
            .open_subkey_with_flags(path, KEY_READ)
            .is_ok()
    }

    fn has_non_empty_pending_file_renames() -> bool {
        let Ok(subkey) = root_key(RegHive::Hklm).open_subkey_with_flags(
            r"SYSTEM\CurrentControlSet\Control\Session Manager",
            KEY_READ,
        ) else {
            return false;
        };

        match subkey.get_value::<Vec<String>, _>("PendingFileRenameOperations") {
            Ok(entries) => entries.iter().any(|item| !item.trim().is_empty()),
            Err(_) => false,
        }
    }

    fn sanitize_ps_single_quoted(input: &str) -> String {
        input
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .replace('\'', "''")
    }

    impl SystemInspector for RealSystemInspector {
        fn windows_build(&self) -> Result<u32, WinOpsError> {
            let subkey = root_key(RegHive::Hklm)
                .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", KEY_READ)
                .map_err(|err| map_reg_io_err("open CurrentVersion", err))?;

            let raw: String = subkey
                .get_value("CurrentBuildNumber")
                .or_else(|_| subkey.get_value("CurrentBuild"))
                .map_err(|err| map_reg_io_err("read CurrentBuildNumber", err))?;

            raw.trim().parse::<u32>().map_err(|err| {
                WinOpsError::Other(format!("invalid Windows build number '{raw}': {err}"))
            })
        }

        fn is_elevated(&self) -> Result<bool, WinOpsError> {
            let mut raw_sid: PSID = ptr::null_mut();
            // SAFETY: Allocates the well-known BUILTIN\Administrators SID.
            let alloc_ok = unsafe {
                AllocateAndInitializeSid(
                    &SECURITY_NT_AUTHORITY,
                    2,
                    SECURITY_BUILTIN_DOMAIN_RID,
                    DOMAIN_ALIAS_RID_ADMINS,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    &mut raw_sid,
                )
            };
            if alloc_ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(WinOpsError::Other(format!(
                    "AllocateAndInitializeSid failed (Win32 error {code})"
                )));
            }
            let admin_sid = SidGuard(raw_sid);

            let mut is_member: BOOL = FALSE;
            // SAFETY: Checks effective token membership against the allocated SID; `SidGuard`
            // frees the SID on drop AFTER `GetLastError()` has been captured on error.
            let check_ok =
                unsafe { CheckTokenMembership(ptr::null_mut(), admin_sid.0, &mut is_member) };
            if check_ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(WinOpsError::Other(format!(
                    "CheckTokenMembership failed (Win32 error {code})"
                )));
            }

            Ok(is_member != FALSE)
        }

        fn free_disk_bytes(&self, path: &Path) -> Result<u64, WinOpsError> {
            let mut probe = path;
            while !probe.exists() {
                match probe.parent() {
                    Some(parent) if !parent.as_os_str().is_empty() => probe = parent,
                    _ => break,
                }
            }

            let wide = path_to_wide_null(probe);
            let mut free_available: u64 = 0;
            let mut total_bytes: u64 = 0;
            let mut total_free: u64 = 0;

            // SAFETY: `wide` is null-terminated UTF-16 and output pointers are valid.
            let ok = unsafe {
                GetDiskFreeSpaceExW(
                    wide.as_ptr(),
                    &mut free_available,
                    &mut total_bytes,
                    &mut total_free,
                )
            };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(WinOpsError::Other(format!(
                    "GetDiskFreeSpaceExW('{}') failed (Win32 error {code})",
                    probe.display()
                )));
            }

            Ok(free_available)
        }

        fn has_pending_reboot(&self) -> Result<PendingRebootStatus, WinOpsError> {
            let mut blocking_reasons = Vec::new();
            let mut warning_reasons = Vec::new();

            if key_exists(
                RegHive::Hklm,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending",
            ) {
                blocking_reasons.push("Component Based Servicing (CBS) RebootPending".to_owned());
            }

            if key_exists(
                RegHive::Hklm,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
            ) {
                blocking_reasons.push("Windows Update RebootRequired".to_owned());
            }

            if has_non_empty_pending_file_renames() {
                warning_reasons.push("Session Manager PendingFileRenameOperations".to_owned());
            }

            Ok(PendingRebootStatus::from_split(
                blocking_reasons,
                warning_reasons,
            ))
        }

        fn winget_available(&self) -> bool {
            WinGetProvider::new().is_available()
        }

        fn path_exists(&self, path: &Path) -> bool {
            path.exists()
        }

        fn create_restore_point(&self, description: &str) -> RestorePointOutcome {
            let safe_desc = sanitize_ps_single_quoted(description);
            let script = format!(
                "Checkpoint-Computer -Description '{safe_desc}' -RestorePointType MODIFY_SETTINGS -ErrorAction Stop"
            );

            match Command::new("powershell.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    &script,
                ])
                .output()
            {
                Ok(out) if out.status.success() => RestorePointOutcome::Created {
                    description: description.to_owned(),
                },
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    let detail = if !stderr.is_empty() {
                        stderr
                    } else if !stdout.is_empty() {
                        stdout
                    } else {
                        format!("exit code {:?}", out.status.code())
                    };
                    RestorePointOutcome::SkippedBestEffort { reason: detail }
                }
                Err(err) => RestorePointOutcome::SkippedBestEffort {
                    reason: format!("failed to invoke Checkpoint-Computer: {err}"),
                },
            }
        }

        fn open_default_apps_settings(&self) -> Result<(), WinOpsError> {
            let op = to_wide_null("open");
            let target = to_wide_null("ms-settings:defaultapps");

            // SAFETY: Null-terminated UTF-16 strings passed to `ShellExecuteW`.
            let result = unsafe {
                ShellExecuteW(
                    ptr::null_mut(),
                    op.as_ptr(),
                    target.as_ptr(),
                    ptr::null(),
                    ptr::null(),
                    SW_SHOWNORMAL,
                )
            };

            if (result as isize) <= 32 {
                return Err(WinOpsError::Other(format!(
                    "ShellExecuteW('ms-settings:defaultapps') failed (code {})",
                    result as isize
                )));
            }
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod non_windows_stub {
    use std::path::Path;

    use super::{RealRegistryOps, RealServiceOps, RealSystemInspector};
    use crate::traits::{
        PendingRebootStatus, RegValue, RegistryKeySpec, RegistryOps, RestorePointOutcome,
        ServiceOps, ServiceStartType, ServiceState, SystemInspector, WinOpsError,
    };

    impl RegistryOps for RealRegistryOps {
        fn read_value(&self, _key: &RegistryKeySpec) -> Result<Option<RegValue>, WinOpsError> {
            Err(WinOpsError::Other(
                "RealRegistryOps is only supported on Windows".to_owned(),
            ))
        }

        fn write_value(
            &self,
            _key: &RegistryKeySpec,
            _value: &RegValue,
        ) -> Result<(), WinOpsError> {
            Err(WinOpsError::Other(
                "RealRegistryOps is only supported on Windows".to_owned(),
            ))
        }

        fn delete_value(&self, _key: &RegistryKeySpec) -> Result<(), WinOpsError> {
            Err(WinOpsError::Other(
                "RealRegistryOps is only supported on Windows".to_owned(),
            ))
        }
    }

    impl ServiceOps for RealServiceOps {
        fn query_service(&self, _service_name: &str) -> Result<ServiceState, WinOpsError> {
            Err(WinOpsError::Other(
                "RealServiceOps is only supported on Windows".to_owned(),
            ))
        }

        fn set_start_type(
            &self,
            _service_name: &str,
            _start_type: ServiceStartType,
        ) -> Result<(), WinOpsError> {
            Err(WinOpsError::Other(
                "RealServiceOps is only supported on Windows".to_owned(),
            ))
        }

        fn stop_service(&self, _service_name: &str) -> Result<(), WinOpsError> {
            Err(WinOpsError::Other(
                "RealServiceOps is only supported on Windows".to_owned(),
            ))
        }

        fn start_service(&self, _service_name: &str) -> Result<(), WinOpsError> {
            Err(WinOpsError::Other(
                "RealServiceOps is only supported on Windows".to_owned(),
            ))
        }
    }

    impl SystemInspector for RealSystemInspector {
        fn windows_build(&self) -> Result<u32, WinOpsError> {
            Err(WinOpsError::Other(
                "RealSystemInspector is only supported on Windows".to_owned(),
            ))
        }

        fn is_elevated(&self) -> Result<bool, WinOpsError> {
            Ok(false)
        }

        fn free_disk_bytes(&self, _path: &Path) -> Result<u64, WinOpsError> {
            Err(WinOpsError::Other(
                "RealSystemInspector is only supported on Windows".to_owned(),
            ))
        }

        fn has_pending_reboot(&self) -> Result<PendingRebootStatus, WinOpsError> {
            Ok(PendingRebootStatus::none())
        }

        fn winget_available(&self) -> bool {
            false
        }

        fn path_exists(&self, path: &Path) -> bool {
            path.exists()
        }

        fn create_restore_point(&self, _description: &str) -> RestorePointOutcome {
            RestorePointOutcome::SkippedBestEffort {
                reason: "not running on Windows".to_owned(),
            }
        }

        fn open_default_apps_settings(&self) -> Result<(), WinOpsError> {
            Err(WinOpsError::Other(
                "RealSystemInspector is only supported on Windows".to_owned(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use tempfile::tempdir;

    #[test]
    fn validate_download_url_allows_only_https_github_hosts() {
        assert!(
            validate_download_url(
                "https://github.com/GyulyVGC/sniffnet/releases/download/v1.3.2/sniffnet.zip"
            )
            .is_ok()
        );
        assert!(
            validate_download_url(
                "https://release-assets.githubusercontent.com/github-production-release-asset/123"
            )
            .is_ok()
        );

        assert!(matches!(
            validate_download_url("http://github.com/org/repo/releases/download/v1/a.zip"),
            Err(WinOpsError::DownloadRejected { .. })
        ));
        assert!(matches!(
            validate_download_url("https://example.com/a.zip"),
            Err(WinOpsError::DownloadRejected { .. })
        ));
        assert!(matches!(
            validate_download_url("https://notgithub.com/a.zip"),
            Err(WinOpsError::DownloadRejected { .. })
        ));
    }

    #[test]
    fn stream_and_verify_checks_sha256_and_cleans_part_on_error() {
        let dir = tempdir().unwrap();
        let dest = dir.path().join("asset.zip");
        let payload = b"verified portable binary content";
        let good_sha = hex::encode(Sha256::digest(payload));

        let downloaded = stream_and_verify(
            Cursor::new(payload),
            "https://github.com/example/repo/releases/download/v1/asset.zip",
            &dest,
            &good_sha,
            1024,
        )
        .unwrap();

        assert_eq!(downloaded.path, dest);
        assert_eq!(downloaded.sha256, good_sha);
        assert_eq!(downloaded.size_bytes, payload.len() as u64);
        assert!(dest.is_file());
        assert!(!part_path_for(&dest).exists());

        // Mismatch deletes .part and fails.
        let bad_dest = dir.path().join("bad.zip");
        let bad_sha = "0".repeat(64);
        let err = stream_and_verify(
            Cursor::new(payload),
            "https://github.com/example/repo/releases/download/v1/bad.zip",
            &bad_dest,
            &bad_sha,
            1024,
        )
        .unwrap_err();
        assert!(matches!(err, WinOpsError::Sha256Mismatch { .. }));
        assert!(!bad_dest.exists());
        assert!(!part_path_for(&bad_dest).exists());

        // Overflow deletes .part and fails with DownloadTooLarge.
        let large_dest = dir.path().join("large.zip");
        let err = stream_and_verify(
            Cursor::new(payload),
            "https://github.com/example/repo/releases/download/v1/large.zip",
            &large_dest,
            &good_sha,
            8,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            WinOpsError::DownloadTooLarge { max_bytes: 8, .. }
        ));
        assert!(!large_dest.exists());
        assert!(!part_path_for(&large_dest).exists());
    }

    #[test]
    fn ensure_quoted_run_command_quotes_unquoted_paths_with_spaces() {
        let quoted =
            ensure_quoted_run_command(r"C:\Users\Jane Doe\AppData\Local\WinDust\apps\app\app.exe")
                .unwrap();
        assert_eq!(
            quoted,
            r#""C:\Users\Jane Doe\AppData\Local\WinDust\apps\app\app.exe""#
        );

        let already =
            ensure_quoted_run_command(r#""C:\Program Files\Everything\Everything.exe" -startup"#)
                .unwrap();
        assert_eq!(
            already,
            r#""C:\Program Files\Everything\Everything.exe" -startup"#
        );

        assert!(matches!(
            ensure_quoted_run_command(r#""C:\unclosed\app.exe"#),
            Err(WinOpsError::InvalidPath(_))
        ));
    }
}
