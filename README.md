# WinDust (`windust.exe`)

**WinDust** is an open-source (**MIT**), 100% **Rust** transactional optimizer and native-app integrator for **Windows 11 (build >= 22000)**.

It combines reversible official Windows/browser policies, verified native Rust & C/C++ replacement apps, read-only live state inspection, Ed25519-signed catalog updates, auditable PowerShell export, and an atomic write-ahead journal with automatic LIFO rollback and drift repair—accessible through a scriptable **CLI** (`clap`), an interactive 4-tab **TUI** (`ratatui`), and a minimalist dark native **GUI** (`windust-gui.exe`, `eframe`/`egui`).

---

## Quickstart

### 1. Direct Download (GitHub Releases)

Download the pre-built standalone binaries directly from [GitHub Releases](https://github.com/v7237/WinDust/releases/latest) (`windust-gui.exe`, `windust.exe`, and `SHA256SUMS.txt`):

```powershell
# Verify checksums before running
Get-FileHash .\windust.exe, .\windust-gui.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

### 2. Verified User-Level Installer (`scripts/install.ps1`)

Install both `windust.exe` and `windust-gui.exe` into `%LOCALAPPDATA%\WinDust\bin` with **no Administrator privileges required** and **mandatory SHA-256 verification** (`Get-FileHash`) before any file is copied:

```powershell
# One-liner user-level install (verifies SHA-256 against SHA256SUMS.txt, optionally adds User PATH)
irm https://raw.githubusercontent.com/v7237/WinDust/main/scripts/install.ps1 | iex
```

Or review and run the script locally with explicit flags:

```powershell
.\scripts\install.ps1 -AddToPath
.\scripts\install.ps1 -Version v0.2.0 -AddToPath
```

- Downloads from `https://api.github.com/repos/v7237/WinDust/releases/latest` into a temporary staging folder.
- Strictly verifies every binary against `SHA256SUMS.txt` (or `.sha256` fallback) before installing; aborts and deletes temporary files on any mismatch or missing hash.
- Never modifies the system/Machine `PATH` and never requests UAC elevation.

### 3. Launch GUI, TUI, or CLI

```powershell
# Launch the minimalist dark native GUI (0% idle CPU, Ctrl+K quick search)
windust-gui

# Launch the 4-tab interactive TUI (Profiles & Catalog, Plan & Apply, Doctor, Rollback)
windust

# Inspect system readiness, catalog trust, and Live State summary (zero network, no Admin)
windust status
windust status --json
```

---

## Key Features

- **71 Granular, Reversible Optimizations (11 Categories — Strict Tier 0 vs. Tier 1 Separation):**
  - **Tier 0 (58 optimizations, 100% offline-reversible):** Individually toggleable policies, safe SCM services, **7 Scheduled Telemetry Tasks** (disabled with `prior_enabled` saved; never deleted), and **2 Windows Update for Business (WUfB) Security-Only policies** (`ProductVersion="Windows 11"`, `TargetReleaseVersion=1`, dynamic `TargetReleaseVersionInfo=<DisplayVersion>`, `DeferFeatureUpdates`, `DeferQualityUpdates`, and `ExcludeWUDriversInQualityUpdate` — never disables Windows Update or stops `wuauserv`).
  - **Tier 1 (13 opt-in optimizations, strictly behind `--allow-tier1` / GUI confirmation):** **10 consumer Appx bloatware removals** (recording `PackageFamilyName` + `StoreId` in WAL with explicit notice that rollback restores online via Microsoft Store/WinGet) and **3 Windows Optional Features** (**WSL2**, **Windows Sandbox**, **Hyper-V** via DISM `/NoRestart`). Tier 1 items are **never** included in default Tier 0 presets.
- **Windows 11 Edition Awareness (`Home` vs `Pro`/`Enterprise`/`Education`):**
  - Reads `EditionID` automatically in pre-flight and GUI: on **Windows 11 Home**, cleanly gates **WUfB Security-Only**, **Windows Sandbox**, and **Hyper-V** with actionable guidance while keeping **WSL2** fully available.
- **Safe Managed App Upgrades (`windust upgrade`):**
  - Upgrades only WinDust-managed applications (`preexisting: true` apps are always skipped). Portable GitHub Release apps verify SHA-256 against the active signed/embedded catalog, extract to `apps/<id>.new`, and perform an atomic swap via `apps/<id>.bak` (restoring `.bak` and reporting a clear `FileLocked` message if the executable is currently running); WinGet-managed apps run `winget upgrade --exact --source winget` handling `0x8A15002B` cleanly.
- **Optional Lightweight Drift Guard (`windust drift-guard`):**
  - Registers a user-controlled scheduled task strictly inside `\WinDust\DriftGuard` triggered at `logon`, after `windows-update` (Event ID 19), or `both`. Runs in **notify/diagnostic-only mode by default** (`windust doctor --json`, zero OS mutations); `--auto-fix` is strictly opt-in.
- **1-Click Non-Destructive Maintenance (`windust maintain` & GUI `Maintenance` tab):**
  - Runs `dism` (`DISM /RestoreHealth`), `sfc` (`SFC /scannow`), `net-reset` (DNS/Winsock/TCP-IP reset), `wu-cache` (stops `wuauserv`/`bits`, **non-destructively renames** `SoftwareDistribution` and `catroot2` to `.bak.<timestamp>`, and guarantees restarting services via RAII guard), and `store-winget` (WinGet/Store cache refresh) — all with `CREATE_NO_WINDOW` and live streaming output.
- **39 Ranked Native Replacement Apps (18 Windows Bottleneck Categories):** Curated `#1`/`#2`/`#3` replacements with live-verified authors, GitHub star counts, tech stacks, and impact notes covering File Managers (`Arke`, `File Pilot`, `Yazi`), Photo Viewers (`IrfanView`, `Oculante`, `qView`), Task Managers (`System Informer`, `Argus`), Search & Launchers (`Everything (1.4 estable)`, `Flux Launcher`, `Flow Launcher`), Context Menu, PDF, Media, Archive, Screenshot, Clipboard, Calculator, Editors, Storage Cleaners, Network/Firewall, Uninstallers, Terminals, Window Tiling, and Hardware Utilities.
- **Read-Only Live State Inspection (`DEFAULT` / `WINDUST` / `CUSTOM` / `DRIFTED`):**
  - Crosses live Registry/Service reads against active WinDust journal sessions without mutating the OS or journal:
    - `DEFAULT` (`WindowsDefault`): stock Windows state, untouched.
    - `WINDUST` (`WinDustApplied`): applied by an active WinDust journal session and matching desired state.
    - `CUSTOM` (`UserCustom`): already configured outside WinDust (highlighted with a non-intrusive override warning in GUI while remaining 100% reversible on rollback).
    - `DRIFTED` (`Drifted`): applied by WinDust but later changed (e.g., by Windows Update), ready for `windust doctor --fix`.
- **Explicit Ed25519-Signed Catalog Sync (`catalog status` & `catalog sync`):**
  - **Zero silent network traffic at startup:** WinDust loads the locally verified signed cache (`%LOCALAPPDATA%\WinDust\cache\catalog.toml` + `catalog.toml.sig`) if valid, otherwise safely falls back to the compiled-in `Embedded` catalog.
  - Running `windust catalog sync` (or clicking **Sync Catalog** in the GUI) explicitly fetches `catalog.toml` and its detached Ed25519 signature over HTTPS from `github.com` / `raw.githubusercontent.com`, runs `verify_strict` and full schema + SHA-256 validation *before* writing atomically (`tmp` + `sync_all` + `rename`) to cache.
- **Plain, Auditable PowerShell Export (`export --format ps1`):**
  - Export any built-in profile or custom `profile.toml` as either a portable TOML profile (`--format toml`, default) or a deterministic, human-readable `.ps1` script (`--format ps1`) with explicit `Get-FileHash -Algorithm SHA256` checks and zero obfuscation (`-EncodedCommand` / Base64 are strictly forbidden).
- **Verified Hybrid Package Management:**
  - **WinGet** (`--exact --source winget`, treating exit code `0x8A15002B` as already installed without triggering rollback).
  - **GitHub Releases (Strictly Portable Only):** Only `PortableExe` or `PortableZip` assets (never setup/NSIS installers), installed under `%LOCALAPPDATA%\WinDust\apps\<id>`.
  - **Mandatory Cryptographic & Network Hardening:** Every `github_release` entry requires a real 64-hex **SHA-256** digest, HTTPS-only redirects restricted to `github.com` and `*.githubusercontent.com`, a 250 MiB streaming download cap, Zip Slip protection (`enclosed_name()`), and a `10,000`-file ZIP extraction cap.
- **4 Curated Built-In Profiles:**
  - `safe-debloat`: 36 default-safe Windows 11 + browser policies only (0 apps).
  - `stable` (*Balanced*): 37 safe optimizations (incl. `WSearch` paired with **Everything (1.4 estable)**) + 12 battle-tested native replacements.
  - `performance`: 43 optimizations (safe + gaming/SSD/latency opt-in tweaks) + 16 power workstation replacements.
  - `rust-edge`: 37 safe optimizations + 18 Rust-native & modern replacements.
- **Transactional Engine & Write-Ahead Journal:**
  - **Granular Pre-Flight Checks:** Windows 11 build (`>= 22000`), disk space, WinGet availability, pending Windows Update reboot (`--force-pending-reboot`), and granular UAC (Administrator elevation is **never** required for `plan`, `status`, `catalog status`, read-only `doctor`, `export`, or `--dry-run`).
  - **Prefetch Before Mutation:** All `github_release` artifacts are downloaded and SHA-256 verified *before* any OS change occurs.
  - **Atomic Journal (`tmp` + `sync_all` + `rename`):** Captures exact prior state before each step. Failures trigger automatic LIFO rollback (unless `--keep-partial` is passed).
  - **Preexisting App Protection:** Apps already installed on the machine are recorded as `preexisting: true` and are **never** uninstalled on rollback.
  - **Drift Detection & Repair (`doctor`):** Detects changes made by Windows Update and repairs them in a linked `Repair` session; `rollback --last` reverts both the `Repair` and its parent `Apply` session back to the original pre-apply state.

---

## Non-Negotiable Safety Guarantees

1. **OS Protections Stay Intact:** WinDust **never** disables or modifies Windows Defender, SmartScreen, Windows Firewall, or Windows Update (`wuauserv` / `NoAutoUpdate` / `AUOptions` are strictly forbidden; WUfB Security-Only uses official deferral keys only).
2. **Shell & UserChoice Stay Intact (Strict Tier 0 vs. Tier 1 Boundary):** WinDust **never** deletes, patches, or replaces `explorer.exe`, **never** mutates `UserChoice` (`UCPD.sys`), and **never** deletes Windows system scheduled tasks (telemetry tasks are only disabled with `prior_enabled` saved). Tier 1 actions (Appx consumer bloatware removal & Optional Features) are **never** included in default Tier 0 presets and require explicit `--allow-tier1` in CLI or reinforced confirmation in GUI. (In interactive `apply`, WinDust may ask `[y/N]` to open `ms-settings:defaultapps`—never auto-opened and never prompted under `--non-interactive`.)
3. **Restricted IFEO & Quoted Paths:** IFEO redirection is strictly allowlisted to `taskmgr.exe` (opt-in only for packages declaring an `argv[1]`-compatible launcher), and all IFEO/Autostart paths are always quoted (`"..."`).
4. **Best-Effort Restore Points:** `CreateRestorePoint` failures (24-hour cooldown, disabled System Protection, or Windows Sandbox) are logged as warnings and never abort `apply` or trigger rollback.
5. **Zero Silent Network & Zero Obfuscation:** Catalog sync only runs on explicit user action (`catalog sync` / GUI button) with Ed25519 signature verification and automatic fallback to the embedded catalog; exported `.ps1` scripts are strictly plain, readable, deterministic PowerShell.

---

## CLI Reference

```powershell
# System readiness, catalog trust state, and Live State summary (DEFAULT/WINDUST/CUSTOM/DRIFTED)
windust status
windust status --json

# Inspect active catalog trust state & cache paths (zero network)
windust catalog status
windust catalog status --json

# Explicitly sync catalog over HTTPS with Ed25519 signature verification
windust catalog sync
windust catalog sync --json
windust catalog sync --url https://raw.githubusercontent.com/v7237/WinDust/main/crates/catalog/catalog.toml

# Preview an execution plan for a built-in profile or custom profile.toml
windust plan --profile stable
windust plan --profile rust-edge --json
windust plan --profile-file .\my-profile.toml

# Dry-run apply (zero OS mutations, zero journal files, no Admin required)
windust apply --profile stable --dry-run

# Apply a profile transactionally (requires Admin only when plan touches HKLM/SCM/IFEO/RestorePoint)
windust apply --profile stable
windust apply --profile safe-debloat --non-interactive --yes

# Explicit Tier 1 opt-in (required for custom profiles containing Appx removal or Optional Features)
windust plan --profile-file .\tier1-profile.toml --allow-tier1
windust apply --profile-file .\tier1-profile.toml --allow-tier1 --dry-run
windust export --profile-file .\tier1-profile.toml --format ps1 --allow-tier1 -o .\tier1.ps1

# Upgrade WinDust-managed apps (SHA-256 atomic .new/.bak swap for portables; WinGet exact upgrade)
windust upgrade --dry-run
windust upgrade --app krokiet
windust upgrade --json

# Detect and repair configuration drift (e.g., after Windows Update)
windust doctor
windust doctor --json
windust doctor --fix

# Optional \WinDust\DriftGuard scheduled task (notify-only by default; --auto-fix is strictly opt-in)
windust drift-guard status
windust drift-guard install --trigger windows-update
windust drift-guard install --trigger both --auto-fix
windust drift-guard remove

# Non-destructive 1-click Windows maintenance (live streaming output; --dry-run requires no Admin)
windust maintain list
windust maintain dism --dry-run
windust maintain sfc
windust maintain net-reset
windust maintain wu-cache
windust maintain store-winget --json

# Roll back changes cleanly in LIFO order
windust rollback --last --dry-run
windust rollback --last --yes
windust rollback --session <session-id> --yes
windust rollback --all --yes

# Export a portable profile.toml (default) or a plain auditable PowerShell script (.ps1)
windust export --profile stable --output .\my-profile.toml
windust export --profile stable --format ps1 --output .\windust-stable.ps1
windust export --profile-file .\my-profile.toml --format ps1 --output -
```

---

## Native Dark GUI (`windust-gui.exe`)

WinDust ships an event-driven, **0%-idle-CPU** 6-view native dark GUI (`crates/gui`: *Optimizations* with Tier 0 + opt-in Tier 1 section, *App Replacements* with *Upgrade Managed Apps*, *Plan & Apply*, *Doctor* with *Drift Guard*, *Rollback*, and *Maintenance* with a live streaming log console), native Windows Segoe UI / Consolas typography, live state badges (`DEFAULT`, `WINDUST`, `CUSTOM`, `DRIFTED`), `Ctrl+K` quick-search palette across all 71 optimizations, 39 apps, and maintenance tasks, explicit **Sync Catalog** and **Export .ps1** controls, and background `windust-core::Engine` execution:

```powershell
# Default OpenGL backend (`glow`, lightweight binary for desktop Windows 11 GPUs)
cargo build --release -p windust-gui
.\target\release\windust-gui.exe

# Optional DX12/Vulkan backend (`wgpu`, recommended for Windows Sandbox / VMs via DX12 WARP)
cargo build --release -p windust-gui --no-default-features --features wgpu
.\target\release\windust-gui.exe
```

---

## Architecture

WinDust is organized as a 5-crate Cargo workspace with strict separation between pure logic and OS calls:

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
|  crates/core (Planner, Preflight, Prefetch+SHA256, Atomic          |
|               Write-Ahead Journal, Live State, PS1 Export, Doctor) |
+---------------+------------------------------------+---------------+
                |                                    |
                v                                    v
+-------------------------------+  +---------------------------------+
|  crates/catalog               |  |  crates/winops                  |
|  - Embedded catalog.toml      |  |  - SystemBackend traits         |
|  - Ed25519 signed cache sync  |  |  - RealSystemBackend (Win32     |
|  - Strict SHA-256 validator   |  |    Registry/SCM/IFEO/WinGet     |
|  - profile.toml import/export |  |    GitHub portable)             |
+-------------------------------+  |  - MockSystemBackend            |
                                   +---------------------------------+
```

Runtime data is stored in `%LOCALAPPDATA%\WinDust\` (`apps/`, `bin/`, `cache/`, `journal/`), overridable via the `WINDUST_HOME` environment variable.

---

## Development & Verification

All automated tests run strictly in-memory against `MockSystemBackend` and temporary directories—`cargo test` never mutates the host system.

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

For safe end-to-end testing on a real Windows 11 environment, see [`sandbox/README.md`](sandbox/README.md) and [`sandbox/test.wsb`](sandbox/test.wsb).

---

## License

Licensed under the [MIT License](LICENSE).
