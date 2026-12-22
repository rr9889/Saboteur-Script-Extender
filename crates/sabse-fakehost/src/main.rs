//! `sabse-fakehost` — offline fake Lua host CLI (SABSE M0.6 + M1-offline smoke).
//!
//! Subcommands:
//! - `selftest` — full ABI/float/stack/traceback/synthetic-VM acceptance suite; prints one line per
//!   check and machine-readable `PASS <n>` / `FAIL <n>` summary lines. Exit 0 only on full pass.
//! - `smoke` — M1-offline integration: boots the real core, verifies the catalogue against the
//!   synthetic VM, replays binding registries across VM generations, and drives the console model
//!   and mod manager through the fake VM. Prints `PASS <n>` / `FAIL <n>` and exits 0 only on success.
//! - `run <file.lua> [args...]` — execute a Lua file in the synthetic 26-table `_G` VM with the
//!   C-side `debug.traceback` error handler (recipe A2.2); prints the chunk's results.
//! - `dump-loaders` — print `package.path`, `#package.loaders` and loader identities (the offline
//!   baseline for the live-session loader protocol; the game's spliced loader list is E3b/E14-gated).
//! - `abi` — print the probed ABI facts and ABI checks without running the rest of the suite.
//! - `version` / `help` — identity and usage.

use std::process::ExitCode;

use sabse_fakehost::lua::Lua;
use sabse_fakehost::{abi, catalogue, selftest, smoke, synthetic, vendor, vm};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("selftest") => cmd_selftest(),
        Some("smoke") => cmd_smoke(),
        Some("run") => cmd_run(&args[1..]),
        Some("dump-loaders") => cmd_dump_loaders(),
        Some("abi") => cmd_abi(),
        Some("version") | Some("--version") | Some("-V") => {
            print_identity();
            ExitCode::SUCCESS
        }
        None | Some("help") | Some("--help") | Some("-h") => {
            print_usage();
            if args.is_empty() {
                ExitCode::from(2)
            } else {
                ExitCode::SUCCESS
            }
        }
        Some(other) => {
            eprintln!("sabse-fakehost: unknown subcommand `{other}`");
            print_usage();
            ExitCode::from(2)
        }
    }
}

fn print_identity() {
    println!(
        "sabse-fakehost {} (SABSE offline fake Lua host: M0.6 selftest + M1-offline smoke)",
        sabse_fakehost::FAKEHOST_VERSION
    );
    println!("  core: {}", sabse_fakehost::sabse_core_version());
    println!(
        "  lua:  vendored stock Lua 5.1.0, {} (tarball sha256 {}…)",
        vendor::LUA_UPSTREAM,
        &vendor::LUA_TARBALL_SHA256[..8]
    );
    println!("  abi:  {}", sabse_fakehost::GAME_LUA_ABI);
    println!(
        "  _G:   synthetic {} tables / {} bindings via sabse-catalogue (frozen EngineCatalog.json sha256 {}…)",
        catalogue::FROZEN_TABLE_COUNT,
        catalogue::FROZEN_BINDING_COUNT,
        &catalogue::CATALOGUE_SHA256[..8]
    );
}

fn print_usage() {
    eprintln!(
        "\
sabse-fakehost {} — offline fake Lua host for SABSE (M0.6)

USAGE:
    sabse-fakehost selftest
    sabse-fakehost smoke
    sabse-fakehost run <file.lua> [args...]
    sabse-fakehost dump-loaders
    sabse-fakehost abi
    sabse-fakehost version

The VM is the provenance-pinned stock Lua 5.1.0 source compiled with the game's ABI
(lua_Number=float, 8-byte TValue, 32-bit size_t) by build.rs, with the stock luaL_openlibs
surface and a synthetic `_G` containing the 26 engine namespace tables and 898 binding names
from the frozen sabotage catalogue (via sabse-catalogue). `smoke` additionally drives the real
SABSE core seams (boot, catalogue verification, binding registry, VM generations, exec queue,
console model, mod manager) against it. It does NOT contain the game engine: binding functions
are markers, and no in-game behaviour is proven by this host.",
        sabse_fakehost::FAKEHOST_VERSION
    );
}

