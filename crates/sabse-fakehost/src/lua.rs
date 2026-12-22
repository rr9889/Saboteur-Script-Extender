//! Minimal, documented Rust bindings for the vendored **stock Lua 5.1.0** (float build).
//!
//! The bindings cover only the C API surface the fake host needs. Function pointers and calling
//! conventions match the game's Lua exactly (32-bit i686 `cdecl`, `lua_Number = f32`); the compiled
//! library is provenance-pinned and configured by `build.rs` (see `third_party/PROVENANCE.md` and
//! `third_party/ABI_CONFIG.md`).
//!
//! Two layers:
//! - [`ffi`] — raw `extern "C"` declarations; calling them is `unsafe`.
//! - [`Lua`] — an owning, RAII wrapper with the stack/heap invariants the host relies on. Every
//!   `unsafe` block states its safety argument. `Lua` is deliberately `!Send + !Sync` (Lua states are
//!   single-threaded and may not be shared between threads).
//!
//! Lua 5.1.0 notes that matter for the wrappers:
//! - `lua_getglobal`/`lua_setglobal`/`lua_pop`/`lua_newtable`/`lua_pushcfunction` are **macros**, not
//!   exported symbols, in 5.1.0. They are expressed here through `lua_getfield`/`lua_setfield` with
//!   `LUA_GLOBALSINDEX`, `lua_settop`, `lua_createtable` and `lua_pushcclosure` respectively — the
//!   same substitutions the frozen recipe prescribes for the game (its `lua_getglobal` is not
//!   VA-pinned; `lua_getfield`/`lua_setfield` are).
//! - `lua_tolstring` converts a number on the stack to a string in place (documented Lua behavior);
//!   [`Lua::to_string`] notes this.
//! - `lua_typename` is not needed: [`type_name`] maps the stable 5.1 type codes in Rust.
//! - An unprotected Lua error longjmps; the fake host only ever calls chunks through
//!   [`Lua::pcall`] (and [`crate::vm::run_chunk`] wraps it with a `debug.traceback` `errfunc`).

#![allow(non_camel_case_types)]

use core::ffi::{c_char, c_int};
use std::ffi::CString;

/// Opaque `lua_State` (Lua 5.1.0).
pub enum lua_State {}
/// `lua_Number` — the game's Lua was compiled with `LUA_NUMBER=float` (4 bytes).
pub type lua_Number = f32;
/// `lua_Integer` — stock 5.1.0 `LUA_INTEGER` is `ptrdiff_t` (4 bytes on i686).
pub type lua_Integer = isize;
/// `lua_CFunction` — `int (*)(lua_State *)`, `cdecl`. `Option` gives the nullable `NULL` case.
pub type lua_CFunction = Option<unsafe extern "C" fn(*mut lua_State) -> c_int>;

/// `luaL_Reg` — `{ const char *name; lua_CFunction func; }`, 8 bytes on i686.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct luaL_Reg {
    pub name: *const c_char,
    pub func: lua_CFunction,
}

// Status codes (Lua 5.1 `lua.h`).
/// Success (5.1.0 has no `LUA_OK`, only the 0 return).
pub const LUA_OK: c_int = 0;
/// A runtime error.
pub const LUA_ERRRUN: c_int = 2;
/// Syntax error while loading a chunk.
pub const LUA_ERRSYNTAX: c_int = 3;
/// Memory allocation error.
pub const LUA_ERRMEM: c_int = 4;
/// Error while running the error handler.
pub const LUA_ERRERR: c_int = 5;
/// Yield (not used by the fake host; `lua_pcall` cannot yield).
pub const LUA_YIELD: c_int = 1;

/// Pseudo-index: the registry (5.1.0 `LUA_REGISTRYINDEX = -10000`).
pub const LUA_REGISTRYINDEX: c_int = -10000;
/// Pseudo-index: the function environment (`LUA_ENVIRONINDEX = -10001`).
pub const LUA_ENVIRONINDEX: c_int = -10001;
/// Pseudo-index: the globals table (`LUA_GLOBALSINDEX = -10002`).
pub const LUA_GLOBALSINDEX: c_int = -10002;

