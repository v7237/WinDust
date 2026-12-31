<p align="left">
  <img src="assets/windust-logo.svg" alt="WinDust logo" width="48" height="48" />
</p>

# WinDust

Transactional Windows 11 optimizer, native application curator, and LIFO rollback engine written in Rust.

[![Release](https://img.shields.io/github/v/release/v7237/WinDust?style=flat-square&label=release&color=5e81f4)](https://github.com/v7237/WinDust/releases/latest)
[![Build](https://img.shields.io/github/actions/workflow/status/v7237/WinDust/build-windows.yml?branch=main&style=flat-square&label=build)](https://github.com/v7237/WinDust/actions/workflows/build-windows.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-3fb97a?style=flat-square)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.85%2B-8b949e?style=flat-square)](Cargo.toml)

WinDust applies reversible Windows 11 policies, installs SHA-256-verified native Rust and C/C++ replacement applications, configures Power/DNS/app presets, and generates standalone `autounattend.xml` files. Every mutation runs behind an atomic write-ahead journal (`WAL`) with automatic LIFO rollback, read-only Live State inspection, zero silent startup network traffic, and instant `EN` / `ES` localization across CLI, 4-tab TUI, and a 7-view monochrome NFO/ARPANET native GUI (`0%` idle CPU).

![WinDust Optimizations, Live State, and Power/DNS/Cohesion Presets](docs/screenshots/gui-optimizations.png)

| Transaction Pipeline (`Plan & Apply`) | App Replacements & Managed Upgrades |
| :---: | :---: |
| ![WinDust Plan & Apply Pipeline](docs/screenshots/gui-plan.png) | ![WinDust App Replacements](docs/screenshots/gui-apps.png) |

| Standalone `autounattend.xml` Builder |
| :---: |
| ![WinDust Unattend Builder](docs/screenshots/gui-unattend.png) |

## Quickstart

### 1. Direct Download (GitHub Releases)

Download standalone x64 binaries from [GitHub Releases](https://github.com/v7237/WinDust/releases/latest):

| Binary | Interface / Backend | Recommended For |
| :--- | :--- | :--- |
| `windust-gui.exe` | Native dark GUI (`glow` / OpenGL) | Physical Windows 11 systems (default) |
| `windust-gui-wgpu.exe` | Native dark GUI (`wgpu` / DX12 & WARP) | Windows Sandbox and virtual machines |
| `windust.exe` | Scriptable CLI (`clap`) + 4-tab TUI (`ratatui`) | Automation, SSH/terminal workflows, CI |

### 2. User-Level PowerShell Installer (SHA-256 Verified)

Installs `windust.exe` and `windust-gui.exe` into `%LOCALAPPDATA%\WinDust\bin` without Administrator privileges and verifies every binary against `SHA256SUMS.txt` before copying:

```powershell
irm https://raw.githubusercontent.com/v7237/WinDust/main/scripts/install.ps1 | iex
```

If you prefer not to pipe directly into `iex`, inspect [`scripts/install.ps1`](scripts/install.ps1) first and run it locally (`.\scripts\install.ps1 -AddToPath`), or download the release archives manually from option 1.

### 3. Verify Provenance & Checksums

Every release binary is published with `SHA256SUMS.txt` and GitHub SLSA build provenance (`actions/attest-build-provenance`):

```powershell
gh attestation verify windust-gui.exe -R v7237/WinDust
Get-FileHash .\windust.exe, .\windust-gui.exe -Algorithm SHA256; Get-Content .\SHA256SUMS.txt
```

## What's Included

| Scope | Capabilities | Reversibility & Guardrails |
| :--- | :--- | :--- |
| **Tier 0 Policies (58 items, 9 categories)** | Privacy & Telemetry (9), AI/Copilot/Recall (5), Shell & Explorer UX (13), Performance & Gaming (8), Safe Services (7), Browser Hardening for Chrome/Edge/Brave/Firefox via *Just the Browser* (4), Network UX (3), Scheduled Telemetry Tasks (7), Windows Update for Business Security-Only deferral (2). | 100% offline reversible via WAL (`prior` value restored or deleted). System tasks are disabled, never deleted. WUfB gated on Windows 11 Home via `EditionID`. |
| **Tier 1 Opt-In (13 items, 2 categories)** | Appx bloatware removal (10 consumer packages) and Windows Optional Features (WSL2, Windows Sandbox, Hyper-V via DISM `/NoRestart`). | Strictly gated behind `--allow-tier1` / reinforced GUI modal; never included in default Tier 0 presets. Appx saves `PackageFamilyName` + `StoreId` (online Store/WinGet restore); Sandbox/Hyper-V gated on Home. |
| **Native App Catalog (39 apps, 18 categories)** | Ranked replacements across File Manager, Photo Viewer, Task Manager, Search/Launcher, Context Menu, PDF, Media, Archive, Screenshot, Clipboard, Calculator, Editor, Storage Cleaner, Network/Firewall, Package Manager, Terminal, Window Tiling, and Hardware Utility. Built-in profiles: `safe-debloat`, `stable`, `performance`, `rust-edge`. | 32 WinGet (`--exact --source winget`, handles `0x8A15002B`) + 7 portable GitHub Releases (64-hex SHA-256 verified, 250 MiB cap, Zip Slip checked). Preexisting user apps are marked `preexisting: true` and never uninstalled on rollback. `windust upgrade` uses atomic `.new`/`.bak` swaps. |
| **Power, DNS & Cohesion Presets** | 4 Power Schemes (`balanced`, `high-performance`, `ultimate-performance`, `power-saver`), 8 DNS presets (`cloudflare`, `cloudflare-security`, `quad9`, `mullvad`, `nextdns`, `adguard`, `google`, `dhcp`), and 6 app config presets (flagship: SumatraPDF dark theme, mpv `hwdec=auto-safe` + `vo=gpu-next`, Everything + Flux IPC/tray, Windows Terminal dark profile; plus Nilesoft Shell and Zed). | Laptop battery check (`GetSystemPowerStatus`) warns before high-draw power plans. DNS saves exact prior interface DHCP or static servers. App presets back up preexisting files verbatim to `%LOCALAPPDATA%\WinDust\journal\backups\` before writing. |
| **Operations, Audit & Clean Install** | Read-only Live State (`DEFAULT`, `WINDUST`, `CUSTOM`, `DRIFTED`), `doctor` / `--fix`, optional `\WinDust\DriftGuard` (notify-only by default), 5 non-destructive 1-click Maintenance tasks (`dism`, `sfc`, `net-reset`, `wu-cache`, `store-winget`), explicit Ed25519-signed `catalog sync`, plain `.ps1` export, standalone `autounattend.xml` Builder, `Ctrl+K` quick search, and `EN` / `ES` i18n. | Zero silent network traffic at startup. `wu-cache` renames `SoftwareDistribution`/`catroot2` to `.bak.<timestamp>` with guaranteed `wuauserv`/`bits` restart. `autounattend.xml` strictly XML-escapes `& < > " '` and validates inputs. |

## Hard Guarantees (What WinDust Never Touches)

| Protected Component | Guarantee |
| :--- | :--- |
| **Windows Defender, SmartScreen & Firewall** | Never disabled, weakened, or excluded. |
| **Windows Update (`wuauserv` / `NoAutoUpdate`)** | Never disabled; WUfB policies only configure official deferral and target release keys. |
| **Kernel Security (VBS, HVCI, Spectre/Meltdown)** | Never modified or downgraded. |
| **Shell (`explorer.exe`) & `UserChoice` (`UCPD.sys`)** | Never patched, deleted, or overwritten; IFEO is allowlisted strictly to `taskmgr.exe` for `argv[1]`-aware launchers. |
| **Microsoft Edge & Windows ISO/WIM Images** | Edge is never uninstalled (only governed via official policies). `autounattend.xml` is standalone text only; WinDust never builds or patches ISO/WIM images. |
| **Preexisting Apps & User Configs** | Preexisting apps are never uninstalled on rollback; preexisting config files are always backed up before applying presets. |
| **Transparency & Offline Safety** | No startup network requests, no telemetry, and no obfuscated PowerShell (`-EncodedCommand` / Base64). |

## CLI Reference

Run `windust` with no subcommand to open the 4-tab `ratatui` TUI, or use the 11 subcommands directly:

```powershell
# Inspect system state, catalog trust, and Live State (read-only, no Admin)
windust status
windust --lang es status --json

# Plan and apply with optional Power, DNS, and Cohesion Presets
windust plan --profile stable --power-scheme balanced --dns cloudflare --preset sumatrapdf --preset mpv
windust apply --profile stable --power-scheme balanced --dns quad9 --preset windows-terminal --dry-run
windust apply --profile safe-debloat --non-interactive --yes

# Detect/repair drift, manage Drift Guard, upgrade managed apps, and run maintenance
windust doctor
windust doctor --fix
windust drift-guard install --trigger windows-update
windust upgrade --dry-run
windust maintain list
windust maintain dism --dry-run

# Generate a standalone Windows 11 autounattend.xml (offline USB mode by default)
windust unattend generate --profile safe-debloat --output .\autounattend.xml --username User --computer-name WINDUST-PC

# Explicit Ed25519-verified catalog sync and auditable exports
windust catalog status
windust catalog sync
windust export --profile stable --format ps1 --output .\windust-stable.ps1

# Revert applied sessions cleanly in LIFO order
windust rollback --last --dry-run
windust rollback --last --yes
```

## Architecture

WinDust is a 5-crate Rust workspace separating planning and transaction state from all Windows OS operations behind `SystemBackend` (tested in memory against `MockSystemBackend` with zero host mutations):

| Crate | Responsibility |
| :--- | :--- |
| [`crates/catalog`](crates/catalog) | Embedded `catalog.toml`, strict SHA-256 and URL validation, Ed25519 detached signature verification (`catalog sync`), and `profile.toml` serialization. |
| [`crates/winops`](crates/winops) | `SystemBackend` traits and `RealSystemBackend` (Win32 Registry, SCM, IFEO, Task Scheduler, Appx, DISM, Maintenance, Power, DNS, FileBackup, WinGet, GitHub Releases) plus `MockSystemBackend`. |
| [`crates/core`](crates/core) | Planner, pre-flight checks, prefetch + SHA-256 staging, atomic WAL journal (`tmp` + `sync_all` + `rename`), LIFO rollback engine, Live State, Doctor, Drift Guard, Upgrade, Presets, Unattend Builder, `.ps1` export, and EN/ES i18n. |
| [`crates/cli`](crates/cli) | `windust.exe`: `clap` CLI (11 subcommands, `--json`, `--lang`) and 4-tab `ratatui` TUI. |
| [`crates/gui`](crates/gui) | `windust-gui.exe`: `eframe`/`egui` 7-view monochrome NFO/ARPANET GUI (`Optimizations`, `App Replacements`, `Plan & Apply`, `Doctor`, `Rollback`, `Maintenance`, `Unattend Builder`), static pipeline & drift schematics, `Ctrl+K` palette, `0%` idle CPU, `glow` default + optional `wgpu`. |

Runtime state is stored under `%LOCALAPPDATA%\WinDust\` (`apps/`, `bin/`, `cache/`, `journal/`, `journal/backups/`), overridable via `WINDUST_HOME`.

<details>
<summary>Building from Source &amp; Sandbox Testing</summary>

Requires Rust `1.85+` (edition `2024`). All workspace tests run against `MockSystemBackend` and temporary directories without mutating the host OS:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Release binaries (CLI + default glow GUI)
cargo build --release --workspace

# Optional DX12/Vulkan/WARP GUI binary
cargo build --release -p windust-gui --no-default-features --features wgpu
```

For isolated end-to-end validation inside Windows Sandbox (including automated `status -> plan -> apply -> doctor -> rollback` checks), see [`sandbox/README.md`](sandbox/README.md), [`sandbox/test.wsb`](sandbox/test.wsb), and [`sandbox/smoke-vm.ps1`](sandbox/smoke-vm.ps1).

</details>

## License

MIT — see [LICENSE](LICENSE).
