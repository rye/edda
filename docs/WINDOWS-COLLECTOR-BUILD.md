# Windows collector release preparation

## Current preparation: 31 October 2026

The Mac still has no installed Windows Rust target or compatible linker. The
new `scripts/package-windows-collector.ps1` provides a native Windows build:

```powershell
powershell -File .\scripts\package-windows-collector.ps1 `
  -OutputDirectory "$env:TEMP\Eddington-collector-2026-10-31"
```

Run from the complete source bundle/checkout on a Windows x64 machine with Rust,
the `x86_64-pc-windows-msvc` target, and Visual Studio C++ build tools installed.
The command builds the collector-only `eddington.exe` release executable with `Cargo.lock`, runs native
collector library tests, and creates a ZIP with executable/document hashes,
compiler metadata and the lockfile digest. Existing output paths are refused.
Cargo may download dependencies. The script never installs or starts a collector,
reads credentials/journals/state, or changes certificate trust. Its execution on
Windows remains pending; a source ZIP is not a built release.

After building, verify the executable hash and the `collector` and `collector-admin` help commands on Windows,
then perform the separate credential/TLS and LAN receipt checks before replacing
the existing installation. Preserve its collector state directory. Crash,
power-loss, ACL, long-outage and gameplay-performance acceptance remain manual.

## Previous build inspection

The 2026-10-25 local build inspection did not produce Windows executables or a
collector release package. The build host is Apple Silicon macOS. None of its 12
installed Rust toolchains has a Windows target, and its PATH has no MinGW,
`clang-cl`, `lld-link`, Zig, `cargo-xwin` or `cargo-zigbuild` toolchain. No existing
repository Windows cross-build support was found.

The active compiler was `rustc 1.100.0-beta.7 (fd8e211ae 2026-10-17)`, with
`aarch64-apple-darwin` as its host. No toolchain was installed, no credentials were
read and no live collector or service was changed. A Windows x64 Rust target and
compatible linker/toolchain are required before the collector
executable can be built, hashed and packaged. Source files are not
a substitute for that release artifact.
