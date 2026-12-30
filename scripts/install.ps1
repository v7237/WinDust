#Requires -Version 5.1
<#
.SYNOPSIS
    Safe user-level installer for WinDust (windust.exe and windust-gui.exe).

.DESCRIPTION
    Downloads the latest (or a specified) WinDust GitHub Release into an isolated temporary
    staging directory, strictly verifies the SHA-256 checksum of every downloaded binary
    against SHA256SUMS.txt (or per-binary .sha256 files) via Get-FileHash BEFORE copying
    anything to %LOCALAPPDATA%\WinDust\bin.

    - Requires NO Administrator privileges (no UAC).
    - NEVER modifies the Machine/system PATH (only optionally updates the current user's PATH).
    - Aborts cleanly and deletes all temporary files on any checksum mismatch or missing hash.

.PARAMETER Version
    Optional release tag to install (for example: v0.2.0). Defaults to the latest GitHub Release.

.PARAMETER InstallDir
    Destination directory for verified binaries. Defaults to %LOCALAPPDATA%\WinDust\bin.

.PARAMETER AddToPath
    Add the install directory to the current user's PATH without prompting interactively.

.PARAMETER SkipPath
    Skip modifying the user's PATH and do not prompt.

.EXAMPLE
    .\scripts\install.ps1

.EXAMPLE
    .\scripts\install.ps1 -Version v0.2.0 -AddToPath

.EXAMPLE
    irm https://raw.githubusercontent.com/v7237/WinDust/main/scripts/install.ps1 | iex
#>
[CmdletBinding()]
param(
    [string]$Version = "",
    [string]$InstallDir = "",
    [switch]$AddToPath,
    [switch]$SkipPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Ensure TLS 1.2 is enabled on Windows PowerShell 5.1
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = 'v7237/WinDust'
$RequiredBinaries = @('windust.exe', 'windust-gui.exe')
$UserAgent = 'WinDust-Installer/0.2'

function Assert-AllowedGitHubUrl {
    param([Parameter(Mandatory = $true)][string]$Url)

    $uri = $null
    if (-not [System.Uri]::TryCreate($Url, [System.UriKind]::Absolute, [ref]$uri)) {
        throw "Invalid URL: $Url"
    }
    if ($uri.Scheme -ne 'https') {
        throw "Refused non-HTTPS URL: $Url"
    }
    $hostLower = $uri.Host.ToLowerInvariant()
    $allowed = (
        $hostLower -eq 'github.com' -or
        $hostLower -eq 'api.github.com' -or
        $hostLower -eq 'githubusercontent.com' -or
        $hostLower.EndsWith('.githubusercontent.com')
    )
    if (-not $allowed) {
        throw "Refused download from untrusted host '$($uri.Host)': $Url"
    }
}

function Parse-ChecksumMap {
    param(
        [Parameter(Mandatory = $true)][string]$Content,
        [string]$SingleFileName = ""
    )

    $map = @{}
    foreach ($rawLine in ($Content -split "`r?`n")) {
        $line = $rawLine.Trim()
        if ([string]::IsNullOrWhiteSpace($line) -or $line.StartsWith('#')) {
            continue
        }

        # Format 1: "<64-hex>  <filename>" or "<64-hex> *<filename>" (sha256sum / GNU / GitHub)
        if ($line -match '^([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
            $hash = $Matches[1].ToLowerInvariant()
            $name = [System.IO.Path]::GetFileName($Matches[2].Trim())
            if (-not [string]::IsNullOrWhiteSpace($name)) {
                $map[$name.ToLowerInvariant()] = $hash
            }
            continue
        }

        # Format 2: Bare "<64-hex>" inside a per-binary "<name>.sha256" file
        if (-not [string]::IsNullOrWhiteSpace($SingleFileName) -and $line -match '^([0-9a-fA-F]{64})$') {
            $map[$SingleFileName.ToLowerInvariant()] = $Matches[1].ToLowerInvariant()
            continue
        }
    }
    return $map
}

function Normalize-PathEntry {
    param([string]$Entry)
    if ([string]::IsNullOrWhiteSpace($Entry)) {
        return ""
    }
    return $Entry.Trim().TrimEnd('\')
}

function Add-UserPathEntry {
    param([Parameter(Mandatory = $true)][string]$Directory)

    $normalizedTarget = Normalize-PathEntry -Entry $Directory
    $currentUserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $entries = @()
    if (-not [string]::IsNullOrWhiteSpace($currentUserPath)) {
        $entries = @($currentUserPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    }

    foreach ($entry in $entries) {
        if ((Normalize-PathEntry -Entry $entry).Equals($normalizedTarget, [System.StringComparison]::OrdinalIgnoreCase)) {
            Write-Host "User PATH already contains $Directory" -ForegroundColor DarkGray
            return
        }
    }

    $newUserPath = if ($entries.Count -gt 0) {
        ($entries + $Directory) -join ';'
    } else {
        $Directory
    }

    # Strictly User-level PATH only (no Admin / no Machine PATH edits)
    [Environment]::SetEnvironmentVariable('Path', $newUserPath, 'User')

    # Also update current terminal session PATH so `windust` works immediately
    $sessionEntries = @()
    if (-not [string]::IsNullOrWhiteSpace($env:PATH)) {
        $sessionEntries = @($env:PATH -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    }
    $inSession = $false
    foreach ($entry in $sessionEntries) {
        if ((Normalize-PathEntry -Entry $entry).Equals($normalizedTarget, [System.StringComparison]::OrdinalIgnoreCase)) {
            $inSession = $true
            break
        }
    }
    if (-not $inSession) {
        $env:PATH = if ([string]::IsNullOrWhiteSpace($env:PATH)) { $Directory } else { "$Directory;$env:PATH" }
    }

    Write-Host "Added $Directory to your User PATH." -ForegroundColor Green
    Write-Host "Open a new terminal if another shell does not pick up the updated PATH immediately." -ForegroundColor DarkGray
}

if ($AddToPath -and $SkipPath) {
    throw "Cannot specify both -AddToPath and -SkipPath."
}

# Resolve user-level destination directory (%LOCALAPPDATA%\WinDust\bin)
if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        throw "LOCALAPPDATA environment variable is not set; specify -InstallDir explicitly."
    }
    $InstallDir = Join-Path $env:LOCALAPPDATA "WinDust\bin"
}

# Validate optional -Version tag
if (-not [string]::IsNullOrWhiteSpace($Version)) {
    $Version = $Version.Trim()
    if ($Version -notmatch '^[A-Za-z0-9._-]+$') {
        throw "Invalid -Version tag '$Version'. Expected a release tag like 'v0.2.0'."
    }
}

$apiUrl = if ([string]::IsNullOrWhiteSpace($Version)) {
    "https://api.github.com/repos/$Repo/releases/latest"
} else {
    "https://api.github.com/repos/$Repo/releases/tags/$Version"
}
Assert-AllowedGitHubUrl -Url $apiUrl

$apiHeaders = @{
    'User-Agent' = $UserAgent
    'Accept'     = 'application/vnd.github+json'
}
$downloadHeaders = @{
    'User-Agent' = $UserAgent
}

Write-Host "WinDust User-Level Installer (no Admin required)" -ForegroundColor Cyan
Write-Host "Querying GitHub Releases: $apiUrl" -ForegroundColor DarkGray

$release = Invoke-RestMethod -Uri $apiUrl -Headers $apiHeaders -TimeoutSec 30
if ($null -eq $release -or [string]::IsNullOrWhiteSpace($release.tag_name)) {
    throw "GitHub Releases API returned an invalid response."
}

$tag = $release.tag_name
$assets = if ($null -eq $release.assets) { @() } else { @($release.assets) }
if ($assets.Count -eq 0) {
    throw "Release '$tag' does not contain any downloadable assets."
}

Write-Host "Found release: $tag ($($assets.Count) assets)" -ForegroundColor White

$assetByName = @{}
foreach ($asset in $assets) {
    if (-not [string]::IsNullOrWhiteSpace($asset.name)) {
        $assetByName[$asset.name.ToLowerInvariant()] = $asset
    }
}

foreach ($bin in $RequiredBinaries) {
    if (-not $assetByName.ContainsKey($bin.ToLowerInvariant())) {
        throw "Release '$tag' is missing required binary asset '$bin'."
    }
}

# Locate checksum file: prefer SHA256SUMS.txt (or SHA256SUMS), else per-binary .sha256 fallback
$sumsAsset = $null
foreach ($candidate in @('sha256sums.txt', 'sha256sums')) {
    if ($assetByName.ContainsKey($candidate)) {
        $sumsAsset = $assetByName[$candidate]
        break
    }
}

$perFileShaAssets = @{}
if ($null -eq $sumsAsset) {
    foreach ($bin in $RequiredBinaries) {
        $shaName = "$bin.sha256".ToLowerInvariant()
        if ($assetByName.ContainsKey($shaName)) {
            $perFileShaAssets[$bin.ToLowerInvariant()] = $assetByName[$shaName]
        }
    }
    if ($perFileShaAssets.Count -ne $RequiredBinaries.Count) {
        throw "Release '$tag' is missing SHA256SUMS.txt and per-binary .sha256 checksum files. Refusing unverified install."
    }
}

$stagingDir = Join-Path ([System.IO.Path]::GetTempPath()) ("windust-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $stagingDir | Out-Null

try {
    $expectedHashes = @{}

    if ($null -ne $sumsAsset) {
        Assert-AllowedGitHubUrl -Url $sumsAsset.browser_download_url
        $sumsPath = Join-Path $stagingDir $sumsAsset.name
        Write-Host "Downloading checksums ($($sumsAsset.name))..." -ForegroundColor DarkGray
        Invoke-WebRequest -Uri $sumsAsset.browser_download_url -OutFile $sumsPath -UseBasicParsing -Headers $downloadHeaders -TimeoutSec 60
        $sumsContent = Get-Content -LiteralPath $sumsPath -Raw
        if ([string]::IsNullOrWhiteSpace($sumsContent)) {
            throw "Downloaded checksum file '$($sumsAsset.name)' is empty. Aborting."
        }
        $expectedHashes = Parse-ChecksumMap -Content $sumsContent
    } else {
        foreach ($bin in $RequiredBinaries) {
            $shaAsset = $perFileShaAssets[$bin.ToLowerInvariant()]
            Assert-AllowedGitHubUrl -Url $shaAsset.browser_download_url
            $shaPath = Join-Path $stagingDir $shaAsset.name
            Write-Host "Downloading checksum ($($shaAsset.name))..." -ForegroundColor DarkGray
            Invoke-WebRequest -Uri $shaAsset.browser_download_url -OutFile $shaPath -UseBasicParsing -Headers $downloadHeaders -TimeoutSec 60
            $shaContent = Get-Content -LiteralPath $shaPath -Raw
            if ([string]::IsNullOrWhiteSpace($shaContent)) {
                throw "Downloaded checksum file '$($shaAsset.name)' is empty. Aborting."
            }
            $parsed = Parse-ChecksumMap -Content $shaContent -SingleFileName $bin
            foreach ($k in $parsed.Keys) {
                $expectedHashes[$k] = $parsed[$k]
            }
        }
    }

    # Verify every required binary has a valid 64-hex expected SHA-256 BEFORE downloading binaries
    foreach ($bin in $RequiredBinaries) {
        $key = $bin.ToLowerInvariant()
        if (-not $expectedHashes.ContainsKey($key) -or $expectedHashes[$key] -notmatch '^[0-9a-f]{64}$') {
            throw "Checksum file for release '$tag' does not contain a valid SHA-256 entry for '$bin'. Aborting."
        }
    }

    $stagedFiles = @{}
    foreach ($bin in $RequiredBinaries) {
        $asset = $assetByName[$bin.ToLowerInvariant()]
        Assert-AllowedGitHubUrl -Url $asset.browser_download_url
        $stagedPath = Join-Path $stagingDir $bin
        Write-Host "Downloading $bin..." -ForegroundColor DarkGray
        Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $stagedPath -UseBasicParsing -Headers $downloadHeaders -TimeoutSec 120

        $actualHash = (Get-FileHash -LiteralPath $stagedPath -Algorithm SHA256).Hash.ToLowerInvariant()
        $expectedHash = $expectedHashes[$bin.ToLowerInvariant()]
        if ($actualHash -ne $expectedHash) {
            throw "SHA-256 verification FAILED for '$bin'! Expected $expectedHash, got $actualHash. Aborted with 0 files installed."
        }

        Write-Host "  [OK] $bin SHA-256 verified ($actualHash)" -ForegroundColor Green
        $stagedFiles[$bin] = $stagedPath
    }

    # Only copy to destination AFTER every binary has passed strict SHA-256 verification
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    foreach ($bin in $RequiredBinaries) {
        $destPath = Join-Path $InstallDir $bin
        Copy-Item -LiteralPath $stagedFiles[$bin] -Destination $destPath -Force
    }

    Write-Host ""
    Write-Host "Installed WinDust $tag to $InstallDir" -ForegroundColor Green
    Write-Host "  - $(Join-Path $InstallDir 'windust.exe')" -ForegroundColor White
    Write-Host "  - $(Join-Path $InstallDir 'windust-gui.exe')" -ForegroundColor White

    # Optional User-level PATH update (never Machine PATH, never requires Admin)
    if ($AddToPath) {
        Add-UserPathEntry -Directory $InstallDir
    } elseif (-not $SkipPath) {
        $currentUserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $alreadyInPath = $false
        if (-not [string]::IsNullOrWhiteSpace($currentUserPath)) {
            $normalizedTarget = Normalize-PathEntry -Entry $InstallDir
            foreach ($entry in ($currentUserPath -split ';')) {
                if ((Normalize-PathEntry -Entry $entry).Equals($normalizedTarget, [System.StringComparison]::OrdinalIgnoreCase)) {
                    $alreadyInPath = $true
                    break
                }
            }
        }

        if (-not $alreadyInPath) {
            $reply = 'n'
            try {
                $reply = Read-Host "Add '$InstallDir' to your User PATH (no Admin required)? [y/N]"
            } catch {
                $reply = 'n'
            }
            if ($reply -match '^(y|yes)$') {
                Add-UserPathEntry -Directory $InstallDir
            } else {
                Write-Host "Skipped User PATH update. You can run WinDust directly from '$InstallDir'." -ForegroundColor DarkGray
            }
        } else {
            Write-Host "User PATH already includes $InstallDir" -ForegroundColor DarkGray
        }
    }
} finally {
    if (Test-Path -LiteralPath $stagingDir) {
        Remove-Item -LiteralPath $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
