//! Chunk execution in the fake VM: the C-side traceback path, chunk/result plumbing, the
//! `dump-loaders` evidence command, and the script-level acceptance checks for M0.6.
//!
//! ## Traceback recipe
//!
//! SABSE's frozen recipe (`SABSE_LUA_EXTENSION_RECIPE_ADDENDUM.md` A2.2) is: push `debug.traceback`
//! as a C-side `errfunc` stack index *before* pushing the chunk, call `lua_pcall(..., errfunc)` and
//! read the traceback string from the error object. [`run_chunk`] implements exactly that sequence
//! on the vendored stock build, so the path is exercised offline even though end-to-end attribution
//! in the game stays gated on E16.
//!
//! The Lua-side primary recipe (A2.1: `xpcall` + `SABSE._traceback`) is also executed by
//! [`execution_checks`] against its frozen source text.

use crate::check::CheckList;
use crate::lua::{
    Lua, LUA_ERRRUN, LUA_ERRSYNTAX, LUA_MULTRET, LUA_OK, LUA_TBOOLEAN, LUA_TFUNCTION, LUA_TNIL,
    LUA_TNUMBER, LUA_TSTRING, LUA_TTABLE,
};

/// A Lua value read off the stack (numbers are the float build's `f32`).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    /// `lua_Number` (`f32`).
    Number(f32),
    String(String),
    /// Non-scalar values are summarised by their Lua type name.
    Other(&'static str),
}

impl Value {
    /// Lua-style-ish rendering for the CLI (display only; `tostring` semantics are the VM's job).
    pub fn render(&self) -> String {
        match self {
            Value::Nil => "nil".to_string(),
            Value::Bool(true) => "true".to_string(),
            Value::Bool(false) => "false".to_string(),
            Value::Number(n) if n.is_nan() => "nan".to_string(),
            Value::Number(n) if n.is_infinite() => {
                if n.is_sign_negative() {
                    "-inf".to_string()
                } else {
                    "inf".to_string()
                }
            }
            Value::Number(n) => format!("{n}"),
            Value::String(s) => s.clone(),
            Value::Other(kind) => format!("<{kind}>"),
        }
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.render())
    }
}

/// Which stage of chunk execution failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkPhase {
    /// `luaL_loadbuffer` failed (syntax error / malformed bytecode).
    Load,
    /// The protected call (`lua_pcall`) failed at runtime.
    Run,
}

/// A chunk failure: Lua status code, phase, and the error/traceback message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkError {
    pub status: i32,
    pub phase: ChunkPhase,
    pub message: String,
}

impl ChunkError {
    pub fn new(status: i32, phase: ChunkPhase, message: impl Into<String>) -> Self {
        Self {
            status,
            phase,
            message: message.into(),
        }
    }

    /// True when the error object carries a Lua traceback (as opposed to a bare message).
    pub fn has_traceback(&self) -> bool {
        self.message.contains("stack traceback:")
    }
}

impl std::fmt::Display for ChunkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let phase = match self.phase {
            ChunkPhase::Load => "load",
            ChunkPhase::Run => "run",
        };
        write!(
            f,
            "{} error (status {}): {}",
            phase, self.status, self.message
        )
    }
}

impl std::error::Error for ChunkError {}

/// Human-readable Lua 5.1 status name.
pub fn status_name(status: i32) -> &'static str {
    match status {
        LUA_OK => "OK",
        1 => "YIELD",
        LUA_ERRRUN => "ERRRUN (runtime)",
        LUA_ERRSYNTAX => "ERRSYNTAX",
        4 => "ERRMEM (out of memory)",
        5 => "ERRERR (error in error handler)",
        _ => "UNKNOWN",
    }
}

/// Read the value at absolute stack `index` as a [`Value`] without disturbing the stack.
fn read_value(lua: &Lua, index: i32) -> Value {
    match lua.type_of(index) {
        LUA_TNIL => Value::Nil,
        LUA_TBOOLEAN => Value::Bool(lua.to_bool(index)),
        LUA_TNUMBER => Value::Number(lua.to_number(index).expect("type number implies to_number")),
        LUA_TSTRING => Value::String(lua.to_string(index).unwrap_or_default()),
        LUA_TFUNCTION => Value::Other("function"),
        LUA_TTABLE => Value::Other("table"),
        7 => Value::Other("userdata"),
        8 => Value::Other("thread"),
        _ => Value::Other("unknown"),
    }
}

