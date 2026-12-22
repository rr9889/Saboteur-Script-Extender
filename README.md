# Saboteur Script Extender (SABSE)

A script extender for **The Saboteur** (PC, 2009): load your own **Lua mods** and **native C plugins**
into the game, with a shared runtime, per-mod error isolation, saved state, HUD prompts and key input.

**Version 1.0.0. Game version: GOG** (signature-checked at start-up; on an exe it does not recognise,
SABSE stays off). Steam has not been tested.

## Install (players)
1. Close the game.
2. Download `Saboteur-Script-Extender-1.0.0.zip` from [Releases](../../releases).
3. Copy everything in it into the game folder (next to `Saboteur.exe`): `scripts\SABSE.asi`, the `SABSE` folder
   and `dinput8.dll` (Ultimate ASI Loader; skip it if you already have an ASI loader).
4. Start the game. The log is written to `SABSE\SABSE.log` in the game folder.

**Uninstall:** delete `scripts\SABSE.asi` and the `SABSE` folder.

Mods go in `SABSE\mods\<name>\` (`manifest.lua` + `main.lua`). Three example mods are included:
`stealth_observer`, `mission_pack` and `camera_tools` (see [examples/mods](examples/mods/README.md)).
`tourism_mode` and `stream_state_watch` in this repo are unfinished examples and are not in the zip.

## For mod authors
- Lua engine bindings: [crates/sabse-core/lua/ENGINE.md](crates/sabse-core/lua/ENGINE.md)
- Native plugin SDK (versioned C ABI, example plugin): [sdk/](sdk/README.md)
- Deployment tool and command line: [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md)

## Building
Rust (see `rust-toolchain.toml`) on Windows. `cargo test --workspace` runs the offline test suite against a
fake game host (no game needed). `pwsh -File ci/check.ps1 -Full` runs the full release checks.
The build toolchain is described in [docs/TOOLCHAIN.md](docs/TOOLCHAIN.md).

## Testing
The 1.0.0 release gates (lifecycle, runtime, engine integration, native SDK, persistence, UI/input, content,
tools, rollback) are recorded with their limits in [docs/V1_ACCEPTANCE.md](docs/V1_ACCEPTANCE.md).
It has been running in the GOG game alongside other ASI mods (Weapon Wheel uses it for the dagger).

## License
MIT (see [LICENSE](LICENSE)). Third-party parts (Lua 5.1.0 for the test host; Ultimate ASI Loader in the
release zip) are listed in [NOTICE.md](NOTICE.md). This repository contains no game files or game code.
