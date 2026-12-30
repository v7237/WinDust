# WinDust (`windust.exe`)

**WinDust** is an open-source (**MIT**), 100% **Rust** transactional optimizer, native-app integrator, and clean-install companion for **Windows 11 (build >= 22000)**.

Instead of opaque batch scripts or risky ISO hacks, WinDust combines official reversible Windows and browser policies, SHA-256 verified Rust & C/C++ replacement apps, read-only live state inspection, Ed25519-signed catalog updates, Power/DNS/Cohesion presets, a standalone `autounattend.xml` builder, and an atomic write-ahead journal with automatic LIFO rollback—available via a scriptable **CLI** (`clap`), a 4-tab **TUI** (`ratatui`), and a minimalist dark native **GUI** (`windust-gui.exe`, `eframe`/`egui`) with instant **English / Spanish** localization.

---

## Quickstart

### 1. Verified User-Level Installer (`scripts/install.ps1`)

Install both `windust.exe` and `windust-gui.exe` into `%LOCALAPPDATA%\WinDust\bin` with **no Administrator privileges required** and **mandatory SHA-256 verification** (`Get-FileHash`) before copying any binary:

```powershell
# One-liner user-level install (verifies SHA-256 against SHA256SUMS.txt)
irm https://raw.githubusercontent.com/v7237/WinDust/main/scripts/install.ps1 | iex
```

Or review and run locally with explicit options:

```powershell
.\scripts\install.ps1 -AddToPath
.\scripts\install.ps1 -Version v0.4.0 -AddToPath
```

- Downloads from official GitHub Releases into a temporary staging folder.
- Strictly verifies every binary against `SHA256SUMS.txt` before installing; aborts and deletes staging files on any mismatch or missing digest.
- Never modifies the system/Machine `PATH` and never triggers UAC elevation.

### 2. Direct Download (GitHub Releases)

