<#
.SYNOPSIS
Extract a collector package ZIP and check its contents, hashes and build metadata.
.DESCRIPTION
Fails when a file is missing, unexpected or altered, or when the package was
built from another commit or for another target. This checks integrity only; the
hashes come from the package itself and do not authenticate its publisher.
Nothing in the package is executed. The extraction directory must be new.
#>
[CmdletBinding()]
param(
	[Parameter(Mandatory = $true)][string]$Archive,
	[Parameter(Mandatory = $true)][string]$ExtractTo,
	[Parameter(Mandatory = $true)][string]$ExpectedRevision,
	[string]$ExpectedTarget = 'x86_64-pc-windows-msvc'
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$PackageFiles = @('COLLECTOR-RECOVERY.md', 'COLLECTOR.md', 'DIRECT-TLS.md', 'SHA256SUMS', 'build.json', 'eddington.exe')

function Assert-SameNames([string[]]$Expected, [string[]]$Actual, [string]$Subject) {
	$Missing = @($Expected | Where-Object { $Actual -cnotcontains $_ })
	$Unexpected = @($Actual | Where-Object { $Expected -cnotcontains $_ })
	if ($Missing.Count) { throw "$Subject is missing: $($Missing -join ', ')" }
	if ($Unexpected.Count) { throw "$Subject has unexpected entries: $($Unexpected -join ', ')" }
	if ($Actual.Count -ne $Expected.Count) { throw "$Subject has duplicate entries." }
}

if ($ExpectedRevision -cnotmatch '^[0-9a-f]{40}$') { throw 'Expected revision must be a full commit SHA.' }
if (-not (Test-Path -LiteralPath $Archive -PathType Leaf)) { throw "Package ZIP not found: $Archive" }
if (Test-Path -LiteralPath $ExtractTo) { throw 'Extraction directory already exists.' }
Expand-Archive -LiteralPath $Archive -DestinationPath $ExtractTo

$Entries = @(Get-ChildItem -LiteralPath $ExtractTo -Force)
$Directories = @($Entries | Where-Object { $_.PSIsContainer } | ForEach-Object { $_.Name })
if ($Directories.Count) { throw "Package has unexpected directories: $($Directories -join ', ')" }
Assert-SameNames $PackageFiles @($Entries | ForEach-Object { $_.Name }) 'Package'

$Hashes = @(Get-Content -LiteralPath (Join-Path $ExtractTo 'SHA256SUMS') | ForEach-Object {
	if ($_ -cnotmatch '^([0-9a-f]{64})  (.+)$') { throw "Malformed SHA256SUMS line: $_" }
	[pscustomobject]@{ Name = $Matches[2]; Sha256 = $Matches[1] }
})
$HashedFiles = @($PackageFiles | Where-Object { $_ -cne 'SHA256SUMS' })
Assert-SameNames $HashedFiles @($Hashes | ForEach-Object { $_.Name }) 'SHA256SUMS'
foreach ($Entry in $Hashes) {
	$Actual = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $ExtractTo $Entry.Name)).Hash.ToLowerInvariant()
	if ($Actual -cne $Entry.Sha256) { throw "SHA-256 mismatch: $($Entry.Name)" }
}

$Build = Get-Content -Raw -LiteralPath (Join-Path $ExtractTo 'build.json') | ConvertFrom-Json
if ($Build.source_revision -cne $ExpectedRevision) {
	throw "Package source revision is $($Build.source_revision), expected $ExpectedRevision."
}
if ($Build.target -cne $ExpectedTarget) { throw "Package target is $($Build.target), expected $ExpectedTarget." }
Write-Output "Verified collector package for $ExpectedTarget from $ExpectedRevision."
