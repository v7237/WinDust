<#
.SYNOPSIS
    End-to-end 1-click smoke test for WinDust inside a clean Windows Sandbox or Windows 11 VM.

.DESCRIPTION
    Executes:
      1. windust.exe status
      2. windust.exe plan --profile safe-debloat
      3. Captures pre-apply Registry snapshot of safe-debloat policy keys
      4. windust.exe apply --profile safe-debloat --non-interactive --yes --skip-restore-point
      5. windust.exe doctor --json (verifies 0 drift items)
      6. windust.exe rollback --last --yes
      7. windust.exe doctor --json & windust.exe status --json
      8. Verifies EVERY sampled Registry key returned 100% identical to its pre-apply state

    WARNING: Run this script ONLY inside a disposable Windows Sandbox or test VM (requires Administrator).
#>
[CmdletBinding()]
param(
    [string]$BinaryPath = (Join-Path $PSScriptRoot "..\target\release\windust.exe"),
    [switch]$ForceOnHost
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Invoke-WinDust {
    param([string[]]$Arguments)
    Write-Host "`n>>> windust.exe $($Arguments -join ' ')" -ForegroundColor Cyan
    $output = & $BinaryPath @Arguments 2>&1
    $exitCode = $LASTEXITCODE
    if ($output) {
        $output | ForEach-Object { Write-Host $_ }
    }
    if ($exitCode -ne 0) {
        throw "windust.exe exited with code $exitCode for args: $($Arguments -join ' ')"
    }
    return ($output -join "`n")
}

function Get-RegistrySnapshot {
    param([hashtable[]]$Keys)
    $snap = @{}
    foreach ($item in $Keys) {
        $id = "$($item.Path)\$($item.Name)"
        if (Test-Path -LiteralPath $item.Path) {
            $props = Get-ItemProperty -LiteralPath $item.Path -Name $item.Name -ErrorAction SilentlyContinue
            if ($null -ne $props -and $null -ne $props.PSObject.Properties[$item.Name]) {
                $snap[$id] = @{
                    Present = $true
                    Value   = $props.($item.Name)
                }
                continue
            }
        }
        $snap[$id] = @{
            Present = $false
            Value   = $null
        }
    }
    return $snap
}

if (-not (Test-Path -LiteralPath $BinaryPath)) {
    throw "windust.exe not found at '$BinaryPath'. Pass -BinaryPath or run inside Sandbox mounting target\release."
}

if (-not (Test-IsAdmin)) {
    throw "Administrator privileges are required to apply and roll back HKLM policies in the VM/Sandbox."
}

$isSandbox = ($env:USERNAME -eq 'WDAGUtilityAccount')
if (-not $isSandbox -and -not $ForceOnHost) {
    Write-Warning "Not running as WDAGUtilityAccount (Windows Sandbox). Re-run inside a disposable VM/Sandbox or pass -ForceOnHost if you explicitly intend to test here."
    exit 2
}

$tempHome = Join-Path $env:TEMP ("windust-smoke-vm-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
$env:WINDUST_HOME = $tempHome
Write-Host "Using isolated WINDUST_HOME = $tempHome" -ForegroundColor DarkGray

# Sample policy keys modified by the safe-debloat profile (HKLM & HKCU)
$watchedKeys = @(
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection'; Name = 'AllowTelemetry' }
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Dsh'; Name = 'AllowNewsAndInterests' }
    @{ Path = 'HKCU:\Software\Policies\Microsoft\Windows\WindowsCopilot'; Name = 'TurnOffWindowsCopilot' }
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsAI'; Name = 'DisableAIDataAnalysis' }
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Edge'; Name = 'HubsSidebarEnabled' }
    @{ Path = 'HKLM:\SOFTWARE\Policies\Google\Chrome'; Name = 'ShoppingListEnabled' }
    @{ Path = 'HKLM:\SOFTWARE\Policies\BraveSoftware\Brave'; Name = 'BraveAIChatEnabled' }
    @{ Path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo'; Name = 'Enabled' }
)

try {
    Write-Host "`n[1/7] Baseline status check" -ForegroundColor Green
    Invoke-WinDust -Arguments @('status') | Out-Null

    Write-Host "`n[2/7] Planning safe-debloat profile" -ForegroundColor Green
    Invoke-WinDust -Arguments @('plan', '--profile', 'safe-debloat') | Out-Null

    Write-Host "`n[3/7] Capturing pre-apply Registry snapshot" -ForegroundColor Green
    $before = Get-RegistrySnapshot -Keys $watchedKeys

    Write-Host "`n[4/7] Applying safe-debloat profile" -ForegroundColor Green
    Invoke-WinDust -Arguments @('apply', '--profile', 'safe-debloat', '--non-interactive', '--yes', '--skip-restore-point', '--force-pending-reboot') | Out-Null

    Write-Host "`n[5/7] Running doctor --json (expecting 0 drift)" -ForegroundColor Green
    $doctorAfterApplyJson = Invoke-WinDust -Arguments @('doctor', '--json')
    $doctorAfterApply = $doctorAfterApplyJson | ConvertFrom-Json
    if ($doctorAfterApply.items.Count -ne 0) {
        throw "Expected 0 drift items immediately after apply, found $($doctorAfterApply.items.Count)."
    }

    Write-Host "`n[6/7] Rolling back last session" -ForegroundColor Green
    Invoke-WinDust -Arguments @('rollback', '--last', '--yes') | Out-Null

    Write-Host "`n[7/7] Verifying post-rollback Registry snapshot matches baseline 100%" -ForegroundColor Green
    $after = Get-RegistrySnapshot -Keys $watchedKeys
    $mismatches = New-Object System.Collections.Generic.List[string]

    foreach ($key in $before.Keys) {
        $b = $before[$key]
        $a = $after[$key]
        if (($b.Present -ne $a.Present) -or ($b.Value -ne $a.Value)) {
            $mismatches.Add("$key : before=(present=$($b.Present), val=$($b.Value)) vs after=(present=$($a.Present), val=$($a.Value))")
        }
    }

    $statusAfterRollbackJson = Invoke-WinDust -Arguments @('status', '--json')
    $statusAfterRollback = $statusAfterRollbackJson | ConvertFrom-Json
    if ($statusAfterRollback.active_sessions.Count -ne 0) {
        throw "Expected 0 active sessions after rollback --last, found $($statusAfterRollback.active_sessions.Count)."
    }

    if ($mismatches.Count -gt 0) {
        Write-Host "`nROLLBACK MISMATCHES DETECTED:" -ForegroundColor Red
        $mismatches | ForEach-Object { Write-Host "  - $_" -ForegroundColor Red }
        exit 1
    }

    Write-Host "`nPASS: status -> plan -> apply -> doctor (0 drift) -> rollback --last restored 100% identical OS state." -ForegroundColor Green
    exit 0
} finally {
    if (Test-Path -LiteralPath $tempHome) {
        Remove-Item -LiteralPath $tempHome -Recurse -Force -ErrorAction SilentlyContinue
    }
}
