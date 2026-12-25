<#
.SYNOPSIS
Check that package verification accepts a complete package and rejects damaged ones.
.DESCRIPTION
Uses synthetic files in a new temporary directory. Builds and executes nothing.
#>
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Verifier = Join-Path $PSScriptRoot 'verify-windows-collector-package.ps1'
$Revision = '0123456789abcdef0123456789abcdef01234567'
$Root = Join-Path ([IO.Path]::GetTempPath()) ('collector-package-test-' + [guid]::NewGuid())

function Write-Hashes([string]$Directory) {
	Get-ChildItem -LiteralPath $Directory -File | Where-Object { $_.Name -cne 'SHA256SUMS' } | ForEach-Object {
		'{0}  {1}' -f (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash.ToLowerInvariant(), $_.Name
	} | Set-Content -Encoding ASCII -LiteralPath (Join-Path $Directory 'SHA256SUMS')
}

# Returns the verifier's error, or an empty string when it accepts the package.
function Test-Package([string]$Name, [scriptblock]$Change) {
	$Case = Join-Path $Root $Name
	$Package = Join-Path $Case 'package'
	New-Item -ItemType Directory -Path $Package | Out-Null
	foreach ($File in 'eddington.exe', 'COLLECTOR.md', 'DIRECT-TLS.md', 'COLLECTOR-RECOVERY.md') {
		Set-Content -LiteralPath (Join-Path $Package $File) -Value "synthetic $File"
	}
	@{ source_revision = $Revision; target = 'x86_64-pc-windows-msvc' } | ConvertTo-Json |
		Set-Content -Encoding UTF8 -LiteralPath (Join-Path $Package 'build.json')
	Write-Hashes $Package
	& $Change $Package | Out-Null
	Compress-Archive -Path (Join-Path $Package '*') -DestinationPath "$Package.zip"
	try {
		& $Verifier -Archive "$Package.zip" -ExtractTo (Join-Path $Case 'extracted') -ExpectedRevision $Revision | Out-Null
		return ''
	} catch {
		return $_.Exception.Message
	}
}

$Cases = @(
	@{ Name = 'complete'; Expected = '^$'; Change = { } }
	@{ Name = 'missing-executable'; Expected = '^Package is missing: eddington\.exe$'; Change = {
		param($Package) Remove-Item -LiteralPath (Join-Path $Package 'eddington.exe'); Write-Hashes $Package } }
	@{ Name = 'missing-document'; Expected = '^Package is missing: COLLECTOR\.md$'; Change = {
		param($Package) Remove-Item -LiteralPath (Join-Path $Package 'COLLECTOR.md') } }
	@{ Name = 'missing-hashes'; Expected = '^Package is missing: SHA256SUMS$'; Change = {
		param($Package) Remove-Item -LiteralPath (Join-Path $Package 'SHA256SUMS') } }
	@{ Name = 'unexpected-file'; Expected = '^Package has unexpected entries: extra\.txt$'; Change = {
		param($Package) Set-Content -LiteralPath (Join-Path $Package 'extra.txt') -Value 'extra'; Write-Hashes $Package } }
	@{ Name = 'unexpected-directory'; Expected = '^Package has unexpected directories: extra$'; Change = {
		param($Package)
		$Extra = Join-Path $Package 'extra'
		New-Item -ItemType Directory -Path $Extra
		Set-Content -LiteralPath (Join-Path $Extra 'file.txt') -Value 'extra' } }
	@{ Name = 'unhashed-file'; Expected = '^SHA256SUMS is missing: eddington\.exe$'; Change = {
		param($Package)
		$Sums = Join-Path $Package 'SHA256SUMS'
		$Kept = @(Get-Content -LiteralPath $Sums | Where-Object { $_ -notmatch 'eddington\.exe$' })
		Set-Content -Encoding ASCII -LiteralPath $Sums -Value $Kept } }
	@{ Name = 'altered-executable'; Expected = '^SHA-256 mismatch: eddington\.exe$'; Change = {
		param($Package) Add-Content -LiteralPath (Join-Path $Package 'eddington.exe') -Value 'altered' } }
	@{ Name = 'other-revision'; Expected = '^Package source revision is unrecorded, expected '; Change = {
		param($Package)
		@{ source_revision = 'unrecorded'; target = 'x86_64-pc-windows-msvc' } | ConvertTo-Json |
			Set-Content -Encoding UTF8 -LiteralPath (Join-Path $Package 'build.json')
		Write-Hashes $Package } }
	@{ Name = 'other-target'; Expected = '^Package target is aarch64-pc-windows-msvc, expected '; Change = {
		param($Package)
		@{ source_revision = $Revision; target = 'aarch64-pc-windows-msvc' } | ConvertTo-Json |
			Set-Content -Encoding UTF8 -LiteralPath (Join-Path $Package 'build.json')
		Write-Hashes $Package } }
)
try {
	foreach ($Case in $Cases) {
		$Message = Test-Package $Case.Name $Case.Change
		if ($Message -cnotmatch $Case.Expected) { throw "$($Case.Name): unexpected result '$Message'" }
		Write-Output "ok $($Case.Name)"
	}
	$Message = ''
	try {
		& $Verifier -Archive (Join-Path $Root 'absent.zip') -ExtractTo (Join-Path $Root 'absent') -ExpectedRevision $Revision
	} catch { $Message = $_.Exception.Message }
	if ($Message -cnotmatch '^Package ZIP not found: ') { throw "absent-zip: unexpected result '$Message'" }
	Write-Output 'ok absent-zip'
} finally {
	if (Test-Path -LiteralPath $Root) { Remove-Item -Recurse -Force -LiteralPath $Root }
}