/// Execute a chunk with the C-side `debug.traceback` `errfunc` (recipe A2.2) and return its results.
///
/// The chunk is loaded with `chunk_name` (prefix `@` for file names, `=` for literal names, per the
/// Lua convention) and run with `lua_pcall(..., LUA_MULTRET, errfunc)`. On success the stack is
/// restored to its previous top and all results are returned. On failure the stack is restored and
/// the error object (a traceback string for runtime errors) is returned in [`ChunkError::message`].
///
/// The `lua` state must have the stock libraries opened (i.e. be created by
/// [`Lua::new_with_stdlib`]) so that `debug.traceback` exists.
pub fn run_chunk(lua: &Lua, chunk_name: &str, source: &str) -> Result<Vec<Value>, ChunkError> {
    let saved = lua.top();
    if !lua.check_stack(4) {
        return Err(ChunkError::new(
            0,
            ChunkPhase::Load,
            "no stack room for the traceback handler",
        ));
    }

    // Push the errfunc: _G.debug.traceback, leaving the closure where the debug table was.
    lua.globals_get("debug")
        .expect("global name is a valid C string");
    if lua.type_of(-1) != LUA_TTABLE {
        lua.restore_top(saved);
        return Err(ChunkError::new(
            0,
            ChunkPhase::Load,
            "debug library is not open on this state (create it with Lua::new_with_stdlib)",
        ));
    }
    lua.get_field(-1, "traceback");
    if lua.type_of(-1) != LUA_TFUNCTION {
        lua.restore_top(saved);
        return Err(ChunkError::new(
            0,
            ChunkPhase::Load,
            "debug.traceback is not a function",
        ));
    }
    lua.remove(-2); // drop the debug table, keep traceback
    let errfunc = lua.top() as i32; // absolute stack index of the error handler

    let load_status = lua.load_buffer(source.as_bytes(), chunk_name);
    if load_status != LUA_OK {
        let message = lua
            .to_string(-1)
            .unwrap_or_else(|| "<unprintable load error>".to_string());
        lua.restore_top(saved);
        return Err(ChunkError::new(load_status, ChunkPhase::Load, message));
    }

    let run_status = lua.pcall(0, LUA_MULTRET, errfunc);
    if run_status != LUA_OK {
        let message = lua
            .to_string(-1)
            .unwrap_or_else(|| "<unprintable error object>".to_string());
        lua.restore_top(saved);
        return Err(ChunkError::new(run_status, ChunkPhase::Run, message));
    }

    // Results were pushed above the errfunc slot: absolute indices errfunc+1 ..= top.
    let top = lua.top() as i32;
    let mut results = Vec::with_capacity((top - errfunc).max(0) as usize);
    for index in (errfunc + 1)..=top {
        results.push(read_value(lua, index));
    }
    lua.restore_top(saved);
    debug_assert_eq!(lua.top(), saved, "run_chunk left the stack unbalanced");
    Ok(results)
}

/// Flush the C runtime's stdout (stock Lua `print`/`io.write` buffer; the Rust CLI does not).
///
/// Keeps `sabse-fakehost run` output in execution order when a script prints from Lua and then
/// returns values that the CLI prints afterwards.
pub fn flush_c_stdout() {
    extern "C" {
        fn sabse_flush_c_stdout() -> core::ffi::c_int;
    }
    // SAFETY: the probe is defined in csrc/abi_probe.c, takes no arguments and only calls fflush.
    unsafe {
        sabse_flush_c_stdout();
    }
}

/// Execute a Lua file on disk (chunk name `@path`, so errors carry `path:line`).
pub fn run_lua_file(lua: &Lua, path: &std::path::Path) -> Result<Vec<Value>, ChunkError> {
    let bytes = std::fs::read(path).map_err(|e| {
        ChunkError::new(
            0,
            ChunkPhase::Load,
            format!("cannot read {}: {e}", path.display()),
        )
    })?;
    let source = std::str::from_utf8(&bytes).map_err(|e| {
        ChunkError::new(
            0,
            ChunkPhase::Load,
            format!("{} is not valid UTF-8 source: {e}", path.display()),
        )
    })?;
    run_chunk(lua, &format!("@{}", path.display()), source)
}

