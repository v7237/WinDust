# WinDust — Windows Sandbox & VM Testing Guide

This guide explains how to test `windust.exe` end-to-end inside a disposable **Windows Sandbox** (or a clean Windows 11 VM) without making any changes to your host system.

## Prerequisites

1. Build the release binaries on your host machine:
   ```powershell
   cargo build --release --workspace
   ```
   Confirm `target\release\windust.exe` and `target\release\windust-gui.exe` exist.

   > **Note for `windust-gui.exe` inside Windows Sandbox:** Windows Sandbox without vGPU exposes only OpenGL 1.1 (GDI Generic). To test `windust-gui.exe` inside Windows Sandbox using DX12 WARP software rendering, build the GUI with the optional `wgpu` backend:
   > ```powershell
   > cargo build --release -p windust-gui --no-default-features --features wgpu
   > ```

2. Choose one of the two isolated environments below:
   - **Option A — Windows Sandbox** (Windows 11 Pro, Enterprise, or Education with hardware virtualization enabled)
   - **Option B — Clean Windows 11 VM** (Hyper-V, VMware, or VirtualBox with a snapshot taken before testing)

---

## Option A: Enable and Launch Windows Sandbox

1. Open an **elevated PowerShell** prompt (Run as Administrator) on your host and enable the Windows Sandbox feature:
   ```powershell
   Enable-WindowsOptionalFeature -FeatureName "Containers-DisposableClientVM" -All -Online
   ```
2. Restart Windows when prompted.
3. Double-click `sandbox\test.wsb` (or run `WindowsSandbox.exe sandbox\test.wsb` from the repository root).
   - `test.wsb` mounts `..\target\release` **read-only** at `C:\Users\WDAGUtilityAccount\Desktop\WinDust` with networking enabled.
   - If your Windows build requires an absolute `<HostFolder>` path in `.wsb` files, replace `..\target\release` with the full path to your `WinDust\target\release` directory.

## Option B: Clean Windows 11 VM

1. Create a Windows 11 (build `>= 22000`) VM and take a clean **checkpoint/snapshot** before running WinDust.
2. Copy `target\release\windust.exe` into `C:\Users\<User>\Desktop\WinDust\` (read-only share or copied file).

---

## End-to-End Verification Checklist (Inside Sandbox / VM)

Open an **elevated PowerShell** prompt inside the sandbox/VM and navigate to the mounted folder:

```powershell
cd C:\Users\WDAGUtilityAccount\Desktop\WinDust
```

### 1. Read-Only Checks (No Mutations, No Admin Needed)

```powershell
.\windust.exe --help
.\windust.exe status
.\windust.exe plan --profile safe-debloat
.\windust.exe plan --profile stable
.\windust.exe plan --profile rust-edge
.\windust.exe apply --profile stable --dry-run
.\windust.exe doctor
```

Verify:
- Every command succeeds cleanly and creates no journal files under `%LOCALAPPDATA%\WinDust\journal`.
- `plan` accurately reports whether Administrator elevation is required (`requires_admin`).

### 2. Apply a Profile

Start with `safe-debloat` (policies only) or `stable` (policies + apps + `WSearch` integration):

```powershell
.\windust.exe apply --profile safe-debloat --yes
```

Or test the full `stable` profile (requires WinGet / network inside the sandbox):

```powershell
.\windust.exe apply --profile stable --yes
```

> **Note on Restore Points in Sandbox:** System Protection / VSS is disabled inside Windows Sandbox. WinDust treats `CreateRestorePoint` as best-effort, logs a warning, and proceeds without triggering rollback (you can also pass `--skip-restore-point`).

### 3. Verify Applied Policies & Integrations

- **Browser policies (`Just the Browser`):**
  - Open Edge (`edge://policy`), Chrome (`chrome://policy`), or Brave (`brave://policy`) and click **Reload policies**.
  - Or inspect the Registry directly:
    ```powershell
    Get-ItemProperty "HKLM:\SOFTWARE\Policies\Microsoft\Edge"
    Get-ItemProperty "HKLM:\SOFTWARE\Policies\Google\Chrome"
    Get-ItemProperty "HKLM:\SOFTWARE\Policies\BraveSoftware\Brave"
    ```
- **Windows 11 debloat policies:**
  ```powershell
  Get-ItemProperty "HKLM:\SOFTWARE\Policies\Microsoft\Dsh"
  Get-ItemProperty "HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent"
  Get-ItemProperty "HKCU:\Software\Policies\Microsoft\Windows\WindowsCopilot"
  ```
- **Windows Search (`WSearch`) integration** (when `everything` is installed in the `stable` profile):
  ```powershell
  Get-CimInstance Win32_Service -Filter "Name='WSearch'" | Select-Object Name, StartMode, State
  ```
  Verify `StartMode` is `Disabled` and `State` is `Stopped`.
- **OS Protections Untouched:**
  Confirm Windows Defender, SmartScreen, Windows Firewall, Windows Update, `explorer.exe`, and `UserChoice` are completely unmodified.

### 4. Test Drift Detection & Repair (`doctor`)

1. Confirm zero drift right after `apply`:
   ```powershell
   .\windust.exe doctor
   ```
2. Simulate Windows Update drift by altering a policy value or re-enabling `WSearch`:
   ```powershell
   Remove-ItemProperty -Path "HKLM:\SOFTWARE\Policies\Microsoft\Edge" -Name "HubsSidebarEnabled"
   ```
3. Run `doctor` to verify exact drift detection:
   ```powershell
   .\windust.exe doctor
   ```
4. Repair the drift (records a `Repair` journal session linked to the parent `Apply` session):
   ```powershell
   .\windust.exe doctor --fix
   .\windust.exe doctor
   ```

### 5. Test Full Transactional Rollback

Revert the last `Apply` session (along with any dependent `Repair` session created by `doctor --fix`):

```powershell
.\windust.exe rollback --last --dry-run
.\windust.exe rollback --last --yes
```

Verify:
- Policies written by WinDust are removed (or restored to their exact pre-apply values).
- `WSearch` is restored to its exact prior `StartMode` and running state.
- Any preexisting apps detected before `apply` were **never** uninstalled.
- `.\windust.exe status` shows the session marked as `RolledBack`.

### 6. Test the Interactive TUI

Run `windust.exe` with no arguments to launch the 4-tab `ratatui` interface:

```powershell
.\windust.exe
```

- Switch tabs with `Tab` / `Shift+Tab` or `1`–`4`.
- Toggle profiles/items in Tab 1 (`Space`), export a `profile.toml` with `e`.
- Preview dry-run plan & pre-flight checks in Tab 2 (`p` to refresh, `a` to apply).
- Inspect/fix drift in Tab 3 (`d` to refresh, `f` to fix).
- Inspect/revert journal history in Tab 4 (`r` to rollback).
- Quit cleanly with `q` or `Esc`.

### 7. Test the Native Dark GUI (`windust-gui.exe`)

When built with `--no-default-features --features wgpu` (for DX12/WARP inside Windows Sandbox) or default `glow` (on a real GPU / vGPU VM), launch the GUI directly:

```powershell
.\windust-gui.exe
```

Verify:
- Opens cleanly at `960x620` (minimum `760x500`) with no black console window attached.
- CPU usage settles to **0.0%** at idle in Task Manager.
- All 4 views (`Catalog`, `Plan & Apply`, `Doctor`, `Rollback`) operate via the background worker without freezing the window, and `Dry Run` + `profile.toml` export work without mutating the OS.
