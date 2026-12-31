use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::redirect;
use sha2::{Digest, Sha256};

pub use crate::maintenance::RealMaintenanceRunner;
use crate::providers::{GitHubReleaseProvider, WinGetProvider};
use crate::traits::{
    AppxOps, AppxPackageState, AutostartOps, DnsConfig, DownloadedFile, Downloader,
    DriftGuardTrigger, MAX_DOWNLOAD_BYTES, MaintenanceRunner, OptionalFeatureOps,
    OptionalFeatureState, PackageProvider, RegHive, RegValue, RegistryKeySpec, RegistryOps,
    ScheduledTaskSpec, ServiceOps, SystemBackend, SystemInspector, TaskSchedulerOps, WinOpsError,
    format_command_line, is_allowed_download_url, is_windust_owned_task, quote_windows_path,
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

/// Real Windows 11 system inspector (build, edition, display version, elevation, disk space, pending reboot, restore point, settings).
#[derive(Debug, Default, Clone, Copy)]
pub struct RealSystemInspector;

impl RealSystemInspector {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// Decodes raw stdout bytes from `schtasks.exe /Query /TN <path> /XML`.
///
/// Supports:
/// - UTF-16 LE with BOM (`0xFF 0xFE`)
/// - UTF-16 BE with BOM (`0xFE 0xFF`)
/// - UTF-16 LE without BOM (heuristic on NUL bytes / `<` `\0`)
/// - UTF-8 with BOM (`0xEF 0xBB 0xBF`) and without BOM
pub fn decode_schtasks_xml_bytes(bytes: &[u8]) -> Result<String, WinOpsError> {
    if bytes.is_empty() {
        return Err(WinOpsError::ScheduledTask(
            "empty XML output from schtasks".to_owned(),
        ));
    }

    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16_le(rest);
    }

    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16_be(rest);
    }

    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let s = std::str::from_utf8(rest).map_err(|err| {
            WinOpsError::ScheduledTask(format!("invalid UTF-8 task XML after BOM: {err}"))
        })?;
        return Ok(s.trim_end_matches('\0').to_owned());
    }

    // Heuristic for UTF-16 LE without BOM: even length and `<` + `\0` or dominant odd-position NULs.
    if bytes.len() >= 2 && bytes.len() % 2 == 0 {
        let has_utf16_le_lt = bytes.starts_with(&[b'<', 0])
            || bytes.chunks_exact(2).take(64).any(|pair| pair == [b'<', 0]);
        let sample = &bytes[..bytes.len().min(128)];
        let odd_nuls = sample
            .iter()
            .skip(1)
            .step_by(2)
            .filter(|&&b| b == 0)
            .count();
        let even_nuls = sample.iter().step_by(2).filter(|&&b| b == 0).count();

        if has_utf16_le_lt || (odd_nuls > 0 && odd_nuls > even_nuls) {
            return decode_utf16_le(bytes);
        }
    }

    let s = std::str::from_utf8(bytes)
        .map_err(|err| WinOpsError::ScheduledTask(format!("invalid UTF-8 task XML: {err}")))?;
    Ok(s.trim_end_matches('\0').to_owned())
}

fn decode_utf16_le(bytes: &[u8]) -> Result<String, WinOpsError> {
    if bytes.len() % 2 != 0 {
        return Err(WinOpsError::ScheduledTask(
            "truncated UTF-16 LE task XML (odd byte length)".to_owned(),
        ));
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let decoded = String::from_utf16(&units)
        .map_err(|err| WinOpsError::ScheduledTask(format!("invalid UTF-16 LE task XML: {err}")))?;
    Ok(decoded.trim_end_matches('\0').to_owned())
}

fn decode_utf16_be(bytes: &[u8]) -> Result<String, WinOpsError> {
    if bytes.len() % 2 != 0 {
        return Err(WinOpsError::ScheduledTask(
            "truncated UTF-16 BE task XML (odd byte length)".to_owned(),
        ));
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    let decoded = String::from_utf16(&units)
        .map_err(|err| WinOpsError::ScheduledTask(format!("invalid UTF-16 BE task XML: {err}")))?;
    Ok(decoded.trim_end_matches('\0').to_owned())
}

fn extract_xml_tag_inner<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let lower = xml.to_ascii_lowercase();
    let open_pattern = format!("<{}", tag.to_ascii_lowercase());
    let close_pattern = format!("</{}>", tag.to_ascii_lowercase());

    let mut search_from = 0;
    while let Some(rel_start) = lower[search_from..].find(&open_pattern) {
        let tag_start = search_from + rel_start;
        let after_name = tag_start + open_pattern.len();
        let next_byte = lower.as_bytes().get(after_name).copied();
        if matches!(next_byte, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            let gt_rel = lower[after_name..].find('>')?;
            let gt_idx = after_name + gt_rel;
            // Self-closing tag like `<Settings />` has empty inner body.
            if xml[..gt_idx].trim_end().ends_with('/') {
                return Some("");
            }
            let content_start = gt_idx + 1;
            let close_rel = lower[content_start..].find(&close_pattern)?;
            let content_end = content_start + close_rel;
            return Some(&xml[content_start..content_end]);
        }
        search_from = after_name;
    }
    None
}

/// Parses whether a Windows Scheduled Task is enabled from its Task Scheduler XML.
///
/// Per the Microsoft Task Scheduler XML schema, `<Enabled>` inside `<Settings>` defaults
/// to `true` when omitted. Trigger-level `<Enabled>` elements inside `<Triggers>` are
/// intentionally ignored so a disabled trigger does not misclassify the task itself.
#[must_use]
pub fn parse_task_enabled_from_xml(xml: &str) -> bool {
    let Some(settings_inner) = extract_xml_tag_inner(xml, "Settings") else {
        return true;
    };
    let Some(enabled_inner) = extract_xml_tag_inner(settings_inner, "Enabled") else {
        return true;
    };
    !enabled_inner.trim().eq_ignore_ascii_case("false")
}

fn xml_escape_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn format_xml_arguments(args: &[String]) -> Result<String, WinOpsError> {
    let mut parts = Vec::with_capacity(args.len());
    for arg in args {
        if arg.contains('\0') || arg.contains('\r') || arg.contains('\n') {
            return Err(WinOpsError::InvalidPath(format!(
                "scheduled task argument contains forbidden control characters: {arg}"
            )));
        }
        if arg.contains(' ') && !(arg.starts_with('"') && arg.ends_with('"')) {
            if arg.contains('"') {
                return Err(WinOpsError::InvalidPath(format!(
                    "scheduled task argument contains unescaped quote: {arg}"
                )));
            }
            parts.push(format!("\"{arg}\""));
        } else {
            parts.push(arg.clone());
        }
    }
    Ok(parts.join(" "))
}

/// Generates clean Windows Task Scheduler XML (`version="1.2"`, UTF-16 declaration) for a
/// WinDust-owned task under `\WinDust\`.
///
/// Enforces `is_windust_owned_task`, quotes the executable path via `quote_windows_path`,
/// and configures `DriftGuardTrigger::{Logon, WindowsUpdate, Both}` where `WindowsUpdate`
/// subscribes to `Microsoft-Windows-WindowsUpdateClient/Operational` EventID `19`.
pub fn render_windust_task_xml(spec: &ScheduledTaskSpec) -> Result<String, WinOpsError> {
    if !is_windust_owned_task(&spec.task_path) {
        return Err(WinOpsError::TaskNamespaceViolation(spec.task_path.clone()));
    }

    let quoted_exe = quote_windows_path(&spec.executable)?;
    let escaped_cmd = xml_escape_text(&quoted_exe);
    let formatted_args = format_xml_arguments(&spec.args)?;
    let args_xml = if formatted_args.is_empty() {
        String::new()
    } else {
        format!(
            "\n      <Arguments>{}</Arguments>",
            xml_escape_text(&formatted_args)
        )
    };

    let logon_trigger = "    <LogonTrigger>\n      <Enabled>true</Enabled>\n    </LogonTrigger>";
    let wu_event_trigger = "    <EventTrigger>\n      <Enabled>true</Enabled>\n      <Subscription>&lt;QueryList&gt;&lt;Query Id=\"0\" Path=\"Microsoft-Windows-WindowsUpdateClient/Operational\"&gt;&lt;Select Path=\"Microsoft-Windows-WindowsUpdateClient/Operational\"&gt;*[System[Provider[@Name='Microsoft-Windows-WindowsUpdateClient'] and EventID=19]]&lt;/Select&gt;&lt;/Query&gt;&lt;/QueryList&gt;</Subscription>\n    </EventTrigger>";

    let triggers = match spec.trigger {
        DriftGuardTrigger::Logon => logon_trigger.to_owned(),
        DriftGuardTrigger::WindowsUpdate => wu_event_trigger.to_owned(),
        DriftGuardTrigger::Both => format!("{logon_trigger}\n{wu_event_trigger}"),
    };

    let run_level = if spec.run_elevated {
        "HighestAvailable"
    } else {
        "LeastPrivilege"
    };

    let escaped_uri = xml_escape_text(&spec.task_path);

    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
  <RegistrationInfo>\r\n\
    <Author>WinDust</Author>\r\n\
    <Description>WinDust optional Drift Guard diagnostic task</Description>\r\n\
    <URI>{escaped_uri}</URI>\r\n\
  </RegistrationInfo>\r\n\
  <Triggers>\r\n\
{triggers}\r\n\
  </Triggers>\r\n\
  <Principals>\r\n\
    <Principal id=\"Author\">\r\n\
      <LogonType>InteractiveToken</LogonType>\r\n\
      <RunLevel>{run_level}</RunLevel>\r\n\
    </Principal>\r\n\
  </Principals>\r\n\
  <Settings>\r\n\
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
    <AllowHardTerminate>true</AllowHardTerminate>\r\n\
    <StartWhenAvailable>true</StartWhenAvailable>\r\n\
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\r\n\
    <Enabled>true</Enabled>\r\n\
    <Hidden>false</Hidden>\r\n\
    <ExecutionTimeLimit>PT10M</ExecutionTimeLimit>\r\n\
  </Settings>\r\n\
  <Actions Context=\"Author\">\r\n\
    <Exec>\r\n\
      <Command>{escaped_cmd}</Command>{args_xml}\r\n\
    </Exec>\r\n\
  </Actions>\r\n\
</Task>\r\n"
    ))
}

