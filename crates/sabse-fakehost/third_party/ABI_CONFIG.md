# ABI build configuration — stock Lua 5.1.0 with the game's `lua_Number = float`

The fake host must match the Lua ABI of The Saboteur's embedded VM. Frozen facts
(`sabse-research/02-game-scripting.md` §7.1, `SABSE_LUA_EXTENSION_RECIPE_ADDENDUM.md` A1,
`SABSE_LUA_EXTENSION_RECIPE.md` §1.3/§3.1):

| Fact | Game value | Evidence |
|---|---|---|
| Lua version | **5.1.0** stock source (no later 5.1.x) | banner `$Lua: Lua 5.1 Copyright (C) 1994-2006 Lua.org, PUC-Rio$`; no `LUA_RELEASE` string |
| `lua_Number` | **`float` (4 bytes)** | `lua_pushnumber` (`0x4017d0`) byte-level: 4-byte payload, `tt=3`, `top += 8` |
| `TValue` | **8 bytes** | inferred from `lua_pushnumber`/`lua_gettop` (`sar eax, 3`) — confirmed here by C `sizeof` |
| `size_t` | 32-bit (i686) | 32-bit game process |
| `lua_Integer` | `ptrdiff_t` = 4 bytes on i686 | stock `luaconf.h` |
| Lua stack budget | wrapper ctor calls `lua_checkstack(L, 40)`; H1 sequences stay far below 40 slots | `SABSE_LUA_EXTENSION_RECIPE.md` §1.3, `DOC:04 §2` |
| Libraries | stock `luaL_openlibs` (incl. `debug`, `io`, `os`) | `luaL_openlibs 0x404840`; `debug.traceback 0x40ed80` |
| Allocator | engine allocator `0x6f72a0` — **not reproduced offline** (host uses CRT `realloc`) | `02-game-scripting.md` §7.1 |
| Link mode | LTCG/whole-program in game — **not reproduced** (offline build links normally) | addendum A1 |

## 1. Why compiler flags alone cannot configure this

Stock Lua 5.1.0's `src/luaconf.h` hardcodes the double configuration with unconditional
`#define`s (lines 491–512), and the header comment says to change them:

```
491: #define LUA_NUMBER_DOUBLE
492: #define LUA_NUMBER	double
498: #define LUAI_UACNUMBER	double
508: #define LUA_NUMBER_SCAN		"%lf"
509: #define LUA_NUMBER_FMT		"%.14g"
511: #define LUAI_MAXNUMBER2STR	32 /* 16 digits, sign, point, and \0 */
512: #define lua_str2number(s,p)	strtod((s), (p))
```

There is no `#if` around these lines in 5.1.0 (the `LUA_NUMBER_FLOAT`-style switch only appears in
5.2+), so passing `-DLUA_NUMBER=float` would be silently *redefined* by the header (MSVC C4005) and
have no effect. The upstream-supported mechanism is to edit `luaconf.h` — exactly what the game's
build did. Also note that `LUA_USE_WINDOWS` does **not** exist in 5.1.0; Windows configuration is
automatic through `_WIN32` → `LUA_WIN` (→ `LUA_DIRSEP "\\"`, `LUA_PATH_DEFAULT`, `LUA_DL_DLL`), and
readline/POSIX paths are only enabled by `LUA_USE_LINUX`/`LUA_USE_POSIX`, which are **not** defined.

## 2. What `build.rs` does (vendored tree stays pristine)

1. Verifies every file under `third_party/lua-5.1.0/` against `sha256s.txt`; the build fails if a
   vendored byte changed or a file was added/removed.
2. Copies `lua-5.1.0/src/` into `OUT_DIR/lua-5.1.0-float/src/`.
3. Applies exactly this edit to the **copy** of `luaconf.h` (each anchor must occur exactly once, or
   the build fails loudly), turning `LUA_NUMBER` into `float` and keeping the format/parse helpers
   consistent with a 32-bit float:

| # | Anchor (from stock line) | Becomes |
|---|---|---|
| 1 | `#define LUA_NUMBER_DOUBLE` | *(removed; also disables the x87 double fast-cast path in `lua_number2int`)* |
| 2 | `#define LUA_NUMBER\tdouble` | `#define LUA_NUMBER\tfloat` |
| 3 | `#define LUAI_UACNUMBER\tdouble` | `#define LUAI_UACNUMBER\tfloat` |
| 4 | `#define LUA_NUMBER_SCAN\t\t"%lf"` | `#define LUA_NUMBER_SCAN\t\t"%f"` |
| 5 | `#define LUA_NUMBER_FMT\t\t"%.14g"` | `#define LUA_NUMBER_FMT\t\t"%.7g"` |
| 6 | `#define LUAI_MAXNUMBER2STR\t32 /* 16 digits, sign, point, and \0 */` | `#define LUAI_MAXNUMBER2STR\t16 /* 8 digits, sign, point, and \0 (float) */` |
| 7 | `#define lua_str2number(s,p)\tstrtod((s), (p))` | `#define lua_str2number(s,p)\tstrtof((s), (p))` |

   The resulting file is written as `OUT_DIR/lua-5.1.0-float/CONFIG.txt` for auditability, together
   with the vendored `luaconf.h` digest it started from.
