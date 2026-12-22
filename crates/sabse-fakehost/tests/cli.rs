//! CLI acceptance tests for the `sabse-fakehost` binary: `selftest`, `run`, `dump-loaders`, `abi`,
//! and the i686/PE32 shape of the produced executable (it must run under WoW64 like a 32-bit
//! in-game component).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn exe() -> &'static str {
    env!("CARGO_BIN_EXE_sabse-fakehost")
}

fn run(args: &[&str]) -> Output {
    Command::new(exe())
        .args(args)
        .output()
        .expect("spawn sabse-fakehost")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Write a temporary Lua script unique to this test process/case.
///
/// Uses cargo's `CARGO_TARGET_TMPDIR` (inside `target/`) rather than `%TEMP%`: on this build host,
/// processes spawned by the Rust toolchain are denied writes to the user temp directory (`os error 5`),
/// while the workspace tree is writable. `target/` is the natural scratch area for tests anyway.
fn temp_script(tag: &str, source: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(dir).expect("create CARGO_TARGET_TMPDIR");
    let path = dir.join(format!(
        "sabse-fakehost-cli-{}-{tag}.lua",
        std::process::id()
    ));
    std::fs::write(&path, source)
        .unwrap_or_else(|e| panic!("write temp script {}: {e}", path.display()));
    path
}

#[test]
fn selftest_subcommand_exits_zero_with_machine_readable_summary() {
    let output = run(&["selftest"]);
    let out = stdout(&output);
    assert!(
        output.status.success(),
        "selftest failed:\nstdout:\n{out}\nstderr:\n{}",
        stderr(&output)
    );
    assert!(out.contains("\nPASS "), "missing PASS summary:\n{out}");
    assert!(out.contains("\nFAIL 0"), "expected FAIL 0:\n{out}");
    assert!(
        !out.contains("[FAIL]"),
        "selftest reported failures:\n{out}"
    );
    // Spot-check the key acceptance lines.
    for expected in [
        "sizeof(TValue) == 8",
        "sizeof(lua_Number) == 4",
        "every table.binding is present and a function (898/898)",
        "C-side errfunc yields debug.traceback output",
    ] {
        assert!(
            out.contains(expected),
            "selftest output missing `{expected}`:\n{out}"
        );
    }
}

#[test]
fn dump_loaders_subcommand_prints_the_stock_baseline() {
    let output = run(&["dump-loaders"]);
    let out = stdout(&output);
    assert!(
        output.status.success(),
        "dump-loaders failed: {}",
        stderr(&output)
    );
    assert!(
        out.contains("_VERSION=Lua 5.1"),
        "expected Lua 5.1 baseline:\n{out}"
    );
    assert!(
        out.contains("package.path="),
        "missing package.path:\n{out}"
    );
    assert!(
        out.contains("#package.loaders="),
        "missing loader count:\n{out}"
    );
    assert!(
        out.contains("loader[1] type=function"),
        "missing loader identities:\n{out}"
    );
    assert!(
        out.contains("debug.traceback=function"),
        "debug library must be open:\n{out}"
    );
    assert!(
        out.contains("debug.sethook=function"),
        "debug.sethook must be reachable:\n{out}"
    );
    // Stock Lua 5.1 opens 4 searchers (preload, Lua path, C path, all-in-one C loader); the game
    // splices an engine pack loader in after `Init` (E3b/E14-gated, observed live only).
    let loaders = out
        .lines()
        .find_map(|line| line.strip_prefix("#package.loaders="))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .expect("loader count line");
    assert_eq!(loaders, 4, "stock Lua 5.1 baseline has 4 loaders:\n{out}");
}

#[test]
fn run_subcommand_executes_in_the_synthetic_26_table_globals() {
    let script = temp_script(
        "run",
        r#"
        local actor = _G.Actor
        return 1 + 1, type(actor), actor.AddFaceExpression()
        "#,
    );
    let output = run(&["run", script.to_str().expect("path")]);
    let out = stdout(&output);
    let err = stderr(&output);
    let _ = std::fs::remove_file(&script);
    assert!(
        output.status.success(),
        "run failed:\nstdout:\n{out}\nstderr:\n{err}"
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.first().copied(), Some("2"), "1+1 result:\n{out}");
    assert_eq!(
        lines.get(1).copied(),
        Some("table"),
        "synthetic _G.Actor:\n{out}"
    );
    assert_eq!(
        lines.get(2).copied(),
        Some("Actor"),
        "binding marker result:\n{out}"
    );
    assert!(err.contains("ok"), "expected run status line:\n{err}");
}

#[test]
fn run_subcommand_publishes_the_arg_table() {
    let script = temp_script(
        "args",
        r#"
        return arg ~= nil, arg[0] ~= nil, arg[1], arg[2]
        "#,
    );
    let output = run(&["run", script.to_str().expect("path"), "alpha", "beta"]);
    let _ = std::fs::remove_file(&script);
    let out = stdout(&output);
    assert!(output.status.success(), "run failed: {}", stderr(&output));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines.as_slice(),
        ["true", "true", "alpha", "beta"],
        "arg table:\n{out}"
    );
}

