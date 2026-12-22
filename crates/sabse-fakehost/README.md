# `sabse-fakehost` — offline fake Lua host (SABSE M0.6 + M1-offline smoke)

The integration asset of the offline milestones: a **real stock Lua 5.1.0 VM built with the game's
exact numeric ABI** (`lua_Number = float`), plus a synthetic engine `_G` carrying the frozen
catalogue's **26 namespace tables / 898 binding names** — all offline, with no game process, no
install and no writes to the game directory. Since M1-offline it also drives the **real core seams**
(`sabse_core::boot`, `catalogue_glue`, `bindings`, `vm`, `exec`, `modman` and the
`sabse_modmodel::console` model) against that VM via the `smoke` command.

It has two forms:

- a library (`sabse_fakehost`) with a documented FFI + RAII wrapper, ABI probes, synthetic-VM publisher
  and chunk runner — the integration surface the SABSE Lua layer is driven from;
- a CLI (`sabse-fakehost.exe`) with `selftest`, `smoke`, `run`, `dump-loaders` and `abi` subcommands.

```
sabse/
  crates/sabse-fakehost/
    build.rs                    # vendor integrity + float-configured Lua static lib + catalogue codegen
    csrc/abi_probe.c            # C sizeof/offsetof probes compiled against the configured headers
    src/lua.rs                  # raw FFI + safe `Lua` wrapper (stack discipline, protected calls)
    src/abi.rs                  # ABI facts, float vectors, stack-40 and re-entrancy checks
    src/catalogue.rs            # generated 26 tables / 898 names (from sabse-catalogue) + invariants
    src/synthetic.rs            # synthetic `_G` publisher + Lua-side 898/898 verification
    src/vm.rs                   # chunk execution w/ C-side debug.traceback errfunc, loader dump
    src/smoke.rs                # M1-offline integration: core boot/catalogue/bindings/vm/exec/console/modman
    src/vendor.rs               # re-verification of the vendored Lua digests
    src/selftest.rs, src/main.rs, src/check.rs, src/sha256.rs
    third_party/PROVENANCE.md   # URLs, dates, sha256s for the vendored Lua 5.1.0
    third_party/ABI_CONFIG.md   # the float configuration and why it is a build-copy edit
    third_party/lua-5.1.0/      # pristine official Lua 5.1 release source (60 files, hash-pinned)
    third_party/sha256s.txt     # per-file digests, enforced by build.rs and tests/vendor.rs
    lua/demo.lua                # `run` demo against the synthetic _G
    tests/{abi,registry,vendor,cli,m1_smoke}.rs
```

The M1-offline evidence record (what `smoke` proves, and what remains live-gated) is
[`sabse/docs/M1_OFFLINE_INTEGRATION.md`](../../docs/M1_OFFLINE_INTEGRATION.md).

## Why this exists

Frozen research (`sabse-research/02-game-scripting.md` §7.1, `SABSE_LUA_EXTENSION_RECIPE_ADDENDUM.md`
A1) pins the embedded VM as **stock Lua 5.1.0** built with `lua_Number = float`, 8-byte `TValue`,
32-bit `size_t`, stock `luaL_openlibs` (including `debug`), the engine allocator and LTCG linking.
The fake host reproduces the parts that matter for correctness of SABSE's Lua layer — source version,
numeric ABI, library surface, registration path, stack budget, error/traceback mechanics — so the
Lua layer can be unit/integration tested before any live session.

## ABI reproduced (and verified)

| Property | Game (frozen) | Fake host | Verified by |
|---|---|---|---|
| Lua source | stock 5.1.0 | vendored official 5.1 release tarball | `tests/vendor.rs`, `src/vendor.rs` |
| `lua_Number` | `float`, 4 bytes | `float` (C `sizeof` probe + Rust `f32`) | `src/abi.rs`, `tests/abi.rs` |
| `TValue` | 8 bytes, `tt` at +4 | 8 bytes, `tt` at +4 | `csrc/abi_probe.c` → `AbiFacts` |
| `size_t` | 32-bit | 32-bit (i686) | probe |
| `lua_Integer` | `ptrdiff_t` (4 B) | 4 bytes | probe |
| `luaL_Reg` | 8 bytes | 8 bytes | probe |
| Libraries | `luaL_openlibs`, debug open | same (stock) | `execution_checks`, `dump-loaders` |
| Registration path | `luaL_openlib` (0x15fd2d0) | stock `luaL_register` | `synthetic.rs` (create-or-reuse on replay) |
| Stack budget | `lua_checkstack(L, 40)` at VM ctor | same reservation + 40-slot / 38-result checks | `abi::stack_checks` |
| Error path | `lua_pcall` status + `debug.traceback` errfunc | same (recipe A2.2, plus Lua-side A2.1) | `vm::run_chunk`, `tests/abi.rs` |