/// Return all results (`LUA_MULTRET = -1`).
pub const LUA_MULTRET: c_int = -1;

/// Type codes (matches stock Lua 5.1.0 `lua.h`).
pub const LUA_TNONE: c_int = -1;
/// `nil`.
pub const LUA_TNIL: c_int = 0;
/// boolean.
pub const LUA_TBOOLEAN: c_int = 1;
/// light userdata.
pub const LUA_TLIGHTUSERDATA: c_int = 2;
/// number (`lua_Number` = `f32` here).
pub const LUA_TNUMBER: c_int = 3;
/// string.
pub const LUA_TSTRING: c_int = 4;
/// table.
pub const LUA_TTABLE: c_int = 5;
/// function (Lua or C).
pub const LUA_TFUNCTION: c_int = 6;
/// full userdata.
pub const LUA_TUSERDATA: c_int = 7;
/// thread.
pub const LUA_TTHREAD: c_int = 8;

/// Rust-side type name for a `lua_type` code (the C `lua_typename` strings are identical for 5.1.0).
pub fn type_name(type_code: c_int) -> &'static str {
    match type_code {
        LUA_TNONE => "no value",
        LUA_TNIL => "nil",
        LUA_TBOOLEAN => "boolean",
        LUA_TLIGHTUSERDATA => "userdata",
        LUA_TNUMBER => "number",
        LUA_TSTRING => "string",
        LUA_TTABLE => "table",
        LUA_TFUNCTION => "function",
        LUA_TUSERDATA => "userdata",
        LUA_TTHREAD => "thread",
        _ => "unknown",
    }
}

/// Raw C API declarations for Lua 5.1.0 (stock, float-configured). See [`Lua`] for the safe layer.
///
/// # Safety
/// These are raw C functions: all the usual Lua C API preconditions apply (valid `lua_State*`,
/// balanced protected calls, stack indices in range). They are wrapped by [`Lua`]; direct calls are
/// only used inside this crate behind documented `unsafe` blocks.
pub mod ffi {
    use super::*;

    extern "C" {
        // lauxlib.h
        pub fn luaL_newstate() -> *mut lua_State;
        pub fn luaL_openlibs(l: *mut lua_State);
        pub fn luaL_loadstring(l: *mut lua_State, s: *const c_char) -> c_int;
        pub fn luaL_loadbuffer(
            l: *mut lua_State,
            buff: *const c_char,
            sz: usize,
            name: *const c_char,
        ) -> c_int;
        pub fn luaL_register(l: *mut lua_State, libname: *const c_char, regs: *const luaL_Reg);

        // lua.h — stack / state
        pub fn lua_close(l: *mut lua_State);
        pub fn lua_gettop(l: *mut lua_State) -> c_int;
        pub fn lua_settop(l: *mut lua_State, idx: c_int);
        pub fn lua_pushvalue(l: *mut lua_State, idx: c_int);
        pub fn lua_remove(l: *mut lua_State, idx: c_int);
        pub fn lua_checkstack(l: *mut lua_State, extra: c_int) -> c_int;

        // lua.h — type inspection / conversion
        pub fn lua_type(l: *mut lua_State, idx: c_int) -> c_int;
        pub fn lua_tonumber(l: *mut lua_State, idx: c_int) -> lua_Number;
        pub fn lua_tointeger(l: *mut lua_State, idx: c_int) -> lua_Integer;
        pub fn lua_toboolean(l: *mut lua_State, idx: c_int) -> c_int;
        pub fn lua_tolstring(l: *mut lua_State, idx: c_int, len: *mut usize) -> *const c_char;
        pub fn lua_tocfunction(l: *mut lua_State, idx: c_int) -> lua_CFunction;
        pub fn lua_objlen(l: *mut lua_State, idx: c_int) -> usize;

        // lua.h — pushes
        pub fn lua_pushnil(l: *mut lua_State);
        pub fn lua_pushnumber(l: *mut lua_State, n: lua_Number);
        pub fn lua_pushinteger(l: *mut lua_State, n: lua_Integer);
        pub fn lua_pushlstring(l: *mut lua_State, s: *const c_char, len: usize) -> *const c_char;
        pub fn lua_pushstring(l: *mut lua_State, s: *const c_char) -> *const c_char;
        pub fn lua_pushboolean(l: *mut lua_State, b: c_int);
        pub fn lua_pushcclosure(l: *mut lua_State, func: lua_CFunction, nup: c_int);

        // lua.h — access / tables / calls
        pub fn lua_createtable(l: *mut lua_State, narr: c_int, nrec: c_int);
        pub fn lua_getfield(l: *mut lua_State, idx: c_int, k: *const c_char);
        pub fn lua_setfield(l: *mut lua_State, idx: c_int, k: *const c_char);
        pub fn lua_gettable(l: *mut lua_State, idx: c_int);
        pub fn lua_settable(l: *mut lua_State, idx: c_int);
        pub fn lua_pcall(l: *mut lua_State, nargs: c_int, nresults: c_int, errfunc: c_int)
            -> c_int;
        pub fn lua_gc(l: *mut lua_State, what: c_int, data: c_int) -> c_int;
    }
}

