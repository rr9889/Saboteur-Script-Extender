# NOTICE — third-party components and research artifacts

SABSE itself is licensed under the MIT License (see `LICENSE`).

## Vendored Lua 5.1.0

`crates/sabse-fakehost/third_party/lua-5.1.0/` contains the official Lua 5.1.0 release distribution,
vendored unmodified for the offline test host.

- Source: official Lua 5.1 release tarball (`lua-5.1.tar.gz`), retrieved 2026-11-10 from the Internet
  Archive capture of `http://www.lua.org:80/ftp/lua-5.1.tar.gz` (lua.org was unreachable from the build
  host that day).
- Tarball sha256: `7f5bb9061eb3b9ba1e406a5aa68001a66cb82bac95748839dc02dd10048472c1`
- License: MIT — Copyright (C) 1994-2006 Lua.org, PUC-Rio. The full license text ships inside the vendored
  tree (`third_party/lua-5.1.0/COPYRIGHT`); per-file sha256 digests are enforced by the crate's build
  script and tests.
- The game's `lua_Number = float` configuration is applied to a generated copy inside the build
  directory; the vendored tree itself is never modified.

## Frozen research fixtures

`sabse/fixtures/frozen/` (and the generated `sabse-catalogue` data) are derived from the project's own
frozen reverse-engineering research artifacts; they contain no game assets, no code from the game, and no
third-party copyrighted material. Provenance and sha256s are recorded in `fixtures/frozen/PROVENANCE.md`
and in the generated manifest.

## Hooks

No third-party hooking library is vendored or linked in M0. Machine-code detours are deferred to M1 and are
subject to the research programme's frozen gates (D3b/E8); any library added later must be recorded here
with its license.

## Game content

SABSE contains no game assets, no game executable, and no decompiled game code. It is a fan-made framework
tool; users must own the game.

## Ultimate ASI Loader (release zip only)

`dinput8.dll` in the release zip is Ultimate ASI Loader 9.7.4 (Win32) by ThirteenAG,
https://github.com/ThirteenAG/Ultimate-ASI-Loader, MIT License. Its licence ships beside it as
`LICENSE-UltimateASILoader.txt`.