Those are the facts the SABSE code must match. Exceptions that the host **cannot** reproduce are
listed under [What this does not prove](#what-this-does-not-prove).

## Commands

From `sabse/` (the workspace pins `i686-pc-windows-msvc`; the x86 host runs under WoW64):

```text
cargo run --release -p sabse-fakehost -- selftest
cargo run --release -p sabse-fakehost -- smoke
cargo run --release -p sabse-fakehost -- run crates/sabse-fakehost/lua/demo.lua
cargo run --release -p sabse-fakehost -- dump-loaders
cargo run --release -p sabse-fakehost -- abi
```

### `selftest`

Prints one `[ok]`/`[FAIL]` line per check and ends with machine-readable summary lines, exiting 0 only
on full pass:

```text
sabse-fakehost 0.1.0-m0 (SABSE offline fake Lua host: M0.6 selftest + M1-offline smoke)
  core: 0.1.0-m0
  lua:  vendored stock Lua 5.1.0, Lua 5.1 (5.1.0) release distribution, Lua.org / PUC-Rio, MIT
  abi:  stock Lua 5.1.0, lua_Number=float (4 B), TValue=8 B, ...
  _G:   synthetic 26 tables / 898 bindings via sabse-catalogue ...
...
[ok]   abi: sizeof(TValue) == 8 — got 8, want 8
...
[ok]   exec: C-side errfunc yields debug.traceback output — "boom-42\nstack traceback:..."
...
[ok]   synthetic: every table.binding is present and a function (898/898) — 898/898
PASS 104
FAIL 0
```

It covers: environment/crate wiring; C-probed ABI facts; float bit-exact round-trips; the `2^24`
integer-precision boundary (literal, `tonumber`, arithmetic, `LUA_INTEGER`→`float`); NaN/Inf
semantics and the `%.7g` formatting/round-trip hazards of a float build; the 40-slot stack budget;
`lua_pcall` re-entrancy from inside a C function; stock library surface + minimal script execution;
the C-side `debug.traceback` error path and the frozen A2.1 Lua recipe; synthetic `_G` publication,
stock re-publish semantics, distinct per-binding marker pointers and 898/898 verification; catalogue
provenance; vendored-source digests.

### `smoke` (M1-offline integration)

Drives the **real SABSE core seams** against the fake VM, offline:

1. `sabse_core::boot::bootstrap` with injected temp paths — `Step::Ok`, expected log lines (config,
   safety, catalogue, modman, ready), clean-shutdown breadcrumb, safe-mode sentinel path;
2. `sabse_core::catalogue_glue::verify_bindings` over the synthetic 26/898 `_G` — tier 1
   (existence+type, the honest offline tier) **and** tier 2 (the verifier's pointer-identity branch
   exercised through a host-owned fake-pointer → catalogued-thunk-VA map, with a tampered-map negative
   control); the tier distinction is stated in the output;
3. `sabse_core::bindings::BindingRegistry` rules + registry→VM adapter, `vm::VmService` generation
   replay (stale generation invalidated) and `exec::CommandQueue` stale-drop/drain discipline;
4. `sabse_modmodel::console` grammar/registry feeding a handler executed through the fake VM, and
   `sabse_core::modman` on a temp `SABSE/mods` tree: deterministic plan, entry chunks executed in
   order, blocked/rejected/disabled mods never run.

```text
$ cargo run -p sabse-fakehost -- smoke
...
[ok]   boot: bootstrap Step::Ok — step = Ok
[ok]   catalogue: verify_bindings 898/898 against the synthetic VM (existence+type tier) — 898/898 …
[ok]   catalogue: verifier identity branch accepts the mapped pointers (898/898) — 898/898 … (pointer identity available)
[ok]   exec: drain executes only live-generation queued chunks — executed = 1, ran = ["stub:SABSE.Version/0"]
[ok]   console: handler executes through the fake VM — got [String("echo:hello world")] …
[ok]   mods: entry chunks executed in the planned order — got ["alpha", "beta"] …
[ok]   mods: blocked/rejected/disabled mods never ran
PASS 94
FAIL 0
[smoke] 94 check(s) in ~60 ms; scratch workspace cleaned = true
```

Full evidence and the honest prove/not-prove split:
[`sabse/docs/M1_OFFLINE_INTEGRATION.md`](../../docs/M1_OFFLINE_INTEGRATION.md).

### `run <file.lua> [args...]`

Creates the synthetic `_G`, publishes the Lua `arg` table (`arg[0]` = script path), loads the file
with chunk name `@<path>` and runs it through the C-side `debug.traceback` errfunc. Results print to
stdout (one per line); a failing chunk prints the traceback to stderr and exits non-zero.

```text
$ cargo run --release -p sabse-fakehost -- run crates/sabse-fakehost/lua/demo.lua
lua: Lua 5.1
tables: Actor=table, Util=table
binding marker: Actor
float precision: 16777217 == 16777216 -> true
pcall catches: false true
demo ok
```

### `dump-loaders`

Prints `_VERSION`, `package.path`/`cpath`, `#package.loaders` and each loader's type/identity — the
**offline baseline** for the Live Session 0 loader protocol. Stock Lua 5.1 has 4 searchers
(preload, Lua file searcher, C searcher, all-in-one C loader); the game splices its engine pack loader
in after `Init`, which is observable only live (E3b/E14) and is *not* simulated here.

### `abi`

Prints the C-probed ABI facts and the ABI check list; useful as raw evidence for a build log.

## Tests

```text
cargo test -p sabse-fakehost      # 52 tests: 21 unit + 8 abi + 7 registry + 5 vendor + 10 cli + 1 m1_smoke
```

- `tests/abi.rs` — C-probe ABI facts, float round-trip vectors (bit-exact, incl. `-0.0`, subnormal),
  `>2^24` precision loss, NaN/Inf, 40-slot stack budget, protected-call re-entrancy, error/traceback.
- `tests/registry.rs` — 26/898 publication and callability, per-table counts vs catalogue, stock
  re-publish/replay semantics, injected missing/mistyped detection, error containment with clean stack.
- `tests/vendor.rs` — vendored tree vs `sha256s.txt`, official-release evidence (`MANIFEST`, `lua.h`,
  no `LUA_RELEASE`), and the proof that the vendored headers stay pristine (float config is build-copy only).
- `tests/cli.rs` — all subcommands, `arg` table, nonzero exit + traceback on failure, and the produced
  executable is **PE32 / i386** (`0x014C`) so it runs under WoW64 like the game's 32-bit components.
- `tests/m1_smoke.rs` — spawns the binary's `smoke` command with an explicit scratch root, checks the
  `PASS n` / `FAIL 0` contract, the per-section evidence lines, exit 0, scratch cleanup, and the
  <10 s CI budget.

## Synthetic `_G`

At build time `build.rs` reads the frozen catalogue from the **`sabse-catalogue` crate** (D6: the
catalogue is the single source of truth for engine facts; its provenance SHA-256 is cross-checked
against the FREEZE.md pin `cc41156e…`, 898 bindings / 26 tables) and generates Rust tables plus one
**distinct marker `lua_CFunction` per binding** (the engine registers a distinct thunk per binding;
distinct pointers make per-binding identity observable offline — `smoke` uses that for the catalogue
verifier's identity-tier check).

`synthetic::publish` registers each table through stock `luaL_register` (the same `luaL_openlib` path
the engine uses): it creates-or-reuses `_G[table]`, sets `package.loaded[table]`, and stores each
binding name as its marker C function. Consequences that tests pin down:

- every `_G[table][binding]` is a real function (and a C function), 898/898, with 898 distinct
  marker pointers;
- re-publishing (a new VM generation) reuses the same table object and restores all functions — the
  stock behavior SABSE must tolerate across publishes;
- a deliberately injected missing/mistyped entry is reported precisely, and the stack stays balanced.

The fake binding functions are **markers**: each returns its table name. They are not engine thunks
and carry no engine behaviour (see below).

## Vendored Lua 5.1.0 — provenance and build configuration

- Source: official Lua 5.1 release tarball (lua.org was unreachable from this host on 2026-11-10;
  retrieved from the Internet Archive capture of the original file, tarball SHA-256
  `7f5bb906…`). The `MANIFEST`/last-modified timestamps and `lua.h` contents identify the 5.1.0
  release; every file is pinned in `third_party/sha256s.txt` and enforced by `build.rs` and tests.
  Full evidence: [`third_party/PROVENANCE.md`](third_party/PROVENANCE.md).
- The GitHub `lua/lua` tag `v5.1` was checked and **rejected** as provenance: it is a later branch
  snapshot (different `$Id` revisions, extra `ltests.c`), not the 5.1.0 release.
- Float configuration: stock 5.1.0 has no compile-time switch, and the vendored tree is kept
  untouched. `build.rs` copies `src/` into `OUT_DIR/lua-5.1.0-float/` and applies the documented
  7-line `luaconf.h` edit (`LUA_NUMBER`/`LUAI_UACNUMBER` → `float`, `%f`/`%.7g`, `strtof`, no
  `LUA_NUMBER_DOUBLE`). Exact before/after: [`third_party/ABI_CONFIG.md`](third_party/ABI_CONFIG.md).
- Compiler: `cc` (MSVC) for `i686-pc-windows-msvc`, `/MT` static CRT (mirrors
  `sabse/.cargo/config.toml`'s `crt-static`), `/O2`, **no C debug info** (see below).
- The Lua objects are archived into a static library by a single `lib.exe` create-mode invocation
  driven by a response file, then linked into the Rust binary/tests (`liblua510_float.a`/`.lib`).
- Build-host workaround (not a project constraint): in this harness, toolchain-spawned processes are
  denied `%TEMP%` writes, and cc-rs' default batched `lib.exe` append step hits
  `LNK1104 …lnk{guid}.tmp`; `/Z7` triggers `D8050 … failed to get command line into debug records`.
  `build.rs` therefore compiles with `debug(false)` and archives explicitly; `tests/cli.rs` uses
  cargo's `CARGO_TARGET_TMPDIR` instead of `%TEMP%`. All three are documented in
  `third_party/ABI_CONFIG.md` §2 and are harmless on a normal toolchain.

## What this does not prove

The fake host is **not the game** and must not be cited as in-game evidence. Explicit non-claims (the
M1-offline prove/not-prove split is detailed in
[`sabse/docs/M1_OFFLINE_INTEGRATION.md`](../../docs/M1_OFFLINE_INTEGRATION.md)):

- **No engine.** Binding functions are marker stubs; there are no real thunks/addresses, no engine
  state, and no engine-side callbacks. Catalogue identity via `lua_tocfunction` against real thunks
  (open item O1) is not exercised: `smoke`'s identity tier uses a host-owned fake-pointer →
  catalogued-VA map to exercise the verifier logic, and says so in its output.
- **Core seams are wired, not live.** `smoke` proves boot/catalogue/registry/queue/console/modman
  behaviour against this VM; it does not install the publish detour (`0x6f8a90`), drain `lua_pcall`
  (E8/D3b), discover the real `lua_State`, or observe teardown cadence (E3b).
- **Allocator differs.** The host uses CRT `realloc`; the game passes the engine allocator
  `0x6f72a0` to `lua_newstate`, so memory-pressure behaviour is not reproduced.
- **Link mode differs.** The game is LTCG/whole-program optimised and several C API functions have
  no standalone body (the recipe's pinned-VA table exists for that reason); the host links normally.
- **`print` works here but is a no-op stub in the game** (`0x6f8220 = 33 c0 c3`). Mod code relying on
  `print` behaves differently in-game; SABSE supplies its own logging.
- **Loader state is stock.** `dump-loaders` prints the stock baseline; the game's `package.loaders`
  splice / `package.path="Scripts\?.lua"` engine behaviour is E3b/E14-gated and only observable live.
- **VM lifecycle/cadence is not simulated** (E3b): the host publishes into one state; it cannot prove
  publish/teardown cadence, manager re-creation or per-level loading.
- **Error attribution end-to-end is not proven** (E16): the C-side `errfunc` mechanics and the A2.1
  recipe are proven offline, but the live in-game traceback path remains gated.
- **`debug.sethook` safety is not proven** (E18), and **`lua_pcall` detour/coexistence (E8/D3b) is
  entirely out of scope**: the host owns its state and installs no hooks.
- **No game launch, no install, no game-file writes.** M1-offline is offline too; every test here is
  game-free.

## Regenerating / changing things

- Never edit `third_party/lua-5.1.0/` — the build fails against the pinned digests. To update the
  vendored version, replace the tree, regenerate `third_party/sha256s.txt`, and update
  `PROVENANCE.md`/`ABI_CONFIG.md` with new evidence.
- The synthetic `_G` follows `sabse-catalogue`; regenerate the catalogue (`cd sabse &&
  python tools/sync_fixtures.py`) rather than editing generated data here. If the catalogue crate is
  a stub, the fakehost build fails with an explicit message.
- The float ABI configuration is the `FLOAT_CONFIG_EDITS` table in `build.rs` (exact-anchor
  replacements with hard assertions); do not change it silently — it must keep matching the frozen
  game ABI facts and the `third_party/ABI_CONFIG.md` record.
