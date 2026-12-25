# Windows collector package

Each push to `main` builds the collector for Windows x64 in the
`windows-collector` job of [Eddington CI](../.github/workflows/ci.yml). When that
job's checks pass, it publishes the package as a GitHub Actions artifact. You do
not need Rust, Visual Studio or a source checkout to use it.

The package contains only the collector build of `eddington.exe`, its
documentation (`COLLECTOR.md`, `COLLECTOR-RECOVERY.md`, `DIRECT-TLS.md`), the
build metadata (`build.json`) and `SHA256SUMS`. It has no installer, credentials
or automatic update.

## Download

1. Sign in to GitHub. GitHub requires an account to download artifacts, even from
   a public repository.
2. Open the [successful CI runs on `main`](https://github.com/rye/edda/actions/workflows/ci.yml?query=branch%3Amain+event%3Apush+is%3Asuccess)
   and choose the newest one.
3. Under **Artifacts**, download `eddington-collector-windows-x64-<commit>`. The
   name ends with the full SHA of the commit it was built from.
4. Extract the ZIP into a new folder.

Or use the GitHub CLI, which extracts the files into the folder you name:

```powershell
gh run download <run-id> --repo rye/edda `
  --name eddington-collector-windows-x64-<commit> --dir collector-download
```

Artifacts expire after 90 days. A run can lack one: pull requests and the merge
queue build and check the package but never publish it, and GitHub skips a queued
`main` run when a newer push replaces it. Pick another `main` run in that case.

## Verify

In PowerShell, change to the folder that contains `eddington.exe` and compare
every file with its recorded hash:

```powershell
Get-Content SHA256SUMS | ForEach-Object {
	$Hash, $Name = $_ -split '  ', 2
	if ((Get-FileHash -Algorithm SHA256 -LiteralPath $Name).Hash -ne $Hash) { throw "Mismatch: $Name" }
	"OK $Name"
}
(Get-Content -Raw build.json | ConvertFrom-Json).source_revision
```

Expect five `OK` lines, for every file except `SHA256SUMS` itself. The last line
must equal the commit in the artifact name and the commit shown on the CI run.
Then check that the executable starts:

```powershell
.\eddington.exe collector --help
.\eddington.exe collector-admin --help
```

If Windows reports that `VCRUNTIME140.dll` is missing, install the x64
[Microsoft Visual C++ Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist).

These steps are an integrity check: they find a damaged, incomplete or mixed-up
download. They do not authenticate the publisher. Anyone who can alter the
package can also alter `SHA256SUMS` and `build.json`, and `eddington.exe` has no
code signature, so Windows may warn about an unknown publisher. The evidence of
origin is that you downloaded the artifact over HTTPS from a `main` run in the
`rye/edda` repository. Do not rely on the hashes for a copy from anywhere else.

## Before replacing an installation

CI covers the native build, the collector library tests, the package contents and
both help commands. It does not cover credentials, TLS, delivery to a server,
crash or power-loss recovery, file permissions, long outages or the effect on
game performance. Check credentials, TLS and receipt by your own server before
you replace a working installation, and keep its collector state directory. See
[direct TLS](DIRECT-TLS.md) and [collector recovery](COLLECTOR-RECOVERY.md).

## Build locally

To build the same package from a checkout, use a Windows x64 machine with Rust,
the `x86_64-pc-windows-msvc` target and the Visual Studio C++ build tools:

```powershell
.\scripts\package-windows-collector.ps1 -OutputDirectory "$env:TEMP\eddington-collector"
.\scripts\verify-windows-collector-package.ps1 `
  -Archive "$env:TEMP\eddington-collector.zip" `
  -ExtractTo "$env:TEMP\eddington-collector-verified" `
  -ExpectedRevision (git rev-parse HEAD)
```

The first script builds with `Cargo.lock`, runs the collector library tests and
writes a folder and a ZIP. Cargo may download dependencies. The second extracts
the ZIP and fails on missing, unexpected or altered files, or another source
revision or target. Both refuse existing output paths. Neither installs or starts
a collector, reads credentials, journals or state, or changes certificate trust.
CI runs the same two scripts.

`scripts/test-windows-collector-package.ps1` tests the verification with synthetic
packages. It needs PowerShell but no build.
