<#
.SYNOPSIS
    Maintainer helper to generate Ed25519 keys, sign catalog.toml, and verify catalog.toml.sig.

.DESCRIPTION
    Wraps `cargo run -p windust-catalog --bin windust-sign-catalog -- ...` so maintainers can:
    - Generate a fresh 256-bit Ed25519 release signing keypair (`keygen`)
    - Strictly validate and sign `crates/catalog/catalog.toml` into `catalog.toml.sig` (`sign`)
    - Strictly verify a detached `catalog.toml.sig` against a Base64 public key (`verify`)

    Keep private signing keys strictly offline and NEVER commit them to Git.

.PARAMETER Action
    Operation to execute: `keygen`, `sign`, or `verify`.

.PARAMETER CatalogPath
    Path to `catalog.toml` (defaults to `crates/catalog/catalog.toml` for `sign` and `verify`).

.PARAMETER KeyPath
    Path to the Base64-encoded 32-byte Ed25519 private signing key (required for `sign`).

.PARAMETER KeyId
    Signing key identifier (defaults to `windust-catalog-2026-v1`).

.PARAMETER OutPath
    Output path for `catalog.toml.sig` (defaults to `<CatalogPath>.sig` for `sign`).

.PARAMETER OutKeyPath
    Optional output path to save the generated private key during `keygen`.

.PARAMETER OutPubPath
    Optional output path to save the generated public key during `keygen`.

.PARAMETER SigPath
    Path to the detached `catalog.toml.sig` envelope (defaults to `<CatalogPath>.sig` for `verify`).

.PARAMETER PubKey
    Base64-encoded 32-byte Ed25519 verifying public key (required for `verify`).

.PARAMETER Force
    Overwrite existing output key files during `keygen`.

.EXAMPLE
    .\scripts\sign-catalog.ps1 -Action keygen -OutKeyPath C:\secure\windust-catalog.key -OutPubPath C:\secure\windust-catalog.pub

.EXAMPLE
    .\scripts\sign-catalog.ps1 -Action sign -KeyPath C:\secure\windust-catalog.key -KeyId windust-catalog-2026-v1

.EXAMPLE
    .\scripts\sign-catalog.ps1 -Action verify -PubKey "<BASE64_PUBLIC_KEY>"
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('keygen', 'sign', 'verify')]
    [string]$Action,

    [string]$CatalogPath = "",
    [string]$KeyPath = "",
    [string]$KeyId = "windust-catalog-2026-v1",
    [string]$OutPath = "",
    [string]$OutKeyPath = "",
    [string]$OutPubPath = "",
    [string]$SigPath = "",
    [string]$PubKey = "",
    [switch]$Force
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$scriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
$repoRoot = Split-Path -Parent $scriptDir

if ([string]::IsNullOrWhiteSpace($CatalogPath)) {
    $CatalogPath = Join-Path $repoRoot "crates\catalog\catalog.toml"
}

$toolArgs = New-Object System.Collections.Generic.List[string]
$toolArgs.Add($Action)

switch ($Action) {
    'keygen' {
        if (-not [string]::IsNullOrWhiteSpace($KeyId)) {
            $toolArgs.Add('--key-id')
            $toolArgs.Add($KeyId)
        }
        if (-not [string]::IsNullOrWhiteSpace($OutKeyPath)) {
            $toolArgs.Add('--out-key')
            $toolArgs.Add($OutKeyPath)
        }
        if (-not [string]::IsNullOrWhiteSpace($OutPubPath)) {
            $toolArgs.Add('--out-pub')
            $toolArgs.Add($OutPubPath)
        }
        if ($Force) {
            $toolArgs.Add('--force')
        }
    }
    'sign' {
        if ([string]::IsNullOrWhiteSpace($KeyPath)) {
            throw "Action 'sign' requires -KeyPath <path-to-private-key>."
        }
        if ([string]::IsNullOrWhiteSpace($OutPath)) {
            $OutPath = "$CatalogPath.sig"
        }
        $toolArgs.Add('--catalog')
        $toolArgs.Add($CatalogPath)
        $toolArgs.Add('--key')
        $toolArgs.Add($KeyPath)
        $toolArgs.Add('--key-id')
        $toolArgs.Add($KeyId)
        $toolArgs.Add('--out')
        $toolArgs.Add($OutPath)
    }
    'verify' {
        if ([string]::IsNullOrWhiteSpace($PubKey)) {
            throw "Action 'verify' requires -PubKey <base64-public-key>."
        }
        if ([string]::IsNullOrWhiteSpace($SigPath)) {
            $SigPath = "$CatalogPath.sig"
        }
        $toolArgs.Add('--catalog')
        $toolArgs.Add($CatalogPath)
        $toolArgs.Add('--sig')
        $toolArgs.Add($SigPath)
        $toolArgs.Add('--pubkey')
        $toolArgs.Add($PubKey)
    }
}

Push-Location $repoRoot
try {
    & cargo run -p windust-catalog --bin windust-sign-catalog -- @toolArgs
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