/// Parses structured `<user>|<provisioned>|<full_name>` output produced by `RealAppxOps::query_appx`.
#[must_use]
pub fn parse_appx_query_output(stdout: &str) -> AppxPackageState {
    for line in stdout.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(3, '|');
        let Some(u) = parts.next() else {
            continue;
        };
        let Some(p) = parts.next() else {
            continue;
        };
        let full = parts.next().unwrap_or_default().trim();
        if (u == "0" || u == "1") && (p == "0" || p == "1") {
            return AppxPackageState {
                installed_for_user: u == "1",
                provisioned: p == "1",
                package_full_name: if full.is_empty() {
                    None
                } else {
                    Some(full.to_owned())
                },
            };
        }
    }
    AppxPackageState::absent()
}

/// Parses the feature state line emitted by `dism.exe /Online /Get-FeatureInfo /FeatureName:<name> /English`.
#[must_use]
pub fn parse_dism_feature_state(stdout: &str) -> OptionalFeatureState {
    for line in stdout.lines() {
        let trimmed = line.trim();
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key_lower = key.trim().to_ascii_lowercase();
        if key_lower != "state" && key_lower != "estado" {
            continue;
        }
        let val_lower = value.trim().to_ascii_lowercase();
        if val_lower.contains("enable pending") || val_lower.contains("habilitaci") {
            return OptionalFeatureState::EnablePending;
        }
        if val_lower.contains("disable pending") || val_lower.contains("deshabilitaci") {
            return OptionalFeatureState::DisablePending;
        }
        if val_lower.starts_with("disabled") || val_lower.starts_with("deshabilitado") {
            return OptionalFeatureState::Disabled;
        }
        if val_lower.starts_with("enabled") || val_lower.starts_with("habilitado") {
            return OptionalFeatureState::Enabled;
        }
    }
    OptionalFeatureState::NotAvailable
}

/// Validates that `guid` is a canonical 36-character hex-and-hyphens GUID
/// (`8-4-4-4-12`, e.g. `381b4222-f694-41f0-9685-ff5bb260df2e`), rejecting
/// whitespace padding, braces, control characters, or injection payloads.
///
/// Returns the canonical lowercase GUID string.
pub fn validate_power_scheme_guid(guid: &str) -> Result<String, WinOpsError> {
    if is_guid_bytes(guid.as_bytes()) {
        Ok(guid.to_ascii_lowercase())
    } else {
        Err(WinOpsError::Power(format!(
            "invalid power scheme GUID '{guid}': expected 36-char 8-4-4-4-12 hex GUID"
        )))
    }
}