#[test]
fn run_subcommand_keeps_lua_print_and_result_order() {
    // Lua `print` writes to the C runtime's buffered stdout; the CLI flushes it before printing
    // results, so a script's prints must appear before the returned values.
    let script = temp_script("order", r#"print("from-lua"); return "from-result""#);
    let output = run(&["run", script.to_str().expect("path")]);
    let _ = std::fs::remove_file(&script);
    let out = stdout(&output);
    assert!(output.status.success(), "run failed: {}", stderr(&output));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        ["from-lua", "from-result"],
        "stream ordering:\n{out}"
    );
}

#[test]
fn run_subcommand_reports_errors_with_a_traceback_and_nonzero_exit() {
    let script = temp_script("error", "error('cli-boom', 0)");
    let output = run(&["run", script.to_str().expect("path")]);
    let _ = std::fs::remove_file(&script);
    assert!(
        !output.status.success(),
        "a failing chunk must exit non-zero"
    );
    let err = stderr(&output);
    assert!(err.contains("cli-boom"), "missing error message:\n{err}");
    assert!(
        err.contains("stack traceback:"),
        "missing traceback:\n{err}"
    );
    assert!(err.contains("run"), "missing run status line:\n{err}");
}

#[test]
fn run_subcommand_missing_file_fails_closed() {
    let output = run(&["run", "Z:\\definitely-missing\\nope.lua"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("cannot read"),
        "stderr:\n{}",
        stderr(&output)
    );
}

#[test]
fn unknown_subcommand_exits_with_usage_error() {
    let output = run(&["not-a-real-subcommand"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("unknown subcommand"));
}

#[test]
fn abi_subcommand_prints_the_probed_facts() {
    let output = run(&["abi"]);
    let out = stdout(&output);
    assert!(output.status.success(), "abi failed: {}", stderr(&output));
    assert!(out.contains("lua_number_size: 4"), "ABI dump:\n{out}");
    assert!(out.contains("tvalue_size: 8"), "ABI dump:\n{out}");
    assert!(out.contains("FAIL 0"), "ABI checks:\n{out}");
}

#[test]
fn binary_is_a_32bit_i686_pe32_image() {
    // The game is a 32-bit process; everything the fake host links/runs for M0 must be i686. The
    // executable reports its own pointer width in `selftest`, and this checks the PE headers.
    let bytes = std::fs::read(exe()).expect("read fakehost exe");
    assert!(bytes.len() > 0x100);
    assert_eq!(&bytes[0..2], b"MZ", "missing DOS header");
    let e_lfanew = i32::from_le_bytes(bytes[0x3C..0x40].try_into().expect("e_lfanew"));
    let pe = usize::try_from(e_lfanew).expect("PE offset");
    assert_eq!(&bytes[pe..pe + 4], b"PE\0\0", "missing PE signature");
    let machine = u16::from_le_bytes(bytes[pe + 4..pe + 6].try_into().expect("machine"));
    assert_eq!(machine, 0x014C, "expected IMAGE_FILE_MACHINE_I386");
    let optional_magic = u16::from_le_bytes(bytes[pe + 24..pe + 26].try_into().expect("magic"));
    assert_eq!(
        optional_magic, 0x010B,
        "expected PE32 (not PE32+) for a 32-bit host"
    );
    assert!(Path::new(exe()).is_absolute());
}
