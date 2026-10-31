<#
.SYNOPSIS
Build and package the collector on Windows without installing or starting it.
.DESCRIPTION
Run from a source checkout with Rust and Visual Studio C++ build tools installed.
Cargo may download locked dependencies. No credential, journal or collector state
is read or included. Output directories must be new.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OutputDirectory,
    [string]$Target = 'x86_64-pc-windows-msvc'
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:OS -ne 'Windows_NT') { throw 'Run this build on Windows.' }
if ($Target -notin @('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')) {
    throw 'Choose a supported Windows MSVC target.'
}
$Repository = Split-Path -Parent $PSScriptRoot
$Output = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $Output) { throw 'Output directory already exists.' }
if (Test-Path -LiteralPath "$Output.zip") { throw 'Output ZIP already exists.' }
Push-Location $Repository
try {
    $MetadataText = & cargo metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    $Metadata = $MetadataText | ConvertFrom-Json
    $Compiler = & rustc -vV
    if ($LASTEXITCODE -ne 0) { throw 'Rust compiler is unavailable.' }
    $SourceRevision = 'unrecorded'
    if (Test-Path -LiteralPath (Join-Path $Repository 'SOURCE-REVISION.txt')) {
        $SourceRevision = (Get-Content -Raw -LiteralPath (Join-Path $Repository 'SOURCE-REVISION.txt')).Trim()
    } elseif ((Test-Path -LiteralPath (Join-Path $Repository '.git')) -and (Get-Command git -ErrorAction SilentlyContinue)) {
        $SourceRevision = & git rev-parse HEAD
        if ($LASTEXITCODE -ne 0) { throw 'Cannot identify source revision.' }
    }
    & cargo build --locked --release --target $Target -p edda-collector --bins
    if ($LASTEXITCODE -ne 0) { throw 'Collector build failed; check target and MSVC build tools.' }
    & cargo test --locked --target $Target -p edda-collector --lib
    if ($LASTEXITCODE -ne 0) { throw 'Native collector unit tests failed.' }
    $BinaryDirectory = Join-Path $Metadata.target_directory "$Target/release"
    New-Item -ItemType Directory -Path $Output | Out-Null
    foreach ($Name in @('edda-collector.exe', 'edda-collector-admin.exe')) {
        Copy-Item -LiteralPath (Join-Path $BinaryDirectory $Name) -Destination $Output
    }
    Copy-Item -LiteralPath (Join-Path $Repository 'apps/edda-collector/README.md') -Destination (Join-Path $Output 'COLLECTOR.md')
    Copy-Item -LiteralPath (Join-Path $Repository 'docs/DIRECT-TLS.md') -Destination $Output
    Copy-Item -LiteralPath (Join-Path $Repository 'docs/COLLECTOR-RECOVERY.md') -Destination $Output
    $Build = [ordered]@{
        target = $Target
        source_revision = $SourceRevision
        built_at_utc = [DateTime]::UtcNow.ToString('o')
        rustc = @($Compiler)
        cargo_lock_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $Repository 'Cargo.lock')).Hash.ToLowerInvariant()
        validation = 'Native collector library tests; not power-loss, ACL or live LAN acceptance'
        installed = $false
    }
    $Build | ConvertTo-Json -Depth 4 | Set-Content -Encoding UTF8 -LiteralPath (Join-Path $Output 'build.json')
    $Hashes = @(Get-ChildItem -LiteralPath $Output -File | Sort-Object Name | ForEach-Object {
        '{0}  {1}' -f (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash.ToLowerInvariant(), $_.Name
    })
    $Hashes | Set-Content -Encoding ASCII -LiteralPath (Join-Path $Output 'SHA256SUMS')
    Compress-Archive -Path (Join-Path $Output '*') -DestinationPath "$Output.zip"
    Write-Output "Built package: $Output.zip"
    Write-Output ('ZIP SHA256: ' + (Get-FileHash -Algorithm SHA256 -LiteralPath "$Output.zip").Hash.ToLowerInvariant())
} finally {
    Pop-Location
}