fn is_guid_bytes(bytes: &[u8]) -> bool {
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Locale-independent parser for `powercfg /getactivescheme` and `powercfg /duplicatescheme`.
///
/// Extracts the first canonical `8-4-4-4-12` hexadecimal GUID bounded by non-hex characters
/// and normalizes it to lowercase, working identically across English, Spanish, German, and
/// any other Windows UI locale.
pub fn parse_powercfg_active_scheme_guid(output: &str) -> Result<String, WinOpsError> {
    let bytes = output.as_bytes();
    if bytes.len() >= 36 {
        for start in 0..=bytes.len() - 36 {
            let left_ok = start == 0 || !bytes[start - 1].is_ascii_hexdigit();
            let right_ok = start + 36 == bytes.len() || !bytes[start + 36].is_ascii_hexdigit();
            if left_ok && right_ok && is_guid_bytes(&bytes[start..start + 36]) {
                let guid = std::str::from_utf8(&bytes[start..start + 36])
                    .expect("ASCII GUID bytes are valid UTF-8");
                return Ok(guid.to_ascii_lowercase());
            }
        }
    }
    Err(WinOpsError::Power(format!(
        "could not extract power scheme GUID from powercfg output: '{}'",
        output.trim()
    )))
}

/// Interprets Win32 `SYSTEM_POWER_STATUS::BatteryFlag`.
///
/// Returns `true` when the device has a system battery (`BatteryFlag != 128` "No system battery"
/// and `BatteryFlag != 255` "Unknown status").
#[must_use]
pub const fn battery_flag_indicates_battery(battery_flag: u8) -> bool {
    battery_flag != 128 && battery_flag != 255
}

/// Validates a Windows network interface alias against empty values, control characters,
/// and shell/`netsh` injection metacharacters.
pub fn validate_interface_name(interface: &str) -> Result<String, WinOpsError> {
    let trimmed = interface.trim();
    if trimmed.is_empty() {
        return Err(WinOpsError::Dns(
            "network interface name cannot be empty".to_owned(),
        ));
    }
    if trimmed.len() > 256 {
        return Err(WinOpsError::Dns(format!(
            "network interface name exceeds 256 bytes: '{trimmed}'"
        )));
    }
    if trimmed.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '"' | '\'' | '`' | ';' | '|' | '&' | '<' | '>' | '$' | '\\' | '%' | '='
            )
    }) {
        return Err(WinOpsError::Dns(format!(
            "network interface name contains forbidden characters: '{interface}'"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Validates a canonical IPv4 DNS server address string.
pub fn validate_ipv4_address(addr: &str) -> Result<String, WinOpsError> {
    let trimmed = addr.trim();
    let parsed: std::net::Ipv4Addr = trimmed
        .parse()
        .map_err(|_| WinOpsError::Dns(format!("invalid IPv4 DNS server address '{addr}'")))?;
    Ok(parsed.to_string())
}

/// Parses structured `<interface>|<dhcp|static>|<servers>` output emitted by
/// `RealDnsOps::query_active_dns`.
///
/// - When mode is `dhcp`, returns [`DnsConfig::dhcp`] with an empty `servers` list.
/// - When mode is `static`, parses and validates 1 or more comma/semicolon/whitespace-separated
///   IPv4 server addresses in order and returns [`DnsConfig::static_servers`].
/// - Strictly validates the interface name against control and injection characters.
pub fn parse_dns_query_output(output: &str) -> Result<DnsConfig, WinOpsError> {
    for line in output.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(3, '|');
        let Some(raw_iface) = parts.next() else {
            continue;
        };
        let Some(raw_mode) = parts.next() else {
            continue;
        };
        let raw_servers = parts.next().unwrap_or_default().trim();

        let iface = validate_interface_name(raw_iface)?;
        match raw_mode.trim().to_ascii_lowercase().as_str() {
            "dhcp" => return Ok(DnsConfig::dhcp(iface)),
            "static" => {
                let mut servers = Vec::new();
                for token in raw_servers.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
                {
                    let t = token.trim();
                    if t.is_empty() {
                        continue;
                    }
                    servers.push(validate_ipv4_address(t)?);
                }
                if servers.is_empty() {
                    return Err(WinOpsError::Dns(format!(
                        "static DNS output for interface '{iface}' contained no valid IPv4 servers"
                    )));
                }
                return Ok(DnsConfig::static_servers(iface, servers));
            }
            other => {
                return Err(WinOpsError::Dns(format!(
                    "unrecognized DNS mode '{other}' for interface '{iface}'"
                )));
            }
        }
    }

    Err(WinOpsError::Dns(format!(
        "could not parse active DNS configuration from output: '{}'",
        output.trim()
    )))
}

/// Real Windows Task Scheduler operations (`schtasks.exe` with `CREATE_NO_WINDOW`).
#[derive(Debug, Default, Clone, Copy)]
pub struct RealTaskSchedulerOps;

/// Real Windows Tier 1 Appx operations (PowerShell + `winget --source msstore`, `CREATE_NO_WINDOW`).
#[derive(Debug, Default, Clone, Copy)]
pub struct RealAppxOps;

/// Real Windows Tier 1 Optional Feature operations (`dism.exe /Online /NoRestart`, `CREATE_NO_WINDOW`).
#[derive(Debug, Default, Clone, Copy)]
pub struct RealOptionalFeatureOps;

/// Real Windows Power Scheme and battery inspection operations (`powercfg` + `GetSystemPowerStatus`).
#[derive(Debug, Default, Clone, Copy)]
pub struct RealPowerOps;

/// Real Windows network interface DNS operations (`netsh` / PowerShell, `CREATE_NO_WINDOW`).
#[derive(Debug, Default, Clone, Copy)]
pub struct RealDnsOps;

/// Real filesystem backup/restore implementation for reversible app configuration presets.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealFileBackupOps;

impl crate::traits::FileBackupOps for RealFileBackupOps {
    fn file_exists(&self, path: &Path) -> Result<bool, WinOpsError> {
        Ok(path.is_file())
    }

    fn read_file_bytes(&self, path: &Path) -> Result<Option<Vec<u8>>, WinOpsError> {
        if !path.is_file() {
            return Ok(None);
        }
        fs::read(path).map(Some).map_err(|err| {
            WinOpsError::FileBackup(format!("failed to read '{}': {err}", path.display()))
        })
    }

    fn backup_file(
        &self,
        target_path: &Path,
        backup_path: &Path,
    ) -> Result<crate::traits::FileBackupOutcome, WinOpsError> {
        if !target_path.is_file() {
            return Ok(crate::traits::FileBackupOutcome {
                existed_before: false,
                backup_path: None,
            });
        }
        if let Some(parent) = backup_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| {
                WinOpsError::FileBackup(format!(
                    "failed to create backup directory '{}': {err}",
                    parent.display()
                ))
            })?;
        }
        fs::copy(target_path, backup_path).map_err(|err| {
            WinOpsError::FileBackup(format!(
                "failed to back up '{}' to '{}': {err}",
                target_path.display(),
                backup_path.display()
            ))
        })?;
        Ok(crate::traits::FileBackupOutcome {
            existed_before: true,
            backup_path: Some(backup_path.to_path_buf()),
        })
    }

    fn write_file_bytes(&self, target_path: &Path, contents: &[u8]) -> Result<(), WinOpsError> {
        if let Some(parent) = target_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| {
                WinOpsError::FileBackup(format!(
                    "failed to create parent directory '{}': {err}",
                    parent.display()
                ))
            })?;
        }
        let tmp_path = part_path_for(target_path);
        let write_res: Result<(), WinOpsError> = (|| {
            let mut file = File::create(&tmp_path).map_err(|err| {
                WinOpsError::FileBackup(format!(
                    "failed to create temp file '{}': {err}",
                    tmp_path.display()
                ))
            })?;
            file.write_all(contents).map_err(|err| {
                WinOpsError::FileBackup(format!(
                    "failed to write temp file '{}': {err}",
                    tmp_path.display()
                ))
            })?;
            file.sync_all().map_err(|err| {
                WinOpsError::FileBackup(format!(
                    "failed to flush temp file '{}': {err}",
                    tmp_path.display()
                ))
            })?;
            Ok(())
        })();
        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        fs::rename(&tmp_path, target_path).map_err(|err| {
            let _ = fs::remove_file(&tmp_path);
            WinOpsError::FileBackup(format!(
                "failed to commit '{}': {err}",
                target_path.display()
            ))
        })
    }

    fn restore_file(
        &self,
        target_path: &Path,
        backup_path: Option<&Path>,
        existed_before: bool,
    ) -> Result<(), WinOpsError> {
        if existed_before {
            let src = backup_path.ok_or_else(|| {
                WinOpsError::FileBackup(format!(
                    "missing backup_path for preexisting file '{}'",
                    target_path.display()
                ))
            })?;
            let bytes = fs::read(src).map_err(|err| {
                WinOpsError::FileBackup(format!("failed to read backup '{}': {err}", src.display()))
            })?;
            self.write_file_bytes(target_path, &bytes)
        } else if target_path.exists() {
            fs::remove_file(target_path).map_err(|err| {
                WinOpsError::FileBackup(format!(
                    "failed to remove created preset file '{}': {err}",
                    target_path.display()
                ))
            })
        } else {
            Ok(())
        }
    }
}

/// Production Windows 11 `SystemBackend` combining real OS operations and package providers.
#[derive(Debug)]
pub struct RealSystemBackend {
    registry: RealRegistryOps,
    services: RealServiceOps,
    autostart: RealAutostartOps,
    tasks: RealTaskSchedulerOps,
    appx: RealAppxOps,
    optional_features: RealOptionalFeatureOps,
    maintenance: RealMaintenanceRunner,
    power: RealPowerOps,
    dns: RealDnsOps,
    file_backup: RealFileBackupOps,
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
            tasks: RealTaskSchedulerOps,
            appx: RealAppxOps,
            optional_features: RealOptionalFeatureOps,
            maintenance: RealMaintenanceRunner,
            power: RealPowerOps,
            dns: RealDnsOps,
            file_backup: RealFileBackupOps,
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

    fn tasks(&self) -> &dyn TaskSchedulerOps {
        &self.tasks
    }

    fn appx(&self) -> &dyn AppxOps {
        &self.appx
    }

    fn optional_features(&self) -> &dyn OptionalFeatureOps {
        &self.optional_features
    }

    fn maintenance(&self) -> &dyn MaintenanceRunner {
        &self.maintenance
    }

    fn power(&self) -> &dyn crate::traits::PowerOps {
        &self.power
    }

    fn dns(&self) -> &dyn crate::traits::DnsOps {
        &self.dns
    }