/// Script that dumps the loader/package state for the live-session comparison protocol.
pub const DUMP_LOADERS_SCRIPT: &str = r##"
    local out = {}
    local function add(line) out[#out + 1] = line end
    add("_VERSION=" .. tostring(_VERSION))
    add("package.path=" .. tostring(package.path))
    add("package.cpath=" .. tostring(package.cpath))
    add("#package.loaders=" .. tostring(#package.loaders))
    for i = 1, #package.loaders do
      local loader = package.loaders[i]
      add(string.format("loader[%d] type=%s tostring=%s", i, type(loader), tostring(loader)))
    end
    add("debug.traceback=" .. type(debug.traceback))
    add("debug.sethook=" .. type(debug.sethook))
    add("print=" .. type(print))
    add("io=" .. type(io) .. ";os=" .. type(os) .. ";package=" .. type(package))
    return table.concat(out, "\n")
"##;

/// Dump `package.path`, `#package.loaders` and loader identities/addresses as text.
///
/// This is the offline half of the Live Session 0 loader protocol: the game's post-`Init` loader
/// list (preload + engine pack loader + stock file searcher + C loader) can only be observed live
/// (E3b/E14); this prints the **stock baseline** the host starts from.
pub fn dump_loaders(lua: &Lua) -> Result<String, ChunkError> {
    let values = run_chunk(lua, "=(dump-loaders)", DUMP_LOADERS_SCRIPT)?;
    match values.into_iter().next() {
        Some(Value::String(text)) => Ok(text),
        other => Err(ChunkError::new(
            0,
            ChunkPhase::Run,
            format!("dump-loaders script returned unexpected value: {other:?}"),
        )),
    }
}

/// The Lua-side traceback recipe from the frozen addendum A2.1 (verbatim structure).
pub const LUA_TRACEBACK_RECIPE: &str = r#"
    SABSE = SABSE or {}
    SABSE._traceback = function(err) return debug.traceback(tostring(err), 2) end
    function SABSE._safe(f, ...)
      local a = {...}
      return xpcall(function() return f(unpack(a)) end, SABSE._traceback)
    end
    local ok, err = SABSE._safe(function() error("recipe-boom", 0) end)
    return ok, err
"#;

/// The minimal SABSE bootstrap smoke chunk (namespace creation + generation counter + Log shim).
pub const BOOTSTRAP_SMOKE_SCRIPT: &str = r#"
    SABSE = SABSE or {}
    SABSE._gen = (SABSE._gen or 0) + 1
    SABSE.version = "0.1.0-m0"
    function SABSE.Log(fmt, ...) return string.format(fmt, ...) end
    return SABSE._gen, SABSE.Log("%d-%s", 7, "ok")
"#;

/// Script-level execution checks: base libraries, results, the error/traceback path and the
/// documented traceback recipe. Does not depend on the synthetic `_G`.
pub fn execution_checks(lua: &Lua) -> CheckList {
    let mut checks = CheckList::new();
    let saved = lua.top();

    // Minimal arithmetic (the M0.6 acceptance example).
    match run_chunk(lua, "=(1+1)", "return 1+1") {
        Ok(values) => checks.check_eq(
            "exec: `return 1+1` yields 2",
            values,
            vec![Value::Number(2.0)],
        ),
        Err(err) => checks.fail("exec: `return 1+1` yields 2", format!("{err}")),
    }

    // Multiple results / types cross the C boundary in order.
    match run_chunk(lua, "=(multi)", r#"return 1, "two", true, nil"#) {
        Ok(values) => checks.check(
            values
                == vec![
                    Value::Number(1.0),
                    Value::String("two".into()),
                    Value::Bool(true),
                    Value::Nil,
                ],
            "exec: multiple results preserved in order",
            format!("{values:?}"),
        ),
        Err(err) => checks.fail(
            "exec: multiple results preserved in order",
            format!("{err}"),
        ),
    }

    // Stock library surface (luaL_openlibs, debug library open — recipe A1/A2).
    match run_chunk(
        lua,
        "=(libs)",
        r#"
        return type(print), type(table.concat), type(string.format), type(math.huge),
               type(debug.traceback), type(debug.sethook), type(os.time), type(io.write),
               type(package.loaders), _VERSION
        "#,
    ) {
        Ok(values) => {
            let expected = vec![
                Value::String("function".into()),
                Value::String("function".into()),
                Value::String("function".into()),
                Value::String("number".into()),
                Value::String("function".into()),
                Value::String("function".into()),
                Value::String("function".into()),
                Value::String("function".into()),
                Value::String("table".into()),
                Value::String("Lua 5.1".into()),
            ];
            checks.check_eq(
                "exec: luaL_openlibs surface (debug incl.) and _VERSION",
                values,
                expected,
            );
        }
        Err(err) => checks.fail(
            "exec: luaL_openlibs surface (debug incl.) and _VERSION",
            format!("{err}"),
        ),
    }

    // Syntax error: load phase, status ERRSYNTAX, stack restored.
    let before = lua.top();
    match run_chunk(lua, "=(syntax)", "return +") {
        Ok(_) => checks.fail("exec: syntax error detected at load", "unexpected success"),
        Err(err) => {
            checks.check_eq(
                "exec: syntax error status is ERRSYNTAX",
                err.status,
                LUA_ERRSYNTAX,
            );
            checks.check_eq(
                "exec: syntax error phase is Load",
                err.phase,
                ChunkPhase::Load,
            );
            checks.check(
                !err.message.is_empty(),
                "exec: syntax error carries a message",
                format!("{:?}", err.message),
            );
        }
    }
    checks.check_eq("exec: stack restored after syntax error", lua.top(), before);

    // Runtime error through the C-side errfunc: status ERRRUN + debug.traceback object.
    let before = lua.top();
    match run_chunk(lua, "=(runtime)", "error('boom-42', 0)") {
        Ok(_) => checks.fail(
            "exec: runtime error caught by lua_pcall",
            "unexpected success",
        ),
        Err(err) => {
            checks.check_eq(
                "exec: runtime error status is ERRRUN",
                err.status,
                LUA_ERRRUN,
            );
            checks.check_eq(
                "exec: runtime error phase is Run",
                err.phase,
                ChunkPhase::Run,
            );
            checks.check(
                err.message.contains("boom-42"),
                "exec: error message preserved",
                format!("{:?}", err.message),
            );
            checks.check(
                err.has_traceback(),
                "exec: C-side errfunc yields debug.traceback output",
                format!("{:?}", err.message),
            );
        }
    }
    checks.check_eq(
        "exec: stack restored after runtime error",
        lua.top(),
        before,
    );

    // Error inside a nested Lua function still gets a traceback with a stack frame.
    match run_chunk(
        lua,
        "=(nested)",
        "local function f() error('deep-boom', 0) end; f()",
    ) {
        Ok(_) => checks.fail("exec: nested Lua error traceback", "unexpected success"),
        Err(err) => checks.check(
            err.message.contains("deep-boom") && err.has_traceback(),
            "exec: nested Lua error traceback",
            format!("{:?}", err.message),
        ),
    }

    // Frozen recipe A2.1: Lua-side xpcall + SABSE._traceback returns (false, traceback).
    match run_chunk(lua, "=(recipe-a21)", LUA_TRACEBACK_RECIPE) {
        Ok(values) => {
            let ok_false = matches!(values.first(), Some(Value::Bool(false)));
            let err_ok = matches!(
                values.get(1),
                Some(Value::String(text)) if text.contains("recipe-boom") && text.contains("stack traceback:")
            );
            checks.check(
                ok_false,
                "exec: recipe A2.1 xpcall returns ok=false",
                format!("{values:?}"),
            );
            checks.check(
                err_ok,
                "exec: recipe A2.1 traceback carries message and stack",
                format!("{values:?}"),
            );
        }
        Err(err) => checks.fail("exec: recipe A2.1 traceback wrapper", format!("{err}")),
    }

    // Bootstrap smoke: namespace table, generation counter increments, Log shim formats.
    let first = run_chunk(lua, "=(bootstrap-1)", BOOTSTRAP_SMOKE_SCRIPT);
    let second = run_chunk(lua, "=(bootstrap-2)", BOOTSTRAP_SMOKE_SCRIPT);
    match (first, second) {
        (Ok(a), Ok(b)) => {
            checks.check(
                a == vec![Value::Number(1.0), Value::String("7-ok".into())],
                "exec: bootstrap smoke (generation 1, Log shim)",
                format!("{a:?}"),
            );
            checks.check(
                b == vec![Value::Number(2.0), Value::String("7-ok".into())],
                "exec: re-running bootstrap bumps the generation counter",
                format!("{b:?}"),
            );
        }
        (Err(err), _) | (_, Err(err)) => checks.fail("exec: bootstrap smoke", format!("{err}")),
    }

    checks.check_eq(
        "exec: execution checks leave the stack balanced",
        lua.top(),
        saved,
    );
    checks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_chunk_and_error_paths() {
        let lua = Lua::new_with_stdlib().expect("state");
        assert_eq!(
            run_chunk(&lua, "=(t)", "return 40+2").unwrap(),
            vec![Value::Number(42.0)]
        );
        let err = run_chunk(&lua, "=(t)", "error('x')").unwrap_err();
        assert_eq!(err.phase, ChunkPhase::Run);
        assert_eq!(err.status, LUA_ERRRUN);
        assert!(err.has_traceback(), "{err}");
        assert_eq!(lua.top(), 0);
    }

    #[test]
    fn execution_checks_pass() {
        let lua = Lua::new_with_stdlib().expect("state");
        let checks = execution_checks(&lua);
        assert!(checks.is_ok(), "{}", checks.report());
    }

    #[test]
    fn dump_loaders_reports_stock_baseline() {
        let lua = Lua::new_with_stdlib().expect("state");
        let dump = dump_loaders(&lua).expect("dump");
        assert!(dump.contains("_VERSION=Lua 5.1"), "{dump}");
        assert!(dump.contains("#package.loaders="), "{dump}");
        assert_eq!(lua.top(), 0);
    }
}
