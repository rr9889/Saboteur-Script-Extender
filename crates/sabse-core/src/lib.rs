//! SABSE core (SABSE.asi). M0 offline milestone.
//!
//! Owner: Lead (workspace, boot, log, config, PE identity/signature gate, module seams, CI).
//! Lane crates provide the catalogue data (`sabse-catalogue`) and pure model logic (`sabse-modmodel`).
//! The offline fake host (`sabse-fakehost`) drives the `rlib` form of this crate without the game.
//!
//! M0 invariants:
//! - no game launch, no install; every module is testable offline;
//! - no dependency on the game process for anything except the final hook installation path (M0.10 seam);
//! - every engine fact comes from `sabse-catalogue`, never from inline constants.

#![allow(clippy::missing_safety_doc)]

pub mod bindings;
pub mod boot;
pub mod buildgate;
pub mod catalogue_glue;
pub mod config;
pub mod diag;
pub mod exec;
pub mod game;
pub mod hash;
pub mod hooks;
pub mod hud;
pub mod lifecycle;
pub mod log;
pub mod modman;
pub mod native_plugins;
pub mod pe;
pub mod safe_mode;
pub mod storage;
#[cfg(test)]
pub mod testutil;
pub mod vm;

/// Version string of the core (single-sourced; keep in sync with Cargo.toml at release).
pub const SABSE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Target must be 32-bit: the game is an x86 process and Windows cannot load an x64 DLL into it.
const _: () = assert!(
    std::mem::size_of::<usize>() == 4,
    "SABSE core must be built for i686"
);

/// Minimal `DllMain`: **no real work under the loader lock.** Attach only records that the module is
/// present; the actual bootstrap runs on our own worker thread, started by the ASI entry point or (M1+)
/// by the loader thread after `DllMain` returns. Detach only **signals** asynchronous shutdown — it never
/// joins the log writer or performs file I/O on the loader thread (audit MF2).
#[cfg(windows)]
#[no_mangle]
pub extern "stdcall" fn DllMain(
    _module: *mut core::ffi::c_void,
    reason: u32,
    _reserved: *mut core::ffi::c_void,
) -> i32 {
    const DLL_PROCESS_ATTACH: u32 = 1;
    const DLL_PROCESS_DETACH: u32 = 0;
    match reason {
        DLL_PROCESS_ATTACH => {
            // Loader lock: nothing but a panic-free flag touch allowed here.
            ATTACHED.store(true, std::sync::atomic::Ordering::Release);
            1
        }
        DLL_PROCESS_DETACH => {
            // Fire-and-forget: the writer thread writes the detach line and exits without us waiting.
            log::shutdown_async();
            1
        }
        _ => 1,
    }
}

/// True after `DllMain(DLL_PROCESS_ATTACH)` and before detach (diagnostics/tests).
pub static ATTACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Optional ASI entry point (Ultimate ASI Loader calls it during `LoadLibrary`, i.e. **under the loader
/// lock**). It must therefore return immediately: the full bootstrap is spawned onto a worker thread and
/// its result is reported through the log, not the return value. Returns 0 when the worker was started,
/// `Step::Panic` if thread creation failed (fail-closed: no engine features without a boot worker).
#[no_mangle]
pub extern "stdcall" fn SabseInitializeASI() -> i32 {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return 0;
    }
    match std::thread::Builder::new()
        .name("sabse-live".into())
        .spawn(|| {
            let result = boot::bootstrap(&boot::BootOptions::default());
            // Safe mode still needs a clean exit path so one successful recovery run can clear
            // the dirty-run counter. The monitor changes only the window procedure's exit path.
            lifecycle::install_shutdown_monitor();
            if result.engine_features_allowed() && !result.safe_mode.active {
                if let Err(error) = game::install() {
                    let _ = log::error("game", &error);
                }
            }
        }) {
        Ok(_) => 0,
        Err(_) => boot::Step::Panic as i32,
    }
}

/// Ultimate ASI Loader's recognized optional entry point.
#[no_mangle]
pub extern "C" fn InitializeASI() {
    let _ = SabseInitializeASI();
}
