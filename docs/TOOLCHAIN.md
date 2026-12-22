# Toolchain record

M0 and the fake-Lua host were built and tested with this exact toolchain on 2026-11-10. Use the same
versions for a release build; `rust-toolchain.toml` tracks `stable` because this host's stable **is**
1.95.0, but a release CI should pin the versions below instead of a moving channel.

| Component | Version |
|---|---|
| `rustc` | 1.95.0 (59807616e 2026-04-14) |
| `cargo` | 1.95.0 (f2d3ce0bd 2026-03-21) |
| target | `i686-pc-windows-msvc` (workspace default via `.cargo/config.toml`) |
| linker / C compiler | MSVC 14.44.35207 (Visual Studio 2022 Community), `HostX64\x86\cl.exe` |
| Windows SDK | as installed with VS 2022 (Win10/Win11 SDK); Rust std imports `api-ms-win-core-synch-l1-2-0`, so the practical OS floor is Windows 8+ (documented, untested below Win10) |
| Python (fixtures/CI tools) | 3.12.x (stdlib only) |
| PowerShell | 7.x (`pwsh`) |

## Known environment interactions (documented, not product bugs)

- MSVC `c1.dll` D8050 when `/Z7` is passed through cc-rs in this harness → the fake-host build disables C
  debug info (`.debug(false)`); Rust debug info is unaffected.
- Toolchain-spawned processes are denied `%TEMP%` writes here → the fake-host archive step uses a single
  create-mode `lib.exe @response-file` invocation (see `third_party/ABI_CONFIG.md`).
- All test temp files live under `<target>/sabse-test-tmp/` so tests behave the same in restricted harnesses.

## Reproduce a clean build

```powershell
rustc --version        # expect 1.95.0
cd sabse
$env:CARGO_TARGET_DIR = "$PWD\target"
cargo test --workspace
cargo build --workspace --release
pwsh -File ci/check.ps1
```