Download standalone binaries (`windust-gui.exe`, `windust.exe`, and `SHA256SUMS.txt`) from [GitHub Releases](https://github.com/v7237/WinDust/releases/latest) and verify their digests locally:

```powershell
Get-FileHash .\windust.exe, .\windust-gui.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

### 3. Launch GUI, TUI, or CLI

```powershell
# Launch the native dark GUI (0% idle CPU, Ctrl+K quick search, instant EN | ES switcher)
windust-gui

# Launch the 4-tab interactive TUI
windust

# Inspect system readiness, catalog trust, and Live State summary (zero network, no Admin)
windust status
windust --lang es status
windust status --json
```

---

## Highlights (v0.4 Ecosystem)

- **71 Granular, Reversible Optimizations (Strict Tier 0 vs. Tier 1 Boundary):**
  - **Tier 0 (58 offline-reversible policies):** Privacy, AI/Copilot, UI/UX, Browser (`Just the Browser` for Chrome, Edge, and Brave), Services, **7 Scheduled Telemetry Tasks** (disabled with `prior_enabled` saved; never deleted), and **2 Windows Update for Business (WUfB) Security-Only policies** (deferral keys only—never disables Windows Update or stops `wuauserv`).
  - **Tier 1 (13 opt-in controls behind `--allow-tier1` / reinforced GUI confirmation):** **10 consumer Appx removals** (recording `PackageFamilyName` + `StoreId` in WAL for online Store/WinGet rollback) and **3 Windows Optional Features** (**WSL2**, **Windows Sandbox**, **Hyper-V** via DISM `/NoRestart`). Windows 11 Home edition is detected automatically to gate WUfB/Sandbox/Hyper-V while keeping WSL2 available.
- **Power Schemes, Reversible DNS & App Cohesion Presets (v0.4):**
  - **Power Schemes:** Switch between `balanced`, `high-performance`, `ultimate-performance`, and `power-saver` with prior GUID saved in the WAL and automatic laptop battery detection (`GetSystemPowerStatus`) to warn before high-draw profiles.
  - **Reversible DNS:** Apply `cloudflare`, `cloudflare-security`, `quad9`, `mullvad`, `nextdns`, `adguard`, `google`, or `dhcp` while recording the interface's exact prior DHCP or static server list for 100% rollback and drift detection.
  - **Cohesion Presets:** Curated configs for flagship native replacements (**SumatraPDF** dark theme, **mpv** `hwdec=auto-safe` + `vo=gpu-next`, **Everything + Flux Launcher** IPC/tray readiness, **Windows Terminal** clean dark profile, plus **Nilesoft Shell** and **Zed**). Existing user config files are **always backed up verbatim** to `%LOCALAPPDATA%\WinDust\journal\backups\` before writing and restored byte-for-byte on rollback.
- **Standalone `autounattend.xml` Builder (v0.4):**
  - Generate deterministic, XML-escaped Windows 11 `autounattend.xml` files (`windowsPE`, `specialize`, `oobeSystem`) for clean USB installs via CLI (`windust unattend generate`) or GUI (*Unattend Builder* tab with live preview).
  - Supports local account setup, OOBE/privacy skips, locale/timezone, opt-in `LabConfig` hardware bypasses for VMs/legacy hardware, and optional first-logon WinDust bootstrap (offline USB discovery or plain auditable HTTPS+SHA-256 PowerShell). **Never modifies or rebuilds ISO/WIM images.**
- **Native English & Spanish Localization (v0.4):**
  - Lightweight, zero-emoji `EN` / `ES` i18n shared across CLI and GUI with `--lang <en|es>`, automatic system locale detection (`WINDUST_LANG`, `LANG`, Windows UI language), and an instant `EN | ES` sidebar toggle in `windust-gui.exe`.
- **Read-Only Live State Inspection (`DEFAULT` / `WINDUST` / `CUSTOM` / `DRIFTED`):**
  - Cross-checks live Registry/Service/Task state against active journal sessions with quick filter chips (`All` / `Drifted` / `Custom` / `WinDust`) in the GUI and zero OS mutations.
- **Ed25519-Signed Catalog Updates (`catalog status` & `catalog sync`):**
  - Zero silent network calls at startup. Explicit `catalog sync` verifies a detached Ed25519 signature over HTTPS (`github.com` / `raw.githubusercontent.com`) and validates all SHA-256 entries before atomic cache replacement, falling back safely to the compiled-in embedded catalog on any error.
- **39 Ranked Native Replacement Apps & Atomic Managed Upgrades (`windust upgrade`):**
  - Curated `#1`/`#2`/`#3` replacements across 18 Windows bottleneck categories installed via WinGet (`--exact --source winget`, handling `0x8A15002B` cleanly) or strictly portable GitHub Releases (`.exe` / `.zip`, 64-hex SHA-256 verified, 250 MiB cap, Zip Slip protected). `windust upgrade` updates only WinDust-managed apps using atomic `.new`/`.bak` directory swaps and never touches preexisting user installations.
- **1-Click Non-Destructive Maintenance & Optional Drift Guard:**
  - `windust maintain` runs `dism`, `sfc`, `net-reset`, `wu-cache` (non-destructive `.bak.<timestamp>` renames with guaranteed `wuauserv`/`bits` restart), and `store-winget` using `CREATE_NO_WINDOW` with live streaming output.
  - `windust drift-guard` manages `\WinDust\DriftGuard` in notify-only diagnostic mode by default (`--auto-fix` is strictly opt-in).
- **Auditable PowerShell Export (`export --format ps1`):**
  - Exports any built-in or custom profile (including Power, DNS, and Preset steps) as plain, readable, deterministic `.ps1`—never obfuscated, never `-EncodedCommand`, never Base64.

---

## CLI Reference

```powershell
# Language override (auto-detects system locale when omitted)
windust --lang es status
windust --lang en plan --profile stable

# Preview or apply a profile with Power, DNS, and Cohesion Presets
windust plan --profile stable --power-scheme balanced --dns cloudflare --preset sumatrapdf --preset mpv
windust apply --profile stable --power-scheme high-performance --dns quad9 --preset windows-terminal --dry-run
windust apply --profile safe-debloat --non-interactive --yes

# Explicit Tier 1 opt-in (Appx removal / Optional Features)
windust plan --profile-file .\tier1-profile.toml --allow-tier1
windust apply --profile-file .\tier1-profile.toml --allow-tier1 --dry-run

# Generate a standalone Windows 11 autounattend.xml (offline USB mode by default)
windust unattend generate --profile safe-debloat --output .\autounattend.xml --username Alex --computer-name WORKSTATION
windust unattend generate --bypass-hw-checks --ui-language es-ES --input-locale es-ES --time-zone "Romance Standard Time" --json
windust unattend generate --windust-url https://github.com/v7237/WinDust/releases/download/v0.4.0/windust.exe --windust-sha256 <64-hex> --profile stable

# Catalog trust inspection (zero network) and explicit Ed25519-verified sync
windust catalog status
windust catalog sync

# Managed app upgrades, drift detection/repair, Drift Guard, and maintenance
windust upgrade --dry-run
windust doctor
windust doctor --fix
windust drift-guard install --trigger windows-update
windust maintain list
windust maintain dism --dry-run

# Rollback in strict LIFO order
windust rollback --last --dry-run
windust rollback --last --yes

# Export portable profile.toml or plain auditable PowerShell (.ps1)
windust export --profile stable --output .\my-profile.toml
windust export --profile stable --power-scheme balanced --dns cloudflare --preset mpv --format ps1 --output .\windust-stable.ps1
```

---

## Screenshots

> *Visual preview placeholders — official dark-mode captures coming with the v0.4 release assets.*

| View | Preview |
| --- | --- |
| **Optimizations, Live State Filters & Power/DNS/Presets** | `docs/screenshots/optimizations-v04.png` *(placeholder)* |
| **App Replacements & Managed Upgrades** | `docs/screenshots/apps-v04.png` *(placeholder)* |
| **Unattend Builder (`autounattend.xml` Live Preview)** | `docs/screenshots/unattend-builder-v04.png` *(placeholder)* |
| **Maintenance Live Log Console & Doctor** | `docs/screenshots/maintenance-doctor-v04.png` *(placeholder)* |

---

## Non-Negotiable Security Guarantees

1. **OS & Kernel Protections Stay Intact:** WinDust **never** disables Windows Defender, SmartScreen, Windows Firewall, Windows Update (`wuauserv`/`NoAutoUpdate`), VBS, HVCI, or Spectre/Meltdown mitigations, and **never** uninstalls or breaks Microsoft Edge.
2. **Zero ISO/WIM Modification:** `autounattend.xml` is generated strictly as a standalone, validated, XML-escaped text file (`& < > " '` escaped) for standard Windows 11 installation media.
3. **Shell, UserChoice & System Tasks Intact:** WinDust **never** patches or replaces `explorer.exe`, **never** mutates `UserChoice` (`UCPD.sys`), and **never** deletes Windows system scheduled tasks (telemetry tasks are disabled reversibly; WinDust tasks live strictly under `\WinDust\`).
4. **Mandatory Backups & Atomic Transactions:** Every app preset backs up preexisting user configs into `%LOCALAPPDATA%\WinDust\journal\backups\` first; every `apply` prefetches and SHA-256 verifies portable assets before touching the OS, writes an atomic Write-Ahead Journal (`tmp` + `sync_all` + `rename`), preserves preexisting apps (`preexisting: true`), and auto-rolls back in LIFO order on failure.
5. **Restricted IFEO & Quoted Paths:** IFEO redirection is allowlisted exclusively to `taskmgr.exe` for opt-in `argv[1]`-compatible launchers, with all IFEO and Run paths strictly quoted (`"..."`).
6. **Zero Silent Network & Zero Obfuscation:** No background telemetry or startup fetches; exported PowerShell and `autounattend.xml` commands are strictly plain, readable, and auditable.

---

## Architecture

WinDust is a 5-crate Rust workspace separating pure planning/transactional logic from all OS calls (`SystemBackend` trait + in-memory `MockSystemBackend` for zero-mutation testing):

```text
+--------------------------------+  +--------------------------------+
|  crates/cli (windust.exe)      |  |  crates/gui (windust-gui.exe)  |
|  clap CLI + 4-tab ratatui TUI  |  |  eframe/egui dark native GUI   |
+---------------+----------------+  +----------------+---------------+
                |                                    |
                +-----------------+------------------+
                                  |
                                  v
+--------------------------------------------------------------------+
|  crates/core                                                       |
|  Planner, Preflight, Prefetch+SHA256, Atomic WAL Journal,          |
|  Live State, Doctor, Maintenance, Power/DNS/Cohesion Presets,      |
|  Unattend Builder (autounattend.xml), PS1 Export, EN/ES i18n       |
+---------------+------------------------------------+---------------+
                |                                    |
                v                                    v
+-------------------------------+  +---------------------------------+
|  crates/catalog               |  |  crates/winops                  |
|  - Embedded catalog.toml      |  |  - SystemBackend traits         |
|  - Ed25519 signed cache sync  |  |  - RealSystemBackend (Win32     |
|  - Strict SHA-256 validator   |  |    Registry/SCM/IFEO/Tasks/     |
|  - profile.toml import/export |  |    Power/DNS/FileBackup/WinGet/ |
+-------------------------------+  |    GitHub portable)             |
                                   |  - MockSystemBackend            |
                                   +---------------------------------+
```

Runtime data lives in `%LOCALAPPDATA%\WinDust\` (`apps/`, `bin/`, `cache/`, `journal/`, `journal/backups/`), overridable via `WINDUST_HOME`.

---

## Building from Source & Testing

All tests run strictly in-memory against `MockSystemBackend` and temporary directories—`cargo test` never mutates the host system.

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Release binaries (default `glow` OpenGL GUI backend)
cargo build --release --workspace

# Optional DX12/Vulkan GUI backend (`wgpu`, ideal for Windows Sandbox / VMs via DX12 WARP)
cargo build --release -p windust-gui --no-default-features --features wgpu
```

For safe end-to-end validation inside Windows Sandbox, see [`sandbox/README.md`](sandbox/README.md) and [`sandbox/test.wsb`](sandbox/test.wsb).

---

## License

Licensed under the [MIT License](LICENSE).