fn cmd_selftest() -> ExitCode {
    print_identity();
    println!();
    let checks = selftest::run();
    print!("{}", checks.report());
    if checks.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_smoke() -> ExitCode {
    print_identity();
    println!();
    println!(
        "# M1-offline smoke: real SABSE core seams (boot/catalogue/bindings/vm/exec/modman) against the fake Lua VM"
    );
    let started = std::time::Instant::now();
    let checks = smoke::run();
    print!("{}", checks.report());
    eprintln!(
        "[smoke] {} check(s) in {} ms; scratch workspace cleaned = {}",
        checks.total(),
        started.elapsed().as_millis(),
        checks.is_ok()
    );
    if checks.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_abi() -> ExitCode {
    let facts = abi::AbiFacts::probe();
    println!("{facts:#?}");
    let mut checks = abi::static_checks();
    checks.append(facts.checks());
    print!("{}", checks.report());
    if checks.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_dump_loaders() -> ExitCode {
    print_identity();
    println!();
    let lua = match open_synthetic_vm() {
        Ok(lua) => lua,
        Err(err) => {
            eprintln!("sabse-fakehost dump-loaders: {err}");
            return ExitCode::FAILURE;
        }
    };
    let facts = abi::AbiFacts::probe();
    println!("# fake-host loader baseline (stock Lua 5.1.0, live game loaders are E3b/E14-gated)");
    println!(
        "# abi lua_Number={} TValue={} size_t={}",
        facts.lua_number_size, facts.tvalue_size, facts.size_t_size
    );
    match vm::dump_loaders(&lua) {
        Ok(dump) => {
            println!("{dump}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("sabse-fakehost dump-loaders: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_run(args: &[String]) -> ExitCode {
    let Some(script) = args.first() else {
        eprintln!("sabse-fakehost run: missing <file.lua>");
        print_usage();
        return ExitCode::from(2);
    };
    let script_path = std::path::Path::new(script);
    let lua = match open_synthetic_vm() {
        Ok(lua) => lua,
        Err(err) => {
            eprintln!("sabse-fakehost run: {err}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = set_arg_global(&lua, script, &args[1..]) {
        eprintln!("sabse-fakehost run: cannot publish `arg`: {err}");
        return ExitCode::FAILURE;
    }
    let outcome = vm::run_lua_file(&lua, script_path);
    // Lua's `print` uses the C runtime's buffered stdout; flush it before the Rust CLI prints, so
    // script output and returned results stay in execution order.
    vm::flush_c_stdout();
    match outcome {
        Ok(results) => {
            for value in &results {
                println!("{}", value.render());
            }
            eprintln!(
                "[run] {} ok ({} result(s), synthetic 26-table _G)",
                script_path.display(),
                results.len()
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!(
                "[run] {} FAILED — {} phase, status {} ({})",
                script_path.display(),
                match err.phase {
                    vm::ChunkPhase::Load => "load",
                    vm::ChunkPhase::Run => "run",
                },
                err.status,
                vm::status_name(err.status)
            );
            eprintln!("{}", err.message);
            ExitCode::FAILURE
        }
    }
}

/// Create the fake VM: stock Lua 5.1.0 + stdlib + synthetic 26-table `_G`.
fn open_synthetic_vm() -> Result<Lua, String> {
    let lua = Lua::new_with_stdlib()?;
    let published = synthetic::publish(&lua)?;
    debug_assert_eq!(published.tables, catalogue::FROZEN_TABLE_COUNT);
    debug_assert_eq!(published.bindings, catalogue::FROZEN_BINDING_COUNT);
    Ok(lua)
}

/// Publish the Lua `arg` table (`arg[0]` = script path, `arg[1..]` = extra arguments).
fn set_arg_global(lua: &Lua, script: &str, extra: &[String]) -> Result<(), String> {
    let base = lua.top();
    lua.create_table(1 + extra.len(), 0);
    lua.push_integer(0);
    lua.push_str(script);
    lua.set_table(-3);
    for (index, value) in extra.iter().enumerate() {
        lua.push_number((index + 1) as f32);
        lua.push_str(value);
        lua.set_table(-3);
    }
    lua.globals_set("arg")?;
    assert_eq!(
        lua.top(),
        base,
        "arg table publication must balance the stack"
    );
    Ok(())
}