/// Convert a Rust `&str` to a `CString` (no interior NUL), naming the operation in the error.
fn to_cstring(name: &str, what: &str) -> Result<CString, String> {
    CString::new(name).map_err(|_| format!("{what} {name:?} contains an interior NUL byte"))
}

/// Owning wrapper around a stock Lua 5.1.0 `lua_State`.
///
/// Creation mirrors the game's VM wrapper: `luaL_openlibs` opens the stock libraries (including
/// `debug`) and a 40-slot stack budget is reserved with `lua_checkstack(L, 40)` — the wrapper-class
/// budget recorded in `sabse-research/script-surface/SABSE_LUA_EXTENSION_RECIPE.md` §1.3.
///
/// The state is closed on drop (`lua_close`; the game itself leaks its VM at teardown, but an offline
/// test process must not).
pub struct Lua {
    state: *mut lua_State,
}

impl Lua {
    /// Create a bare `lua_State` without opening libraries (used by ABI tests).
    pub fn new_state_only() -> Result<Lua, String> {
        // SAFETY: `luaL_newstate` takes no arguments and returns a new state or NULL on OOM.
        let state = unsafe { ffi::luaL_newstate() };
        if state.is_null() {
            return Err("luaL_newstate returned NULL (out of memory)".to_string());
        }
        Ok(Lua { state })
    }

    /// Create a state, open the stock libraries (`luaL_openlibs`) and reserve the game's 40-slot
    /// stack budget — the fake host's equivalent of the engine VM constructor.
    pub fn new_with_stdlib() -> Result<Lua, String> {
        let lua = Lua::new_state_only()?;
        // SAFETY: `state` is a live state created above; `luaL_openlibs` is the stock entry point
        // (the game calls it at VM construction too).
        unsafe { ffi::luaL_openlibs(lua.state) };
        if !lua.check_stack(40) {
            return Err(
                "lua_checkstack(L, 40) failed: cannot reserve the game's stack budget".to_string(),
            );
        }
        Ok(lua)
    }

    /// Raw `lua_State*` handle. Only valid while this [`Lua`] is alive; using it requires `unsafe`.
    pub fn handle(&self) -> *mut lua_State {
        self.state
    }

    /// Number of values on the stack (`lua_gettop`).
    pub fn top(&self) -> usize {
        // SAFETY: `self.state` is a live state owned by `self`.
        let top = unsafe { ffi::lua_gettop(self.state) };
        debug_assert!(top >= 0, "lua_gettop returned a negative top");
        top as usize
    }

    /// Reserve `slots` free stack slots (`lua_checkstack`). Returns false if it would fail.
    pub fn check_stack(&self, slots: usize) -> bool {
        // SAFETY: live state; `slots` is a plain capacity request.
        (unsafe { ffi::lua_checkstack(self.state, slots as c_int) }) != 0
    }

