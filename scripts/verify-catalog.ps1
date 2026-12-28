<#
.SYNOPSIS
    Verifies all GitHub Release entries in crates/catalog/catalog.toml.

.DESCRIPTION
    Parses every [[apps]] entry with a [apps.github_release] table in catalog.toml,
    enforces that URLs strictly start with https://github.com/<owner>/<name>/releases/download/,
    downloads each release asset to a temporary directory, computes its SHA-256 hash,
    and verifies it matches the pinned sha256 in catalog.toml.

    With -PrintLatest, also queries the GitHub Releases API for each repository to show
    the latest release tag for comparison.

.PARAMETER CatalogPath
    Path to catalog.toml (defaults to ../crates/catalog/catalog.toml relative to this script).

.PARAMETER PrintLatest
    Query the GitHub API for the latest release tag of each repo and report available updates.

.EXAMPLE
    .\scripts\verify-catalog.ps1

.EXAMPLE
    .\scripts\verify-catalog.ps1 -PrintLatest
#>
[CmdletBinding()]
param(
    [string]$CatalogPath = "",
    [switch]$PrintLatest
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($CatalogPath)) {
    $scriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
    $CatalogPath = Join-Path (Split-Path -Parent $scriptDir) "crates\catalog\catalog.toml"
}

if (-not (Test-Path -LiteralPath $CatalogPath)) {
    throw "Catalog file not found: $CatalogPath"
}

$lines = Get-Content -LiteralPath $CatalogPath
$entries = New-Object System.Collections.Generic.List[object]

$inApp = $false
$inGitHub = $false
$currentId = $null
$current = @{}

function Commit-Entry {
    param([string]$AppId, [hashtable]$Data, $List)
    if ($Data.Count -gt 0) {
        $List.Add([PSCustomObject]@{
            Id           = $AppId
            Repo         = $Data['repo']
            Tag          = $Data['tag']
            Url          = $Data['url']
            Sha256       = $Data['sha256']
            InstallKind  = $Data['install_kind']
            Executable   = $Data['executable']
        })
    }
}

foreach ($rawLine in $lines) {
    $line = $rawLine.Trim()
    if ($line -eq '' -or $line.StartsWith('#')) {
        continue
    }

    if ($line -eq '[[apps]]') {
        if ($inGitHub) {
            Commit-Entry -AppId $currentId -Data $current -List $entries
            $current = @{}
            $inGitHub = $false
        }
        $inApp = $true
        $currentId = $null
        continue
    }

    if ($line.StartsWith('[')) {
        if ($inGitHub) {
            Commit-Entry -AppId $currentId -Data $current -List $entries
            $current = @{}
            $inGitHub = $false
        }
        if ($line -eq '[apps.github_release]') {
            $inGitHub = $true
        } elseif ($line.StartsWith('[[') -or -not $line.StartsWith('[apps.')) {
            $inApp = $false
        }
        continue
    }

    if ($inApp -and -not $inGitHub -and $line -match '^id\s*=\s*"([^"]+)"') {
        $currentId = $Matches[1]
        continue
    }

    if ($inGitHub -and $line -match '^([a-z0-9_]+)\s*=\s*"([^"]+)"') {
        $current[$Matches[1]] = $Matches[2]
    }
}

if ($inGitHub) {
    Commit-Entry -AppId $currentId -Data $current -List $entries
}

if ($entries.Count -eq 0) {
    Write-Warning "No [apps.github_release] entries found in $CatalogPath"
    exit 0
}

Write-Host "Verifying $($entries.Count) github_release entries in $CatalogPath ..." -ForegroundColor Cyan

$tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("windust-verify-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null

$headers = @{
    'User-Agent' = 'WinDust-Catalog-Verifier'
    'Accept'     = 'application/vnd.github+json'
}

$failures = 0

try {
    foreach ($entry in $entries) {
        Write-Host ""
        Write-Host "[$($entry.Id)] $($entry.Repo) @ $($entry.Tag)" -ForegroundColor White

        $expectedPrefix = "https://github.com/$($entry.Repo)/releases/download/"
        if (-not $entry.Url.StartsWith($expectedPrefix, [System.StringComparison]::Ordinal)) {
            Write-Host "  FAIL: URL does not start with $expectedPrefix" -ForegroundColor Red
            $failures++
            continue
        }

        if ($entry.Sha256 -notmatch '^[0-9a-fA-F]{64}$') {
            Write-Host "  FAIL: sha256 is not a valid 64-character hex string" -ForegroundColor Red
            $failures++
            continue
        }

        if ($PrintLatest) {
            try {
                $rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$($entry.Repo)/releases/latest" -Headers $headers -TimeoutSec 20
                if ($rel.tag_name -ne $entry.Tag) {
                    Write-Host "  INFO: newer release available on GitHub: $($rel.tag_name) (pinned: $($entry.Tag))" -ForegroundColor Yellow
                } else {
                    Write-Host "  INFO: up to date with latest release ($($rel.tag_name))" -ForegroundColor DarkGray
                }
            } catch {
                Write-Host "  WARN: could not query latest release API: $_" -ForegroundColor Yellow
            }
        }

        $fileName = [System.IO.Path]::GetFileName(([System.Uri]$entry.Url).AbsolutePath)
        $destPath = Join-Path $tmpDir "$($entry.Id)-$fileName"

        try {
            Invoke-WebRequest -Uri $entry.Url -OutFile $destPath -UseBasicParsing -Headers @{ 'User-Agent' = 'WinDust-Catalog-Verifier' }
            $actualHash = (Get-FileHash -LiteralPath $destPath -Algorithm SHA256).Hash.ToLowerInvariant()
            $expectedHash = $entry.Sha256.ToLowerInvariant()
            $sizeBytes = (Get-Item -LiteralPath $destPath).Length

            if ($actualHash -eq $expectedHash) {
                Write-Host "  OK  : SHA-256 verified ($sizeBytes bytes)" -ForegroundColor Green
                Write-Host "        $actualHash" -ForegroundColor DarkGray
            } else {
                Write-Host "  FAIL: SHA-256 MISMATCH ($sizeBytes bytes)" -ForegroundColor Red
                Write-Host "        expected: $expectedHash" -ForegroundColor Red
                Write-Host "        actual  : $actualHash" -ForegroundColor Red
                $failures++
            }
        } catch {
            Write-Host "  FAIL: download error: $_" -ForegroundColor Red
            $failures++
        } finally {
            if (Test-Path -LiteralPath $destPath) {
                Remove-Item -LiteralPath $destPath -Force -ErrorAction SilentlyContinue
            }
        }
    }
} finally {
    if (Test-Path -LiteralPath $tmpDir) {
        Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-Host ""
if ($failures -gt 0) {
    Write-Host "Verification FAILED with $failures error(s)." -ForegroundColor Red
    exit 1
}

Write-Host "All $($entries.Count) github_release entries verified successfully." -ForegroundColor Green
exit 0
