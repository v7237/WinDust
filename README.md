# WinDust (`windust.exe`)

**WinDust** is an open-source (**MIT**), 100% **Rust** transactional optimizer and native-app integrator for **Windows 11 (build >= 22000)**.

It combines reversible official Windows/browser policies, verified native Rust & C/C++ replacement apps, and an atomic write-ahead journal with automatic LIFO rollback and drift repair—accessible through both a scriptable **CLI** (`clap`) and an interactive 4-tab **TUI** (`ratatui`).

---

## Key Features

- **Safe, Reversible Policy Debloat:** Uses official Windows 11 Group Policy / Registry keys (`win11_debloat`) and **Just the Browser** policies for Chrome, Edge, and Brave.
- **Verified Hybrid Package Management:**
  - **WinGet** (`--exact --source winget`, treating exit code `0x8A15002B` as already installed without triggering rollback).
  - **GitHub Releases (Strictly Portable Only):** Only `PortableExe` or `PortableZip` assets (never setup/NSIS installers), installed under `%LOCALAPPDATA%\WinDust\apps\<id>`.
  - **Mandatory Cryptographic & Network Hardening:** Every `github_release` entry requires a real 64-hex **SHA-256** digest, HTTPS-only redirects restricted to `github.com` and `*.githubusercontent.com`, a 250 MiB streaming download cap, and Zip Slip protection (`enclosed_name()`).
- **Curated Built-In Profiles:**
  - `safe-debloat`: Official Windows 11 + browser policies only (0 apps).
  - `stable`: `safe-debloat` + battle-tested native replacements including **Everything (1.4 estable)** (directly compatible with Flux Launcher IPC) coupled with reversible `WSearch` management.
  - `rust-edge`: `stable` + experimental Rust-native desktop replacements.
- **Transactional Engine & Write-Ahead Journal:**
  - **Granular Pre-Flight Checks:** Windows 11 build (`>= 22000`), disk space, WinGet availability, pending Windows Update reboot (`--force-pending-reboot`), and granular UAC (Administrator elevation is **never** required for `plan`, `status`, read-only `doctor`, `export`, or `--dry-run`).
  - **Prefetch Before Mutation:** All `github_release` artifacts are downloaded and SHA-256 verified *before* any OS change occurs.
  - **Atomic Journal (`tmp` + `sync_all` + `rename`):** Captures exact prior state before each step. Failures trigger automatic LIFO rollback (unless `--keep-partial` is passed).
  - **Preexisting App Protection:** Apps already installed on the machine are recorded as `preexisting: true` and are **never** uninstalled on rollback.
  - **Drift Detection & Repair (`doctor`):** Detects changes made by Windows Update and repairs them in a linked `Repair` session; `rollback --last` reverts both the `Repair` and its parent `Apply` session back to the original pre-apply state.

---

## Non-Negotiable Safety Guarantees

1. **OS Protections Stay Intact:** WinDust **never** disables or modifies Windows Defender, SmartScreen, Windows Firewall, or Windows Update.
2. **Shell & UserChoice Stay Intact:** WinDust **never** deletes, patches, or replaces `explorer.exe`, **never** mutates `UserChoice` (`UCPD.sys`), and **never** uninstalls Appx packages in MVP v0.1. (In interactive `apply`, WinDust may ask `[y/N]` to open `ms-settings:defaultapps`—never auto-opened and never prompted under `--non-interactive`.)
3. **Restricted IFEO & Quoted Paths:** IFEO redirection is strictly allowlisted to `taskmgr.exe` (opt-in only for packages declaring an `argv[1]`-compatible launcher), and all IFEO/Autostart paths are always quoted (`"..."`).
4. **Best-Effort Restore Points:** `CreateRestorePoint` failures (24-hour cooldown, disabled System Protection, or Windows Sandbox) are logged as warnings and never abort `apply` or trigger rollback.

---

## Quickstart

### Interactive TUI (Default)

Running `windust` with no subcommand launches the 4-tab `ratatui` interface (Profiles & Catalog, Plan & Apply, Doctor, Rollback & History):

```powershell
windust
```

### CLI Subcommands

```powershell
# Inspect current system state and active journal sessions (no Admin required)
windust status
windust status --json

# Preview an execution plan for a built-in profile or custom profile.toml
windust plan --profile stable
windust plan --profile rust-edge --json
windust plan --profile-file .\my-profile.toml

# Dry-run apply (zero OS mutations, zero journal files, no Admin required)
windust apply --profile stable --dry-run

# Apply a profile transactionally (requires Admin only when plan touches HKLM/SCM/IFEO/RestorePoint)
windust apply --profile stable
windust apply --profile safe-debloat --non-interactive --yes

# Detect and repair configuration drift (e.g., after Windows Update)
windust doctor
windust doctor --json
windust doctor --fix

# Roll back changes cleanly in LIFO order
windust rollback --last --dry-run
windust rollback --last --yes
windust rollback --session <session-id> --yes
windust rollback --all --yes

# Export a portable profile.toml for sharing or version control
windust export --profile stable --output .\my-profile.toml
```

---

## Architecture

WinDust is organized as a 4-crate Cargo workspace with strict separation between pure logic and OS calls:

```text
+---------------------------------------------------------------+
|  crates/cli  (windust.exe: clap CLI + 4-tab ratatui TUI)      |
+-------------------------------+-------------------------------+
                                |
                                v
+---------------------------------------------------------------+
|  crates/core (Planner, Preflight, Prefetch+SHA256, Atomic     |
|               Write-Ahead Journal, Engine, Doctor)            |
+---------------+-------------------------------+---------------+
                |                               |
                v                               v
+-------------------------------+  +----------------------------+
|  crates/catalog               |  |  crates/winops             |
|  - Embedded catalog.toml      |  |  - SystemBackend traits    |
|  - Strict SHA-256 validator   |  |  - RealSystemBackend (Win32|
|  - profile.toml import/export |  |    Registry/SCM/IFEO/WinGet|
+-------------------------------+  |    GitHub portable)        |
                                   |  - MockSystemBackend       |
                                   +----------------------------+
```

Runtime data is stored in `%LOCALAPPDATA%\WinDust\` (`apps/`, `cache/`, `journal/`), overridable via the `WINDUST_HOME` environment variable.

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