4. Compiles the 29 **library** translation units with the `cc` crate for
   `i686-pc-windows-msvc`: `lapi lauxlib lbaselib lcode ldblib ldebug ldo ldump lfunc lgc linit
   liolib llex lmathlib lmem loadlib lobject lopcodes loslib lparser lstate lstring lstrlib ltable
   ltablib ltm lundump lvm lzio`. `lua.c`, `luac.c`, `print.c` (standalone interpreter/tools) are not
   compiled. Only `_CRT_SECURE_NO_WARNINGS` is added (MSVC deprecation noise); Windows detection is
   automatic from `_WIN32`. The workspace pins `i686-pc-windows-msvc` + `crt-static`, so the static
   Lua library and the Rust binary share one static CRT.
5. Compiles `csrc/abi_probe.c` against the same headers/tree and exposes C-level `sizeof`/`offsetof`
   facts to Rust (`sabse_probe_*`), so the ABI assertions are made by the C compiler that built Lua,
   not by Rust alone.
6. Archives the compiled objects into `OUT_DIR/lua510_float.lib` (plus the `liblua510_float.a`
   alias) with a **single `lib.exe` create-mode invocation driven by a response file**, then emits
   `cargo:rustc-link-search`/`cargo:rustc-link-lib` for the host and its tests.

### 2.1 Build-host workarounds (environment-specific, not project constraints)

`cc::Build::compile` is **not** used for the archive step, and C debug info is disabled, because of
three limitations observed on the M0 build host (`DESKTOP-…`, MSVC 14.44 / VS 2022, cargo 1.95). All
three were reproduced and then worked around; none changes the compiled code or its ABI:

| Symptom | Cause on this host | Workaround in `build.rs` |
|---|---|---|
| `cl : Command line error D8050 : cannot execute '…\c1.dll': failed to get command line into debug records` | `/Z7` (emitted by cc-rs for a `debug` cargo profile) when cl is spawned by a cargo build script | `.debug(false)` — the host only needs the optimised static library; Rust debug info covers the Rust side |
| `lib.exe -out:X X obj…` (cc-rs' batched append invocation) → `LINK : fatal error LNK1104: cannot open file '%TEMP%\lnk{guid}.tmp'` | toolchain-spawned processes on this host are denied `%TEMP%` writes (append mode needs a temp file; create mode does not) | explicit single create-mode `lib.exe` call via a response file (`archive_static_lib`) |
| `CARGO_TARGET_TMPDIR`/`std::env::temp_dir()` write in tests → `Access is denied (os error 5)` | same `%TEMP%` write denial for Rust-test processes | `tests/cli.rs` writes scratch scripts under cargo's `CARGO_TARGET_TMPDIR` (`target/…`) instead of `%TEMP%` |

Both `build.rs` diagnostics and the tests print actionable messages if these workarounds ever stop
being sufficient. On a normal developer machine the generated static library is identical.


## 3. How the ABI is verified

- `src/abi.rs` queries `sabse_probe_*`: `sizeof(lua_Number) == 4`, `sizeof(TValue) == 8`,
  `offsetof(TValue, tt) == 4`, `sizeof(size_t) == 4`, `sizeof(lua_Integer) == 4`,
  `LUA_VERSION_NUM == 501`, `LUA_MINSTACK == 20`.
- Behavioural tests (float ABI, not just sizes): value round-trips, `>2^24` precision loss
  (`16777217 == 16777216` through Lua source and `tonumber`), NaN/Inf identity and arithmetic,
  `tostring`/`tonumber` round-trips for `float`-representable decimal vectors.
- Stack budget 40: `lua_checkstack(L, 40)`, a 40-slot push/pop sequence with exact top restoration,
  and a C-side 38-result callback under a 40-slot budget.
- Re-entrancy and the error/traceback path (C-side `pcall` + `debug.traceback` errfunc per
  `SABSE_LUA_EXTENSION_RECIPE_ADDENDUM.md` A2.2).

## 4. What this build deliberately does NOT reproduce

- The game's engine allocator (`0x6f72a0`) and LTCG link mode — offline host uses CRT `realloc`
  and a normal static link. Memory-pressure and inlining/elision behaviour are therefore not tested.
- The game's patched `print` (a `ret`/`xor eax,eax` stub). Here the stock `print` works, which is
  useful for the host but is explicitly *not* what a mod sees in-game.
- `package.path`/`package.loaders` splicing by the engine pack loader. `dump-loaders` prints the
  stock baseline for comparison with the live-session protocol; the engine-installed variants are
  only observable in the game (E3b/E14).