    /// Restore the stack top to a previously observed value (shrinking only).
    ///
    /// # Panics
    /// If `top` is greater than the current top: growing the stack by an unchecked amount is not
    /// part of the wrapper's contract (use [`Lua::check_stack`] for capacity).
    pub fn restore_top(&self, top: usize) {
        let current = self.top();
        assert!(
            top <= current,
            "restore_top({top}) would grow the stack (current top {current})"
        );
        // SAFETY: `top` is within the current stack extent and non-negative; `lua_settop` only
        // shrinks the stack here.
        unsafe { ffi::lua_settop(self.state, top as c_int) };
    }

    /// Pop `n` values (`lua_pop` macro expressed as `lua_settop`).
    ///
    /// # Panics
    /// If `n` exceeds the current top.
    pub fn pop(&self, n: usize) {
        let current = self.top();
        assert!(n <= current, "pop({n}) exceeds stack top {current}");
        self.restore_top(current - n);
    }

    /// Remove the value at `idx` (`lua_remove`, shifting the values above it down).
    ///
    /// # Panics
    /// If `idx` is not a valid (absolute or negative) stack index.
    pub fn remove(&self, idx: c_int) {
        self.debug_assert_valid_index(idx);
        // SAFETY: live state and a valid index (checked above in debug builds; documented contract).
        unsafe { ffi::lua_remove(self.state, idx) };
    }

    /// `lua_pushvalue`.
    pub fn push_value(&self, idx: c_int) {
        self.debug_assert_valid_index(idx);
        // SAFETY: live state and valid index.
        unsafe { ffi::lua_pushvalue(self.state, idx) };
    }

    /// Push a `f32` (the game's `lua_Number`, exactly as `lua_pushnumber` 0x4017d0 takes it).
    pub fn push_number(&self, value: lua_Number) {
        // SAFETY: live state; `lua_pushnumber` takes a `float` by value on the i686 cdecl ABI.
        unsafe { ffi::lua_pushnumber(self.state, value) };
    }

    /// Push a `lua_Integer` (`ptrdiff_t`, i.e. `isize`).
    pub fn push_integer(&self, value: lua_Integer) {
        // SAFETY: live state; integer push has no lifetime requirements.
        unsafe { ffi::lua_pushinteger(self.state, value) };
    }

    /// Push a boolean.
    pub fn push_bool(&self, value: bool) {
        // SAFETY: live state.
        unsafe { ffi::lua_pushboolean(self.state, value as c_int) };
    }

    /// Push `nil`.
    pub fn push_nil(&self) {
        // SAFETY: live state.
        unsafe { ffi::lua_pushnil(self.state) };
    }

    /// Push a byte string (Lua strings are byte strings; `&str` bytes are copied by Lua).
    pub fn push_bytes(&self, bytes: &[u8]) {
        // SAFETY: live state; Lua copies `bytes` (it does not retain the pointer). For an empty
        // slice `as_ptr()` is a valid dangling pointer and `len == 0` means no memory is read.
        unsafe { ffi::lua_pushlstring(self.state, bytes.as_ptr().cast(), bytes.len()) };
    }

    /// Push a Rust `&str` as a Lua string.
    pub fn push_str(&self, value: &str) {
        self.push_bytes(value.as_bytes());
    }

    /// Push a C function / closure with a captured C string (used by the synthetic `_G` stubs).
    ///
    /// # Safety
    /// `function` must be a valid `lua_CFunction` and any pushed upvalues must be valid for the
    /// lifetime of the closure (none are pushed here, `nup == 0`).
    pub unsafe fn push_closure(&self, function: lua_CFunction) {
        // SAFETY: caller guarantees a valid function pointer; 0 upvalues are copied.
        unsafe { ffi::lua_pushcclosure(self.state, function, 0) };
    }

    /// `lua_type` of the value at `idx` (returns `LUA_TNONE` for an invalid positive index).
    pub fn type_of(&self, idx: c_int) -> c_int {
        // SAFETY: live state; `lua_type` returns LUA_TNONE rather than dereferencing invalid
        // (out-of-range positive) indices.
        unsafe { ffi::lua_type(self.state, idx) }
    }