    fn file_backup(&self) -> &dyn crate::traits::FileBackupOps {
        &self.file_backup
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
        ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE, FALSE, GetLastError,
    };
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, CheckTokenMembership, FreeSid, PSID, SECURITY_NT_AUTHORITY,
    };
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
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

    use super::{
        RealAppxOps, RealDnsOps, RealOptionalFeatureOps, RealPowerOps, RealRegistryOps,
        RealServiceOps, RealSystemInspector, RealTaskSchedulerOps, battery_flag_indicates_battery,
        decode_schtasks_xml_bytes, parse_appx_query_output, parse_dism_feature_state,
        parse_dns_query_output, parse_powercfg_active_scheme_guid, parse_task_enabled_from_xml,
        render_windust_task_xml, validate_interface_name, validate_ipv4_address,
        validate_power_scheme_guid,
    };
    use crate::providers::{WinGetProvider, is_winget_already_installed_exit};
    use crate::traits::{
        AppxOps, AppxPackageState, DnsConfig, DnsOps, DnsPreset, OptionalFeatureOps,
        OptionalFeatureOutcome, OptionalFeatureState, POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID,
        PackageProvider, PendingRebootStatus, PowerOps, RegHive, RegValue, RegistryKeySpec,
        RegistryOps, RestorePointOutcome, ScheduledTaskSpec, ServiceOps, ServiceStartType,
        ServiceState, SystemInspector, TaskSchedulerOps, TaskState, WinOpsError, WindowsEdition,
        is_windust_owned_task,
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
                Ok(()) => {}
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(map_reg_io_err(
                        &format!("delete {:?}\\{}\\{}", key.hive, key.path, key.name),
                        err,
                    ));
                }
            }

            // For HKCU CLSID InprocServer32 `(Default)` overrides (e.g. classic context menu),
            // leaving an empty `InprocServer32` subkey behind still overrides HKLM COM lookup.
            // Clean up empty subkey + empty CLSID parent when no values or child keys remain.
            if key.hive == RegHive::Hkcu && key.name.is_empty() {
                drop(subkey);
                cleanup_empty_clsid_inproc_override(&root, &key.path);
            }
            Ok(())
        }
    }

    fn cleanup_empty_clsid_inproc_override(root: &RegKey, path: &str) {
        let lower = path.to_ascii_lowercase();
        if !lower.starts_with(r"software\classes\clsid\{") || !lower.ends_with(r"\inprocserver32") {
            return;
        }
        if is_subkey_completely_empty(root, path) {
            let _ = root.delete_subkey(path);
            if let Some((parent, _)) = path.rsplit_once('\\')
                && is_subkey_completely_empty(root, parent)
            {
                let _ = root.delete_subkey(parent);
            }
        }
    }

    fn is_subkey_completely_empty(root: &RegKey, path: &str) -> bool {
        let Ok(key) = root.open_subkey_with_flags(path, KEY_READ) else {
            return false;
        };
        key.enum_keys().next().is_none() && key.enum_values().next().is_none()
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
            if code == ERROR_SERVICE_DOES_NOT_EXIST {
                return Err(WinOpsError::ServiceNotFound(service_name.to_owned()));
            }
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

        fn windows_display_version(&self) -> Result<String, WinOpsError> {
            let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
            let subkey = hklm
                .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", KEY_READ)
                .map_err(|err| {
                    WinOpsError::Registry(format!("failed to read CurrentVersion: {err}"))
                })?;
            let raw: String = subkey
                .get_value("DisplayVersion")
                .or_else(|_| subkey.get_value("ReleaseId"))
                .map_err(|err| {
                    WinOpsError::Registry(format!("failed to read DisplayVersion/ReleaseId: {err}"))
                })?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(WinOpsError::Registry(
                    "DisplayVersion registry value is empty".to_owned(),
                ));
            }
            Ok(trimmed.to_owned())
        }

        fn windows_edition(&self) -> Result<WindowsEdition, WinOpsError> {
            let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
            let subkey = hklm
                .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", KEY_READ)
                .map_err(|err| {
                    WinOpsError::Registry(format!("failed to read CurrentVersion: {err}"))
                })?;
            let raw: String = subkey
                .get_value("EditionID")
                .map_err(|err| WinOpsError::Registry(format!("failed to read EditionID: {err}")))?;
            Ok(WindowsEdition::from_edition_id(&raw))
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

    fn output_detail(output: &std::process::Output) -> String {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if !stderr.is_empty() {
            return stderr;
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !stdout.is_empty() {
            return stdout;
        }
        format!("exit code {:?}", output.status.code())
    }

    fn looks_like_access_denied(detail: &str, exit_code: Option<i32>) -> bool {
        if exit_code == Some(5) || exit_code == Some(740) {
            return true;
        }
        let lower = detail.to_ascii_lowercase();
        lower.contains("access is denied")
            || lower.contains("acceso denegado")
            || lower.contains("0x80070005")
            || lower.contains("elevated permissions")
            || lower.contains("requires elevation")
            || lower.contains("requiere elevaci")
            || lower.contains("run as administrator")
            || lower.contains("ejecutar como administrador")
            || lower.contains("erfordert erh")
    }

    fn validate_safe_identifier(value: &str, kind: &str) -> Result<String, WinOpsError> {
        let trimmed = value.trim();
        if trimmed.is_empty()
            || !trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(WinOpsError::InvalidPath(format!(
                "invalid {kind} identifier '{value}'"
            )));
        }
        Ok(trimmed.to_owned())
    }

    fn encode_utf16_le_with_bom(s: &str) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(2 + s.len() * 2);
        bytes.extend_from_slice(&[0xFF, 0xFE]);
        for unit in s.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    impl TaskSchedulerOps for RealTaskSchedulerOps {
        fn query_task(&self, task_path: &str) -> Result<TaskState, WinOpsError> {
            let output = Command::new("schtasks.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["/Query", "/TN", task_path, "/XML"])
                .output()
                .map_err(|err| {
                    WinOpsError::ScheduledTask(format!("failed to execute schtasks.exe: {err}"))
                })?;

            if output.status.success() {
                let xml = decode_schtasks_xml_bytes(&output.stdout)?;
                let enabled = parse_task_enabled_from_xml(&xml);
                return Ok(TaskState {
                    exists: true,
                    enabled,
                });
            }

            let detail = output_detail(&output);
            if looks_like_access_denied(&detail, output.status.code()) {
                return Err(WinOpsError::AccessDenied(format!(
                    "query scheduled task '{task_path}': {detail}"
                )));
            }

            // Missing task on this Windows 11 build MUST return NotPresent (never an error).
            Ok(TaskState::not_present())
        }

        fn set_task_enabled(&self, task_path: &str, enabled: bool) -> Result<(), WinOpsError> {
            let flag = if enabled { "/ENABLE" } else { "/DISABLE" };
            let output = Command::new("schtasks.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["/Change", "/TN", task_path, flag])
                .output()
                .map_err(|err| {
                    WinOpsError::ScheduledTask(format!("failed to execute schtasks.exe: {err}"))
                })?;

            if output.status.success() {
                return Ok(());
            }

            let detail = output_detail(&output);
            if looks_like_access_denied(&detail, output.status.code()) {
                return Err(WinOpsError::AccessDenied(format!(
                    "change scheduled task '{task_path}' ({flag}): {detail}"
                )));
            }

            Err(WinOpsError::ScheduledTask(format!(
                "schtasks /Change '{task_path}' ({flag}) failed: {detail}"
            )))
        }

        fn create_or_update_windust_task(
            &self,
            spec: &ScheduledTaskSpec,
        ) -> Result<(), WinOpsError> {
            if !is_windust_owned_task(&spec.task_path) {
                return Err(WinOpsError::TaskNamespaceViolation(spec.task_path.clone()));
            }

            let xml = render_windust_task_xml(spec)?;
            let xml_bytes = encode_utf16_le_with_bom(&xml);

            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let tmp_xml = std::env::temp_dir()
                .join(format!("windust-task-{}-{stamp}.xml", std::process::id()));
            std::fs::write(&tmp_xml, xml_bytes)?;

            let result = Command::new("schtasks.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["/Create", "/TN", &spec.task_path, "/XML"])
                .arg(&tmp_xml)
                .arg("/F")
                .output();

            let _ = std::fs::remove_file(&tmp_xml);

            let output = result.map_err(|err| {
                WinOpsError::ScheduledTask(format!("failed to execute schtasks.exe: {err}"))
            })?;

            if output.status.success() {
                return Ok(());
            }

            let detail = output_detail(&output);
            if looks_like_access_denied(&detail, output.status.code()) {
                return Err(WinOpsError::AccessDenied(format!(
                    "create scheduled task '{}': {detail}",
                    spec.task_path
                )));
            }

            Err(WinOpsError::ScheduledTask(format!(
                "schtasks /Create '{}' failed: {detail}",
                spec.task_path
            )))
        }

        fn delete_windust_task(&self, task_path: &str) -> Result<(), WinOpsError> {
            if !is_windust_owned_task(task_path) {
                return Err(WinOpsError::TaskNamespaceViolation(task_path.to_owned()));
            }

            let output = Command::new("schtasks.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["/Delete", "/TN", task_path, "/F"])
                .output()
                .map_err(|err| {
                    WinOpsError::ScheduledTask(format!("failed to execute schtasks.exe: {err}"))
                })?;

            if output.status.success() {
                return Ok(());
            }

            let detail = output_detail(&output);
            if looks_like_access_denied(&detail, output.status.code()) {
                return Err(WinOpsError::AccessDenied(format!(
                    "delete scheduled task '{task_path}': {detail}"
                )));
            }

            // Idempotent delete: if the WinDust task is already absent, succeed cleanly.
            let lower = detail.to_ascii_lowercase();
            if lower.contains("cannot find")
                || lower.contains("no puede encontrar")
                || lower.contains("does not exist")
                || lower.contains("no existe")
            {
                return Ok(());
            }

            Err(WinOpsError::ScheduledTask(format!(
                "schtasks /Delete '{task_path}' failed: {detail}"
            )))
        }
    }

    impl AppxOps for RealAppxOps {
        fn query_appx(&self, package_name: &str) -> Result<AppxPackageState, WinOpsError> {
            let safe_name = validate_safe_identifier(package_name, "Appx package")?;
            let script = format!(
                "$pkg = Get-AppxPackage -Name '{safe_name}' -ErrorAction SilentlyContinue | Select-Object -First 1; \
                 $prov = Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | Where-Object {{ $_.DisplayName -eq '{safe_name}' }} | Select-Object -First 1; \
                 $u = if ($null -ne $pkg) {{ '1' }} else {{ '0' }}; \
                 $p = if ($null -ne $prov) {{ '1' }} else {{ '0' }}; \
                 $f = if ($null -ne $pkg) {{ $pkg.PackageFullName }} else {{ '' }}; \
                 Write-Output \"$u|$p|$f\""
            );

            let output = Command::new("powershell.exe")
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
                .map_err(|err| {
                    WinOpsError::Appx(format!(
                        "failed to invoke powershell.exe for query_appx: {err}"
                    ))
                })?;

            if !output.status.success() {
                let detail = output_detail(&output);
                if looks_like_access_denied(&detail, output.status.code()) {
                    return Err(WinOpsError::AccessDenied(format!(
                        "query Appx '{safe_name}': {detail}"
                    )));
                }
                return Err(WinOpsError::Appx(format!(
                    "query Appx '{safe_name}' failed: {detail}"
                )));
            }

            let stdout = String::from_utf8_lossy(&output.stdout);
            Ok(parse_appx_query_output(&stdout))
        }

        fn remove_appx(
            &self,
            package_name: &str,
            remove_provisioned: bool,
        ) -> Result<(), WinOpsError> {
            let safe_name = validate_safe_identifier(package_name, "Appx package")?;
            let mut script = format!(
                "Get-AppxPackage -Name '{safe_name}' -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction Stop"
            );
            if remove_provisioned {
                script.push_str(&format!(
                    "; Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | Where-Object {{ $_.DisplayName -eq '{safe_name}' }} | Remove-AppxProvisionedPackage -Online -ErrorAction Stop | Out-Null"
                ));
            }

            let output = Command::new("powershell.exe")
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
                .map_err(|err| {
                    WinOpsError::Appx(format!(
                        "failed to invoke powershell.exe for remove_appx: {err}"
                    ))
                })?;

            if output.status.success() {
                return Ok(());
            }

            let detail = output_detail(&output);
            if looks_like_access_denied(&detail, output.status.code()) {
                return Err(WinOpsError::AccessDenied(format!(
                    "remove Appx '{safe_name}': {detail}"
                )));
            }

            Err(WinOpsError::Appx(format!(
                "remove Appx '{safe_name}' failed: {detail}"
            )))
        }

        fn restore_appx_online(&self, store_id: &str) -> Result<(), WinOpsError> {
            let safe_id = validate_safe_identifier(store_id, "Microsoft Store ID")?;
            let output = Command::new("winget")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "install",
                    "--id",
                    &safe_id,
                    "--source",
                    "msstore",
                    "--accept-package-agreements",
                    "--accept-source-agreements",
                ])
                .output()
                .map_err(|err| {
                    if err.kind() == ErrorKind::NotFound {
                        WinOpsError::ProviderUnavailable("winget".to_owned())
                    } else {
                        WinOpsError::Appx(format!(
                            "failed to invoke winget for msstore restore '{safe_id}': {err}"
                        ))
                    }
                })?;

            if output.status.success()
                || output
                    .status
                    .code()
                    .is_some_and(is_winget_already_installed_exit)
            {
                return Ok(());
            }

            let detail = output_detail(&output);
            Err(WinOpsError::Appx(format!(
                "online Microsoft Store restore for '{safe_id}' failed: {detail}"
            )))
        }
    }

    impl OptionalFeatureOps for RealOptionalFeatureOps {
        fn query_feature(&self, feature_name: &str) -> Result<OptionalFeatureState, WinOpsError> {
            let safe_name = validate_safe_identifier(feature_name, "Optional Feature")?;
            let feature_arg = format!("/FeatureName:{safe_name}");
            let output = Command::new("dism.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["/Online", "/Get-FeatureInfo", &feature_arg, "/English"])
                .output()
                .map_err(|err| {
                    WinOpsError::OptionalFeature(format!("failed to execute dism.exe: {err}"))
                })?;

            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                return Ok(parse_dism_feature_state(&stdout));
            }

            let detail = output_detail(&output);
            if looks_like_access_denied(&detail, output.status.code()) {
                return Err(WinOpsError::AccessDenied(format!(
                    "query optional feature '{safe_name}': {detail}"
                )));
            }

            // DISM 0x800f080c (-2146498548): Feature name is unknown / not available on this edition.
            if output.status.code() == Some(-2_146_498_548)
                || detail.to_ascii_lowercase().contains("feature name")
                || detail.to_ascii_lowercase().contains("unknown")
            {
                return Ok(OptionalFeatureState::NotAvailable);
            }

            Err(WinOpsError::OptionalFeature(format!(
                "dism /Get-FeatureInfo '{safe_name}' failed: {detail}"
            )))
        }

        fn set_feature_enabled(
            &self,
            feature_name: &str,
            enabled: bool,
        ) -> Result<OptionalFeatureOutcome, WinOpsError> {
            let safe_name = validate_safe_identifier(feature_name, "Optional Feature")?;
            let feature_arg = format!("/FeatureName:{safe_name}");
            let mut args = vec!["/Online"];
            if enabled {
                args.push("/Enable-Feature");
                args.push(&feature_arg);
                args.push("/All");
            } else {
                args.push("/Disable-Feature");
                args.push(&feature_arg);
            }
            args.push("/NoRestart");
            args.push("/English");

            let output = Command::new("dism.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args(&args)
                .output()
                .map_err(|err| {
                    WinOpsError::OptionalFeature(format!("failed to execute dism.exe: {err}"))
                })?;

            match output.status.code() {
                Some(0) => Ok(OptionalFeatureOutcome {
                    changed: true,
                    reboot_required: false,
                }),
                // ERROR_SUCCESS_REBOOT_REQUIRED (3010): feature applied cleanly and awaits reboot.
                Some(3010) => Ok(OptionalFeatureOutcome {
                    changed: true,
                    reboot_required: true,
                }),
                other => {
                    let detail = output_detail(&output);
                    if looks_like_access_denied(&detail, other) {
                        return Err(WinOpsError::AccessDenied(format!(
                            "set optional feature '{safe_name}' (enabled={enabled}): {detail}"
                        )));
                    }
                    Err(WinOpsError::OptionalFeature(format!(
                        "dism set optional feature '{safe_name}' (enabled={enabled}) failed (code {other:?}): {detail}"
                    )))
                }
            }
        }
    }

    impl PowerOps for RealPowerOps {
        fn active_power_scheme(&self) -> Result<String, WinOpsError> {
            let output = Command::new("powercfg.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["/getactivescheme"])
                .output()
                .map_err(|err| {
                    WinOpsError::Power(format!("failed to execute powercfg.exe: {err}"))
                })?;

            if !output.status.success() {
                let detail = output_detail(&output);
                if looks_like_access_denied(&detail, output.status.code()) {
                    return Err(WinOpsError::AccessDenied(format!(
                        "query active power scheme: {detail}"
                    )));
                }
                return Err(WinOpsError::Power(format!(
                    "powercfg /getactivescheme failed: {detail}"
                )));
            }

            let stdout = String::from_utf8_lossy(&output.stdout);
            parse_powercfg_active_scheme_guid(&stdout)
        }

        fn set_power_scheme(&self, guid: &str) -> Result<(), WinOpsError> {
            let canonical = validate_power_scheme_guid(guid)?;
            let output = Command::new("powercfg.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["/setactive", &canonical])
                .output()
                .map_err(|err| {
                    WinOpsError::Power(format!("failed to execute powercfg.exe: {err}"))
                })?;

            if output.status.success() {
                return Ok(());
            }

            let detail = output_detail(&output);
            if looks_like_access_denied(&detail, output.status.code()) {
                return Err(WinOpsError::AccessDenied(format!(
                    "set active power scheme '{canonical}': {detail}"
                )));
            }

            if canonical == POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID {
                let dup_output = Command::new("powercfg.exe")
                    .creation_flags(CREATE_NO_WINDOW)
                    .args(["/duplicatescheme", POWER_SCHEME_ULTIMATE_PERFORMANCE_GUID])
                    .output()
                    .map_err(|err| {
                        WinOpsError::Power(format!(
                            "failed to execute powercfg.exe /duplicatescheme: {err}"
                        ))
                    })?;

                if !dup_output.status.success() {
                    let dup_detail = output_detail(&dup_output);
                    if looks_like_access_denied(&dup_detail, dup_output.status.code()) {
                        return Err(WinOpsError::AccessDenied(format!(
                            "duplicate Ultimate Performance power scheme: {dup_detail}"
                        )));
                    }
                    return Err(WinOpsError::Power(format!(
                        "powercfg /setactive '{canonical}' failed ({detail}) and /duplicatescheme failed ({dup_detail})"
                    )));
                }

                let dup_stdout = String::from_utf8_lossy(&dup_output.stdout);
                let created_guid = parse_powercfg_active_scheme_guid(&dup_stdout)?;
                let retry_output = Command::new("powercfg.exe")
                    .creation_flags(CREATE_NO_WINDOW)
                    .args(["/setactive", &created_guid])
                    .output()
                    .map_err(|err| {
                        WinOpsError::Power(format!(
                            "failed to execute powercfg.exe /setactive for duplicated scheme: {err}"
                        ))
                    })?;

                if retry_output.status.success() {
                    return Ok(());
                }

                let retry_detail = output_detail(&retry_output);
                if looks_like_access_denied(&retry_detail, retry_output.status.code()) {
                    return Err(WinOpsError::AccessDenied(format!(
                        "activate duplicated Ultimate Performance scheme '{created_guid}': {retry_detail}"
                    )));
                }
                return Err(WinOpsError::Power(format!(
                    "powercfg /setactive '{created_guid}' (duplicated Ultimate Performance) failed: {retry_detail}"
                )));
            }

            Err(WinOpsError::Power(format!(
                "powercfg /setactive '{canonical}' failed: {detail}"
            )))
        }

        fn is_on_battery_device(&self) -> Result<bool, WinOpsError> {
            let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
            // SAFETY: `status` is valid writable memory for `GetSystemPowerStatus`.
            let ok = unsafe { GetSystemPowerStatus(&mut status) };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(WinOpsError::Power(format!(
                    "GetSystemPowerStatus failed (Win32 error {code})"
                )));
            }
            Ok(battery_flag_indicates_battery(status.BatteryFlag))
        }
    }

    fn run_netsh_dns(args: &[&str], context: &str) -> Result<(), WinOpsError> {
        let output = Command::new("netsh.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .args(args)
            .output()
            .map_err(|err| WinOpsError::Dns(format!("failed to execute netsh.exe: {err}")))?;

        if output.status.success() {
            return Ok(());
        }

        let detail = output_detail(&output);
        if looks_like_access_denied(&detail, output.status.code()) {
            return Err(WinOpsError::AccessDenied(format!("{context}: {detail}")));
        }

        Err(WinOpsError::Dns(format!("{context} failed: {detail}")))
    }

    fn apply_netsh_ipv4_dns(
        interface: &str,
        is_dhcp: bool,
        servers: &[&str],
    ) -> Result<(), WinOpsError> {
        let safe_iface = validate_interface_name(interface)?;
        let name_arg = format!("name={safe_iface}");

        if is_dhcp {
            return run_netsh_dns(
                &[
                    "interface",
                    "ipv4",
                    "set",
                    "dnsservers",
                    &name_arg,
                    "source=dhcp",
                ],
                &format!("set IPv4 DNS to DHCP on '{safe_iface}'"),
            );
        }

        let validated: Vec<String> = servers
            .iter()
            .map(|s| validate_ipv4_address(s))
            .collect::<Result<Vec<_>, _>>()?;

        if validated.is_empty() {
            return run_netsh_dns(
                &[
                    "interface",
                    "ipv4",
                    "set",
                    "dnsservers",
                    &name_arg,
                    "source=static",
                    "address=none",
                ],
                &format!("clear static IPv4 DNS servers on '{safe_iface}'"),
            );
        }

        let primary_arg = format!("address={}", validated[0]);
        run_netsh_dns(
            &[
                "interface",
                "ipv4",
                "set",
                "dnsservers",
                &name_arg,
                "source=static",
                &primary_arg,
                "validate=no",
            ],
            &format!("set primary IPv4 DNS '{}' on '{safe_iface}'", validated[0]),
        )?;

        for (offset, addr) in validated[1..].iter().enumerate() {
            let addr_arg = format!("address={addr}");
            let index_arg = format!("index={}", offset + 2);
            run_netsh_dns(
                &[
                    "interface",
                    "ipv4",
                    "add",
                    "dnsservers",
                    &name_arg,
                    &addr_arg,
                    &index_arg,
                    "validate=no",
                ],
                &format!(
                    "add IPv4 DNS '{addr}' (index {}) on '{safe_iface}'",
                    offset + 2
                ),
            )?;
        }

        Ok(())
    }

    impl DnsOps for RealDnsOps {
        fn query_active_dns(&self) -> Result<DnsConfig, WinOpsError> {
            let script = "\
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); \
$ErrorActionPreference = 'SilentlyContinue'; \
$ad = $null; \
$routes = Get-NetRoute -DestinationPrefix '0.0.0.0/0' -AddressFamily IPv4 | Sort-Object -Property @{Expression={$_.RouteMetric + $_.InterfaceMetric}}; \
foreach ($r in $routes) { \
  $cand = Get-NetAdapter -InterfaceIndex $r.InterfaceIndex; \
  if ($null -ne $cand -and $cand.Status -eq 'Up') { $ad = $cand; break } \
}; \
if ($null -eq $ad) { \
  $ipIf = Get-NetIPInterface -AddressFamily IPv4 | Where-Object { $_.ConnectionState -eq 'Connected' } | Sort-Object -Property InterfaceMetric | Select-Object -First 1; \
  if ($null -ne $ipIf) { $ad = Get-NetAdapter -InterfaceIndex $ipIf.InterfaceIndex } \
}; \
if ($null -eq $ad) { \
  $ad = Get-NetAdapter | Where-Object { $_.Status -eq 'Up' } | Select-Object -First 1 \
}; \
if ($null -eq $ad) { exit 2 }; \
$ifAlias = $ad.Name; \
$guid = $ad.InterfaceGuid; \
$reg = if ($guid) { Get-ItemProperty -Path \"HKLM:\\SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters\\Interfaces\\$guid\" } else { $null }; \
$ns = if ($null -ne $reg -and -not [string]::IsNullOrWhiteSpace([string]$reg.NameServer)) { [string]$reg.NameServer } else { '' }; \
if ([string]::IsNullOrWhiteSpace($ns)) { \
  Write-Output \"$ifAlias|dhcp|\" \
} else { \
  Write-Output \"$ifAlias|static|$ns\" \
}";

            let output = Command::new("powershell.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    script,
                ])
                .output()
                .map_err(|err| {
                    WinOpsError::Dns(format!(
                        "failed to invoke powershell.exe for query_active_dns: {err}"
                    ))
                })?;

            if !output.status.success() {
                let detail = output_detail(&output);
                if looks_like_access_denied(&detail, output.status.code()) {
                    return Err(WinOpsError::AccessDenied(format!(
                        "query active DNS: {detail}"
                    )));
                }
                if output.status.code() == Some(2) {
                    return Err(WinOpsError::Dns(
                        "no active (Up) IPv4 network interface detected".to_owned(),
                    ));
                }
                return Err(WinOpsError::Dns(format!(
                    "query active DNS failed: {detail}"
                )));
            }

            let stdout = String::from_utf8_lossy(&output.stdout);
            parse_dns_query_output(&stdout)
        }

        fn set_dns(&self, interface: &str, preset: DnsPreset) -> Result<(), WinOpsError> {
            match preset {
                DnsPreset::Dhcp => apply_netsh_ipv4_dns(interface, true, &[]),
                other => apply_netsh_ipv4_dns(interface, false, other.ipv4_servers()),
            }
        }

        fn restore_dns(&self, prior: &DnsConfig) -> Result<(), WinOpsError> {
            if prior.is_dhcp {
                apply_netsh_ipv4_dns(&prior.interface_name, true, &[])
            } else {
                let server_refs: Vec<&str> = prior.servers.iter().map(String::as_str).collect();
                apply_netsh_ipv4_dns(&prior.interface_name, false, &server_refs)
            }
        }
    }
}

#[cfg(not(windows))]
mod non_windows_stub {
    use std::path::Path;

    use super::{
        RealAppxOps, RealOptionalFeatureOps, RealRegistryOps, RealServiceOps, RealSystemInspector,
        RealTaskSchedulerOps,
    };
    use crate::traits::{
        AppxOps, AppxPackageState, OptionalFeatureOps, OptionalFeatureOutcome,
        OptionalFeatureState, PendingRebootStatus, RegValue, RegistryKeySpec, RegistryOps,
        RestorePointOutcome, ScheduledTaskSpec, ServiceOps, ServiceStartType, ServiceState,
        SystemInspector, TaskSchedulerOps, TaskState, WinOpsError, WindowsEdition,
        is_windust_owned_task,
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

        fn windows_display_version(&self) -> Result<String, WinOpsError> {
            Err(WinOpsError::Other(
                "RealSystemInspector is only supported on Windows".to_owned(),
            ))
        }

        fn windows_edition(&self) -> Result<WindowsEdition, WinOpsError> {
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

    impl TaskSchedulerOps for RealTaskSchedulerOps {
        fn query_task(&self, _task_path: &str) -> Result<TaskState, WinOpsError> {
            Err(WinOpsError::ScheduledTask(
                "RealTaskSchedulerOps is only supported on Windows".to_owned(),
            ))
        }

        fn set_task_enabled(&self, _task_path: &str, _enabled: bool) -> Result<(), WinOpsError> {
            Err(WinOpsError::ScheduledTask(
                "RealTaskSchedulerOps is only supported on Windows".to_owned(),
            ))
        }

        fn create_or_update_windust_task(
            &self,
            spec: &ScheduledTaskSpec,
        ) -> Result<(), WinOpsError> {
            if !is_windust_owned_task(&spec.task_path) {
                return Err(WinOpsError::TaskNamespaceViolation(spec.task_path.clone()));
            }
            Err(WinOpsError::ScheduledTask(
                "RealTaskSchedulerOps is only supported on Windows".to_owned(),
            ))
        }

        fn delete_windust_task(&self, task_path: &str) -> Result<(), WinOpsError> {
            if !is_windust_owned_task(task_path) {
                return Err(WinOpsError::TaskNamespaceViolation(task_path.to_owned()));
            }
            Err(WinOpsError::ScheduledTask(
                "RealTaskSchedulerOps is only supported on Windows".to_owned(),
            ))
        }
    }

    impl AppxOps for RealAppxOps {
        fn query_appx(&self, _package_name: &str) -> Result<AppxPackageState, WinOpsError> {
            Err(WinOpsError::Appx(
                "RealAppxOps is only supported on Windows".to_owned(),
            ))
        }

        fn remove_appx(
            &self,
            _package_name: &str,
            _remove_provisioned: bool,
        ) -> Result<(), WinOpsError> {
            Err(WinOpsError::Appx(
                "RealAppxOps is only supported on Windows".to_owned(),
            ))
        }

        fn restore_appx_online(&self, _store_id: &str) -> Result<(), WinOpsError> {
            Err(WinOpsError::Appx(
                "RealAppxOps is only supported on Windows".to_owned(),
            ))
        }
    }

    impl OptionalFeatureOps for RealOptionalFeatureOps {
        fn query_feature(&self, _feature_name: &str) -> Result<OptionalFeatureState, WinOpsError> {
            Err(WinOpsError::OptionalFeature(
                "RealOptionalFeatureOps is only supported on Windows".to_owned(),
            ))
        }

        fn set_feature_enabled(
            &self,
            _feature_name: &str,
            _enabled: bool,
        ) -> Result<OptionalFeatureOutcome, WinOpsError> {
            Err(WinOpsError::OptionalFeature(
                "RealOptionalFeatureOps is only supported on Windows".to_owned(),
            ))
        }
    }

    impl crate::traits::PowerOps for super::RealPowerOps {
        fn active_power_scheme(&self) -> Result<String, WinOpsError> {
            Err(WinOpsError::Power(
                "RealPowerOps is only supported on Windows".to_owned(),
            ))
        }

        fn set_power_scheme(&self, _guid: &str) -> Result<(), WinOpsError> {
            Err(WinOpsError::Power(
                "RealPowerOps is only supported on Windows".to_owned(),
            ))
        }

        fn is_on_battery_device(&self) -> Result<bool, WinOpsError> {
            Err(WinOpsError::Power(
                "RealPowerOps is only supported on Windows".to_owned(),
            ))
        }
    }

    impl crate::traits::DnsOps for super::RealDnsOps {
        fn query_active_dns(&self) -> Result<crate::traits::DnsConfig, WinOpsError> {
            Err(WinOpsError::Dns(
                "RealDnsOps is only supported on Windows".to_owned(),
            ))
        }

        fn set_dns(
            &self,
            _interface: &str,
            _preset: crate::traits::DnsPreset,
        ) -> Result<(), WinOpsError> {
            Err(WinOpsError::Dns(
                "RealDnsOps is only supported on Windows".to_owned(),
            ))
        }

        fn restore_dns(&self, _prior: &crate::traits::DnsConfig) -> Result<(), WinOpsError> {
            Err(WinOpsError::Dns(
                "RealDnsOps is only supported on Windows".to_owned(),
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

    #[test]
    fn decode_schtasks_xml_bytes_handles_utf16_le_with_and_without_bom_and_utf8() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<Task><Settings><Enabled>false</Enabled></Settings></Task>";

        // 1. UTF-16 LE with BOM (0xFF 0xFE)
        let mut utf16_bom = vec![0xFF, 0xFE];
        for u in xml.encode_utf16() {
            utf16_bom.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_schtasks_xml_bytes(&utf16_bom).unwrap(), xml);

        // 2. UTF-16 LE without BOM (heuristic on NUL bytes / `<` `\0`)
        let utf16_no_bom = &utf16_bom[2..];
        assert_eq!(decode_schtasks_xml_bytes(utf16_no_bom).unwrap(), xml);

        // 3. UTF-8 without BOM (including Spanish accented description)
        let utf8_es = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Task><RegistrationInfo><Description>Tarea de diagnóstico</Description></RegistrationInfo><Settings><Enabled>true</Enabled></Settings></Task>";
        assert_eq!(
            decode_schtasks_xml_bytes(utf8_es.as_bytes()).unwrap(),
            utf8_es
        );

        // 4. UTF-8 with BOM (0xEF 0xBB 0xBF)
        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(utf8_es.as_bytes());
        assert_eq!(decode_schtasks_xml_bytes(&utf8_bom).unwrap(), utf8_es);

        // 5. Empty input fails cleanly
        assert!(matches!(
            decode_schtasks_xml_bytes(&[]),
            Err(WinOpsError::ScheduledTask(_))
        ));
    }

    #[test]
    fn parse_task_enabled_from_xml_defaults_to_true_when_omitted_and_ignores_trigger_enabled() {
        // Explicit false inside <Settings>
        let disabled_xml = "<Task><Settings><Enabled>false</Enabled></Settings></Task>";
        assert!(!parse_task_enabled_from_xml(disabled_xml));

        // Explicit true inside <Settings>
        let enabled_xml = "<Task><Settings><Enabled>true</Enabled></Settings></Task>";
        assert!(parse_task_enabled_from_xml(enabled_xml));

        // Missing <Enabled> inside <Settings> MUST evaluate to true per Task Scheduler schema!
        let omitted_xml = "<Task><Settings><Hidden>false</Hidden></Settings></Task>";
        assert!(parse_task_enabled_from_xml(omitted_xml));

        // Trigger-level <Enabled>false</Enabled> must NOT falsely mark task disabled when <Settings> omits <Enabled>!
        let disabled_trigger_xml = "<Task><Triggers><LogonTrigger><Enabled>false</Enabled></LogonTrigger></Triggers><Settings><AllowStartOnDemand>true</AllowStartOnDemand></Settings></Task>";
        assert!(parse_task_enabled_from_xml(disabled_trigger_xml));
    }

    #[test]
    fn render_windust_task_xml_enforces_namespace_quotes_path_and_event_id_19() {
        let spec = ScheduledTaskSpec {
            task_path: r"\WinDust\DriftGuard".to_owned(),
            executable: PathBuf::from(r"C:\Program Files\WinDust\windust.exe"),
            args: vec!["doctor".to_owned(), "--json".to_owned()],
            trigger: DriftGuardTrigger::Both,
            run_elevated: false,
        };
        let xml = render_windust_task_xml(&spec).unwrap();
        assert!(xml.contains(r#"<Command>"C:\Program Files\WinDust\windust.exe"</Command>"#));
        assert!(xml.contains("<Arguments>doctor --json</Arguments>"));
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<EventTrigger>"));
        assert!(xml.contains("Microsoft-Windows-WindowsUpdateClient/Operational"));
        assert!(xml.contains("EventID=19"));
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(parse_task_enabled_from_xml(&xml));

        // Rejects system task namespace!
        let bad = ScheduledTaskSpec {
            task_path:
                r"\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser"
                    .to_owned(),
            ..spec
        };
        assert!(matches!(
            render_windust_task_xml(&bad),
            Err(WinOpsError::TaskNamespaceViolation(_))
        ));
    }

    #[test]
    fn parse_appx_and_dism_helpers_handle_english_and_spanish_outputs() {
        assert_eq!(
            parse_appx_query_output("1|1|Clipchamp.Clipchamp_3.0_x64__yxz26nhyzhsrt\r\n"),
            AppxPackageState {
                installed_for_user: true,
                provisioned: true,
                package_full_name: Some("Clipchamp.Clipchamp_3.0_x64__yxz26nhyzhsrt".to_owned()),
            }
        );
        assert_eq!(
            parse_appx_query_output("0|0|\r\n"),
            AppxPackageState::absent()
        );

        assert_eq!(
            parse_dism_feature_state("Feature Name : VirtualMachinePlatform\nState : Enabled\n"),
            OptionalFeatureState::Enabled
        );
        assert_eq!(
            parse_dism_feature_state("State : Disabled with Payload Removed\n"),
            OptionalFeatureState::Disabled
        );
        assert_eq!(
            parse_dism_feature_state("State : Enable Pending\n"),
            OptionalFeatureState::EnablePending
        );
        assert_eq!(
            parse_dism_feature_state("Estado : Deshabilitado\n"),
            OptionalFeatureState::Disabled
        );
    }

    #[test]
    fn parse_powercfg_active_scheme_guid_handles_locales_and_rejects_malformed() {
        // English Windows
        assert_eq!(
            parse_powercfg_active_scheme_guid(
                "Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)\r\n"
            )
            .unwrap(),
            "381b4222-f694-41f0-9685-ff5bb260df2e"
        );

        // Spanish Windows (uppercase hex normalized to lowercase)
        assert_eq!(
            parse_powercfg_active_scheme_guid(
                "GUID de combinación de energía: 8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C  (Alto rendimiento)\r\n"
            )
            .unwrap(),
            "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"
        );
        assert_eq!(
            parse_powercfg_active_scheme_guid(
                "GUID de plan de energía: e9a42b02-d5df-448d-aa00-03f14749eb61  (Máximo rendimiento)\n"
            )
            .unwrap(),
            "e9a42b02-d5df-448d-aa00-03f14749eb61"
        );

        // German Windows
        assert_eq!(
            parse_powercfg_active_scheme_guid(
                "GUID des Energieschemas: a1841308-3541-4fab-bc81-f71556f20b4a  (Energiesparmodus)\r\n"
            )
            .unwrap(),
            "a1841308-3541-4fab-bc81-f71556f20b4a"
        );

        // Malformed outputs rejected cleanly
        for bad in [
            "",
            "Power Scheme GUID: (none)",
            "Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2",
            "Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2g",
            "Power Scheme GUID: a381b4222-f694-41f0-9685-ff5bb260df2e",
            "Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2ef",
        ] {
            assert!(
                matches!(
                    parse_powercfg_active_scheme_guid(bad),
                    Err(WinOpsError::Power(_))
                ),
                "expected malformed powercfg output '{bad}' to fail"
            );
        }

        // Strict GUID validator blocks injection and braces
        assert_eq!(
            validate_power_scheme_guid("8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C").unwrap(),
            "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"
        );
        for bad_guid in [
            "",
            "{381b4222-f694-41f0-9685-ff5bb260df2e}",
            "381b4222-f694-41f0-9685-ff5bb260df2e & calc.exe",
            " 381b4222-f694-41f0-9685-ff5bb260df2e ",
            "not-a-guid",
        ] {
            assert!(
                matches!(
                    validate_power_scheme_guid(bad_guid),
                    Err(WinOpsError::Power(_))
                ),
                "expected invalid GUID '{bad_guid}' to be rejected"
            );
        }

        // Win32 BatteryFlag interpretation
        assert!(battery_flag_indicates_battery(0));
        assert!(battery_flag_indicates_battery(1));
        assert!(battery_flag_indicates_battery(8));
        assert!(battery_flag_indicates_battery(9));
        assert!(!battery_flag_indicates_battery(128));
        assert!(!battery_flag_indicates_battery(255));
    }

    #[test]
    fn parse_dns_query_output_handles_dhcp_static_and_rejects_injection() {
        // DHCP interface
        let dhcp = parse_dns_query_output("Ethernet|dhcp|\r\n").unwrap();
        assert_eq!(dhcp, DnsConfig::dhcp("Ethernet"));

        // Static DNS with 1 server (localized Spanish adapter name)
        let static_one = parse_dns_query_output("Conexión de área local|static|9.9.9.9\n").unwrap();
        assert_eq!(
            static_one,
            DnsConfig::static_servers("Conexión de área local", vec!["9.9.9.9".to_owned()])
        );

        // Static DNS with 2 servers (comma-separated, Wi-Fi adapter)
        let static_two = parse_dns_query_output("Wi-Fi|static|1.1.1.1,1.0.0.1\r\n").unwrap();
        assert_eq!(
            static_two,
            DnsConfig::static_servers("Wi-Fi", vec!["1.1.1.1".to_owned(), "1.0.0.1".to_owned()])
        );

        // Static DNS with whitespace-separated servers and trailing noise lines
        let static_ws = parse_dns_query_output("\nEthernet 2|STATIC|8.8.8.8 8.8.4.4\n\n").unwrap();
        assert_eq!(
            static_ws,
            DnsConfig::static_servers(
                "Ethernet 2",
                vec!["8.8.8.8".to_owned(), "8.8.4.4".to_owned()]
            )
        );

        // Reject malformed or injection inputs
        for bad in [
            "",
            "Ethernet|static|",
            "Ethernet|static|not-an-ip",
            "Ethernet|unknown|1.1.1.1",
            "|dhcp|",
            "Ethernet;calc|dhcp|",
            "Ethernet\" & calc|dhcp|",
            "Ethernet=bad|dhcp|",
            "Ethernet\0evil|dhcp|",
        ] {
            assert!(
                matches!(parse_dns_query_output(bad), Err(WinOpsError::Dns(_))),
                "expected malformed DNS output '{bad}' to fail"
            );
        }

        // Interface validator accepts real Windows adapter names and blocks injection
        assert_eq!(
            validate_interface_name("vEthernet (Default Switch)").unwrap(),
            "vEthernet (Default Switch)"
        );
        assert!(validate_interface_name("Wi-Fi; net user").is_err());
        assert!(validate_interface_name("Wi-Fi\r\nset").is_err());
        assert!(validate_ipv4_address("194.242.2.2").is_ok());
        assert!(validate_ipv4_address("1.1.1.1 & calc").is_err());
    }

    #[test]
    fn real_file_backup_ops_round_trip_for_existing_and_new_files() {
        use crate::traits::FileBackupOps;

        let dir = tempdir().unwrap();
        let ops = RealFileBackupOps;

        // Case 1: Preexisting user config file -> backup, overwrite, restore verbatim.
        let existing_target = dir.path().join("configs").join("user.json");
        let backup_file = dir.path().join("backups").join("user.json.bak");
        let original_bytes = br#"{"theme":"custom","fontSize":14}"#.to_vec();
        let preset_bytes = br#"{"theme":"windust-dark","fontSize":13}"#.to_vec();

        ops.write_file_bytes(&existing_target, &original_bytes)
            .unwrap();
        assert!(ops.file_exists(&existing_target).unwrap());
        assert_eq!(
            ops.read_file_bytes(&existing_target).unwrap(),
            Some(original_bytes.clone())
        );

        let outcome = ops.backup_file(&existing_target, &backup_file).unwrap();
        assert!(outcome.existed_before);
        assert_eq!(outcome.backup_path.as_deref(), Some(backup_file.as_path()));
        assert_eq!(
            ops.read_file_bytes(&backup_file).unwrap(),
            Some(original_bytes.clone())
        );

        ops.write_file_bytes(&existing_target, &preset_bytes)
            .unwrap();
        assert_eq!(
            ops.read_file_bytes(&existing_target).unwrap(),
            Some(preset_bytes)
        );
        assert!(!part_path_for(&existing_target).exists());

        ops.restore_file(&existing_target, Some(&backup_file), true)
            .unwrap();
        assert_eq!(
            ops.read_file_bytes(&existing_target).unwrap(),
            Some(original_bytes)
        );

        // Case 2: Non-existing target -> backup reports existed_before=false, write creates it, restore removes it.
        let new_target = dir.path().join("fresh").join("settings.toml");
        let new_backup = dir.path().join("backups").join("settings.toml.bak");
        assert!(!ops.file_exists(&new_target).unwrap());
        assert_eq!(ops.read_file_bytes(&new_target).unwrap(), None);

        let missing_outcome = ops.backup_file(&new_target, &new_backup).unwrap();
        assert!(!missing_outcome.existed_before);
        assert!(missing_outcome.backup_path.is_none());
        assert!(!new_backup.exists());

        ops.write_file_bytes(&new_target, b"preset = true\n")
            .unwrap();
        assert!(ops.file_exists(&new_target).unwrap());

        ops.restore_file(&new_target, None, false).unwrap();
        assert!(!ops.file_exists(&new_target).unwrap());

        // Idempotent restore when already absent.
        ops.restore_file(&new_target, None, false).unwrap();

        // Restoring preexisting file without backup_path fails cleanly.
        assert!(matches!(
            ops.restore_file(&existing_target, None, true),
            Err(WinOpsError::FileBackup(_))
        ));
    }
}
