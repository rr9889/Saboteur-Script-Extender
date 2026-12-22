/*
** ABI probes for the offline fake host (SABSE M0, `m0-fakehost` lane).
**
** These functions are compiled by `build.rs` against the *same* copy of the vendored Lua 5.1.0
** headers that the Lua library itself is compiled with (the float-configured copy generated in
** OUT_DIR). Rust queries them so the ABI assertions are made by the C compiler that built Lua,
** not by Rust-side assumptions: lua_Number=float (4 bytes), TValue=8 bytes, size_t=32-bit.
*/

#include <stddef.h>
#include <stdio.h>

#include "lua.h"
#include "lauxlib.h"
#include "lobject.h"  /* internal header: defines TValue (the 8-byte stack slot) */

int sabse_probe_lua_number_size(void) { return (int)sizeof(lua_Number); }
int sabse_probe_lua_integer_size(void) { return (int)sizeof(lua_Integer); }
int sabse_probe_tvalue_size(void) { return (int)sizeof(TValue); }
int sabse_probe_tvalue_tt_offset(void) { return (int)offsetof(TValue, tt); }
int sabse_probe_size_t_size(void) { return (int)sizeof(size_t); }
int sabse_probe_lual_reg_size(void) { return (int)sizeof(luaL_Reg); }
int sabse_probe_lua_version_num(void) { return (int)LUA_VERSION_NUM; }
int sabse_probe_lua_minstack(void) { return (int)LUA_MINSTACK; }

/* Flush the C runtime's stdout: the stock Lua `print`/`io.write` buffer their output, while the
** Rust CLI prints unbuffered; flushing before the CLI prints chunk results keeps the two streams in
** execution order in `sabse-fakehost run` output. */
int sabse_flush_c_stdout(void) { return fflush(stdout); }