    /// Type name of the value at `idx`.
    pub fn type_name(&self, idx: c_int) -> &'static str {
        type_name(self.type_of(idx))
    }

    /// `lua_tonumber`: numeric value at `idx`, or `None` if it is not a number / numeric string.
    ///
    /// Uses `lua_type == LUA_TNUMBER` (not `lua_isnumber`, which also accepts numeric strings), so a
    /// returned `Some` is always an actual Lua number.
    pub fn to_number(&self, idx: c_int) -> Option<lua_Number> {
        if self.type_of(idx) == LUA_TNUMBER {
            // SAFETY: live state; `lua_tonumber` on a number index is a plain read.
            Some(unsafe { ffi::lua_tonumber(self.state, idx) })
        } else {
            None
        }
    }

    /// `lua_tointeger`: integer value at `idx`, or `None` if not a number.
    pub fn to_integer(&self, idx: c_int) -> Option<lua_Integer> {
        if self.type_of(idx) == LUA_TNUMBER {
            // SAFETY: live state; plain read on a number index.
            Some(unsafe { ffi::lua_tointeger(self.state, idx) })
        } else {
            None
        }
    }

    /// `lua_toboolean`: truthiness of the value at `idx`.
    pub fn to_bool(&self, idx: c_int) -> bool {
        // SAFETY: live state; `lua_toboolean` reads any index.
        (unsafe { ffi::lua_toboolean(self.state, idx) }) != 0
    }

    /// Copy the string at `idx` into a Rust `String` (lossy for non-UTF-8 byte content).
    ///
    /// **Lua 5.1 behavior:** `lua_tolstring` converts a number on the stack to a string in place;
    /// call this after reading numbers if you need the original numeric value.
    pub fn to_string(&self, idx: c_int) -> Option<String> {
        if !matches!(self.type_of(idx), LUA_TSTRING | LUA_TNUMBER) {
            return None;
        }
        let mut len = 0usize;
        // SAFETY: live state; `lua_tolstring` returns an internal string pointer plus its length
        // (valid until the value is removed from the stack; copied immediately below).
        let ptr = unsafe { ffi::lua_tolstring(self.state, idx, &mut len) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: Lua guarantees `len` bytes starting at `ptr` for a string value.
        let bytes = unsafe { core::slice::from_raw_parts(ptr.cast::<u8>(), len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    /// Raw `lua_tocfunction` (NULL if the value at `idx` is not a C function).
    pub fn to_c_function(&self, idx: c_int) -> lua_CFunction {
        // SAFETY: live state; plain read.
        unsafe { ffi::lua_tocfunction(self.state, idx) }
    }

    /// `lua_objlen` (length of a string/table, 0 otherwise).
    pub fn obj_len(&self, idx: c_int) -> usize {
        // SAFETY: live state; plain read.
        unsafe { ffi::lua_objlen(self.state, idx) }
    }

    /// `lua_createtable`.
    pub fn create_table(&self, narr: usize, nrec: usize) {
        // SAFETY: live state; array/hash size hints are advisory.
        unsafe { ffi::lua_createtable(self.state, narr as c_int, nrec as c_int) };
    }

    /// Push `_G[name]` (`lua_getglobal` in 5.1.0 is the `lua_getfield(L, LUA_GLOBALSINDEX, k)` macro;
    /// the game does not pin `lua_getglobal`, so this is the recipe-compatible form).
    pub fn globals_get(&self, name: &str) -> Result<(), String> {
        let key = to_cstring(name, "global name")?;
        // SAFETY: live state; `key` is a valid NUL-terminated string for the duration of the call.
        unsafe { ffi::lua_getfield(self.state, LUA_GLOBALSINDEX, key.as_ptr()) };
        Ok(())
    }

    /// Pop the top value into `_G[name]` (`lua_setfield(L, LUA_GLOBALSINDEX, k)`).
    pub fn globals_set(&self, name: &str) -> Result<(), String> {
        let key = to_cstring(name, "global name")?;
        // SAFETY: live state; `key` is valid for the call; `lua_setfield` pops one value.
        unsafe { ffi::lua_setfield(self.state, LUA_GLOBALSINDEX, key.as_ptr()) };
        Ok(())
    }

    /// Push `t[name]` for the table at `idx` (`lua_getfield`).
    pub fn get_field(&self, idx: c_int, name: &str) {
        self.debug_assert_table_index(idx);
        let key = to_cstring(name, "field name").expect("field name must not contain NUL");
        // SAFETY: live state; table index and C string valid for the call.
        unsafe { ffi::lua_getfield(self.state, idx, key.as_ptr()) };
    }

    /// Pop the top value into `t[name]` for the table at `idx` (`lua_setfield`).
    pub fn set_field(&self, idx: c_int, name: &str) {
        self.debug_assert_table_index(idx);
        let key = to_cstring(name, "field name").expect("field name must not contain NUL");
        // SAFETY: live state; table index and C string valid for the call; pops one value.
        unsafe { ffi::lua_setfield(self.state, idx, key.as_ptr()) };
    }

    /// `lua_settable`: `t[key] = value` where key and value are popped from the stack and the table
    /// is at `idx`.
    pub fn set_table(&self, idx: c_int) {
        self.debug_assert_table_index(idx);
        // SAFETY: live state; table index valid and the two top values are the key/value pair
        // (per the C API contract for lua_settable).
        unsafe { ffi::lua_settable(self.state, idx) };
    }

    /// `lua_gettable`: push `t[key]` for the table at `idx` with the key on top of the stack.
    pub fn get_table(&self, idx: c_int) {
        self.debug_assert_table_index(idx);
        // SAFETY: live state; table index valid and the top value is the key.
        unsafe { ffi::lua_gettable(self.state, idx) };
    }

    /// Load a chunk from a Rust string; returns a Lua status (`0` on success, else syntax error).
    pub fn load_string(&self, chunk: &str) -> c_int {
        // `luaL_loadbuffer` avoids the CString NUL issue of `luaL_loadstring`; name "=(loadstring)".
        self.load_buffer(chunk.as_bytes(), "=(loadstring)")
    }

    /// Load a chunk from bytes with a chunk name (`@"file"` or `"=(literal)"` convention).
    pub fn load_buffer(&self, chunk: &[u8], chunk_name: &str) -> c_int {
        let name = to_cstring(chunk_name, "chunk name").expect("chunk name must not contain NUL");
        // SAFETY: live state; Lua parses (copies) the bytes during the call and does not retain the
        // pointers; `name` is a valid NUL-terminated C string for the call.
        unsafe {
            ffi::luaL_loadbuffer(
                self.state,
                chunk.as_ptr().cast(),
                chunk.len(),
                name.as_ptr(),
            )
        }
    }

    /// Protected call of the function currently at the top of the stack.
    ///
    /// The function plus `nargs` arguments must be on the stack; they are replaced by up to
    /// `nresults` results (`LUA_MULTRET` for all). Returns the Lua status; on error the error object
    /// is on top of the stack.
    pub fn pcall(&self, nargs: usize, nresults: c_int, errfunc: c_int) -> c_int {
        assert!(
            self.top() > nargs,
            "pcall: function + {nargs} arguments expected, stack top is {}",
            self.top()
        );
        // SAFETY: live state; the stack holds the function and its arguments (asserted above), the
        // call is protected so no error escapes into Rust.
        unsafe { ffi::lua_pcall(self.state, nargs as c_int, nresults, errfunc) }
    }

    /// `luaL_register` (== stock `luaL_openlib`): create-or-reuse `_G[libname]`, set `package.loaded`,
    /// and register every `name`/`func` pair. The table is left on the stack.
    ///
    /// # Safety
    /// Every `luaL_Reg::name` pointer in `entries` must point to a valid NUL-terminated C string that
    /// outlives this call, and each `func` must be a valid `lua_CFunction`.
    pub unsafe fn register_lib(&self, libname: &str, entries: &[luaL_Reg]) {
        let name = to_cstring(libname, "library name").expect("library name must not contain NUL");
        // NULL-terminated copy: `luaL_openlib` walks the array until `name == NULL`.
        let mut regs: Vec<luaL_Reg> = entries.to_vec();
        regs.push(luaL_Reg {
            name: core::ptr::null(),
            func: None,
        });
        // SAFETY: caller guarantees the entry name/function pointers; `regs` is NULL-terminated and
        // outlives the call.
        unsafe { ffi::luaL_register(self.state, name.as_ptr(), regs.as_ptr()) };
    }

    /// Run the Lua garbage collector step (`lua_gc`) — used by the replay test to force collection
    /// between generations; stock 5.1.0 constant `LUA_GCCOLLECT = 2`.
    pub fn gc_collect(&self) {
        const LUA_GCCOLLECT: c_int = 2;
        // SAFETY: live state; `lua_gc` with LUA_GCCOLLECT and no data is side-effect safe.
        unsafe { ffi::lua_gc(self.state, LUA_GCCOLLECT, 0) };
    }

    fn debug_assert_valid_index(&self, idx: c_int) {
        let top = self.top() as c_int;
        let positive_ok = idx > 0 && idx <= top;
        let negative_ok = idx < 0 && idx >= -top;
        let pseudo = idx <= LUA_REGISTRYINDEX;
        debug_assert!(
            positive_ok || negative_ok || pseudo,
            "stack index {idx} is neither a value on the stack (top {top}) nor a pseudo-index"
        );
    }

    fn debug_assert_table_index(&self, idx: c_int) {
        self.debug_assert_valid_index(idx);
        debug_assert_eq!(
            self.type_of(idx),
            LUA_TTABLE,
            "expected a table at index {idx}"
        );
    }
}

impl Drop for Lua {
    fn drop(&mut self) {
        // SAFETY: `self.state` is a live state owned by `self`, closed exactly once here. No other
        // references to the state exist because `Lua` is !Send/!Sync and owns the pointer.
        unsafe { ffi::lua_close(self.state) };
        self.state = core::ptr::null_mut();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_and_pseudoindex_constants_match_lua_510() {
        // Pinned by the frozen catalogue fixture (`lua_constants`): LUA_GLOBALSINDEX=-10002,
        // LUA_REGISTRYINDEX=-10000, LUA_ENVIRONINDEX=-10001.
        assert_eq!(LUA_REGISTRYINDEX, -10000);
        assert_eq!(LUA_ENVIRONINDEX, -10001);
        assert_eq!(LUA_GLOBALSINDEX, -10002);
        assert_eq!(LUA_MULTRET, -1);
        assert_eq!(LUA_ERRSYNTAX, 3);
        assert_eq!(LUA_TNUMBER, 3);
    }

    #[test]
    fn state_creation_and_stack_basics() {
        let lua = Lua::new_with_stdlib().expect("state");
        assert_eq!(lua.top(), 0);
        assert!(lua.check_stack(40), "40-slot game stack budget");
        lua.push_number(1.5);
        lua.push_integer(7);
        lua.push_bool(true);
        lua.push_str("hello");
        lua.push_nil();
        assert_eq!(lua.top(), 5);
        assert_eq!(lua.to_number(-5), Some(1.5));
        assert_eq!(lua.to_integer(-4), Some(7));
        assert!(lua.to_bool(-3));
        assert_eq!(lua.to_string(-2).as_deref(), Some("hello"));
        assert_eq!(lua.type_name(-1), "nil");
        assert_eq!(lua.type_of(-1), LUA_TNIL);
        lua.restore_top(0);
        assert_eq!(lua.top(), 0);
    }

    #[test]
    fn globals_roundtrip_via_globals_index() {
        let lua = Lua::new_with_stdlib().unwrap();
        lua.push_number(2.5);
        lua.globals_set("sabse_test_value").unwrap();
        lua.globals_get("sabse_test_value").unwrap();
        assert_eq!(lua.to_number(-1), Some(2.5));
        lua.pop(1);
    }
}
