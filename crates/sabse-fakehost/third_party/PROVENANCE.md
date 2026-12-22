# Vendored Lua 5.1.0 — provenance record

**Vendored tree:** `sabse/crates/sabse-fakehost/third_party/lua-5.1.0/`
**Vendored on:** 2026-11-10 (America/Toronto), by the `m0-fakehost` lane.
**Why:** The Saboteur embeds *stock Lua 5.1.0* built with `lua_Number = float` (frozen research:
`sabse-research/02-game-scripting.md` §7.1; `script-surface/SABSE_LUA_EXTENSION_RECIPE_ADDENDUM.md` A1).
The fake host must exercise the SABSE Lua layer against the *same* Lua source and numeric ABI offline.

## 1. Source and retrieval

| Field | Value |
|---|---|
| Upstream | Lua 5.1 release distribution, Lua.org / PUC-Rio (MIT; see `lua-5.1.0/COPYRIGHT`) |
| Canonical URL (attempted) | `https://www.lua.org/ftp/lua-5.1.0.tar.gz` — **unreachable from this build host on 2026-11-10** (TCP connect timeouts) |
| Retrieved from | Internet Archive Wayback Machine capture of the official lua.org file: `https://web.archive.org/web/20060308051106id_/http://www.lua.org:80/ftp/lua-5.1.tar.gz` |
| Retrieved on | 2026-11-10 |
| Tarball size | **206,877 bytes** (matches `Content-Length` / `x-archive-orig-content-length`) |
| Tarball SHA-256 | `7f5bb9061eb3b9ba1e406a5aa68001a66cb82bac95748839dc02dd10048472c1` |
| Capture date/time (archive) | `memento-datetime: Wed, 08 Mar 2006 05:11:06 GMT`; original `Date: Wed, 08 Mar 2006 05:11:04 GMT` |
| Original last-modified | `Mon, 20 Feb 2006 14:37:36 GMT` |

Internet Archive replay headers (abridged, captured 2026-11-10):

```
HTTP/1.1 200 OK
Content-Type: application/octet-stream
Content-Length: 206877
x-archive-orig-server: Zeus/4.3
x-archive-orig-date: Wed, 08 Mar 2006 05:11:04 GMT
x-archive-orig-content-length: 206877
x-archive-orig-last-modified: Mon, 20 Feb 2006 14:37:36 GMT
memento-datetime: Wed, 08 Mar 2006 05:11:06 GMT
link: <http://www.lua.org:80/ftp/lua-5.1.tar.gz>; rel="original", ...
```

## 2. Evidence that this is the official Lua 5.1.0 release distribution

1. `lua-5.1.0/MANIFEST` reads `contents of Lua 5.1 distribution on Mon Feb 20 11:37:30 BRT 2006`
   (`BRT` = UTC-3 ⇒ `2006-02-20 14:37:30 UTC`), which is the same build timestamp as the tarball's
   original `Last-Modified` header (`14:37:36 UTC`) — the archive preserved the release artifact itself.
2. All **101 files** listed in `MANIFEST` are present in the extracted tarball and there are no extra
   files (checked 2026-11-10).
3. `src/lua.h` states `LUA_VERSION "Lua 5.1"`, `LUA_VERSION_NUM 501`,
   `LUA_COPYRIGHT "Copyright (C) 1994-2006 Lua.org, PUC-Rio"`, and has **no `LUA_RELEASE`** macro — the
   5.1.0 header layout, consistent with the frozen research finding that the game binary contains no
   `Lua 5.1.N` release string (`02-game-scripting.md` §7.1).
4. Filename at capture time was `lua-5.1.tar.gz` (the 2006-era lua.org file; later releases use
   `lua-5.1.N.tar.gz`). The canonical `lua-5.1.0.tar.gz` URL was not archived under that exact name and
   is currently 404/unreachable, so this capture is the authoritative obtainable copy.

### Why the GitHub `lua/lua` tag `v5.1` was **not** used

Downloaded and compared (`lua/lua` tag `v5.1`, commit `69ea087d…`, 2006-02-17) but it is **not** the
5.1.0 release tree: every file differs in its `$Id` revision line (e.g. release `lua.h` is
`rev 1.215 2005/12/27`, the GitHub tag is `rev 1.216 2006/01/10`) and the tag adds `ltests.c/ltests.h/bugs`
while lacking distribution files `luac.c/print.c`. It is a later branch snapshot; using it would not
match the game's pinned Lua 5.1.0. This capture is used instead.

## 3. Vendored subset (60 files, 460,982 bytes)

| Path | Status |
|---|---|
| `lua-5.1.0/src/**` | complete `src/` from the tarball (57 files, incl. the standalone `lua.c`/`luac.c`/`print.c`, which are **not** compiled by the build) |
| `lua-5.1.0/COPYRIGHT` | complete (MIT licence) |
| `lua-5.1.0/README` | complete |
| `lua-5.1.0/HISTORY` | complete (5.0 → 5.1 change log) |
| `lua-5.1.0/MANIFEST` | complete (release inventory; used for the cross-check above) |
| `doc/`, `etc/`, `test/` | **omitted** (HTML manual, auxiliary Windows project files, sample scripts — not needed to build; listed as present in `MANIFEST`) |

**The vendored bytes are unmodified.** `sha256s.txt` next to this file pins the SHA-256 of all 60
vendored files; `build.rs` refuses to build if any vendored file differs from the manifest, and
`tests/vendor.rs` re-verifies it at test time (including file-count/unexpected-file checks).

## 4. Build configuration

The source is compiled with the game's numeric ABI (`LUA_NUMBER=float`, 8-byte `TValue`, 32-bit
`size_t`). Stock Lua 5.1.0 has **no compile-time switch** for this — its `luaconf.h` hardcodes
`double` — so `build.rs` compiles a generated copy with a documented 7-line float configuration edit
to `luaconf.h`; the vendored tree itself is untouched. The exact edit, its necessity, the compiler
flags, and the ABI verification (C `sizeof` probes + behavioural float tests) are in
[`ABI_CONFIG.md`](ABI_CONFIG.md).
