//! Minimal process-window lifecycle monitor.
//!
//! The ASI entry and `DllMain` both run under loader-sensitive conditions, so orderly shutdown
//! bookkeeping is attached from a worker thread to the game's top-level window. Forced process
//! termination still leaves the dirty marker intact and reaches safe mode on the next launch.

use core::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::time::Duration;

type Hwnd = *mut c_void;

static GAME_PID: AtomicU32 = AtomicU32::new(0);
static CANDIDATE: AtomicIsize = AtomicIsize::new(0);
static TARGET: AtomicIsize = AtomicIsize::new(0);
static ORIGINAL: AtomicIsize = AtomicIsize::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
static CLEAN: AtomicBool = AtomicBool::new(false);

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(
        callback: Option<unsafe extern "system" fn(Hwnd, isize) -> i32>,
        data: isize,
    ) -> i32;
    fn GetWindowThreadProcessId(window: Hwnd, pid: *mut u32) -> u32;
    fn IsWindowVisible(window: Hwnd) -> i32;
    fn GetWindowTextW(window: Hwnd, text: *mut u16, max: i32) -> i32;
    fn SetWindowLongW(window: Hwnd, index: i32, value: i32) -> i32;
    fn CallWindowProcW(
        previous: Hwnd,
        window: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize;
}

unsafe extern "system" fn find_game_window(window: Hwnd, _data: isize) -> i32 {
    let mut pid = 0;
    if GetWindowThreadProcessId(window, &mut pid) == 0
        || pid != GAME_PID.load(Ordering::Relaxed)
        || IsWindowVisible(window) == 0
    {
        return 1;
    }
    let mut title = [0u16; 256];
    let length = GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32);
    if length > 0
        && String::from_utf16_lossy(&title[..length as usize])
            .to_ascii_lowercase()
            .starts_with("the saboteur")
    {
        CANDIDATE.store(window as isize, Ordering::Release);
        return 0;
    }
    1
}

unsafe extern "system" fn window_proc(
    window: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    let previous = ORIGINAL.load(Ordering::Acquire) as Hwnd;
    let result = CallWindowProcW(previous, window, message, wparam, lparam);
    const WM_NCDESTROY: u32 = 0x0082;
    if message == WM_NCDESTROY
        && window as isize == TARGET.load(Ordering::Acquire)
        && !CLEAN.swap(true, Ordering::AcqRel)
    {
        let game_dir = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(PathBuf::from));
        if let Some(game_dir) = game_dir {
            let _ = crate::log::info(
                "lifecycle",
                "game window destroyed; recording orderly shutdown",
            );
            crate::boot::shutdown_orderly(Some(&game_dir.join("SABSE/breadcrumb.txt")));
        }
    }
    result
}

unsafe fn try_install() -> bool {
    CANDIDATE.store(0, Ordering::Relaxed);
    let _ = EnumWindows(Some(find_game_window), 0);
    let window = CANDIDATE.load(Ordering::Acquire) as Hwnd;
    if window.is_null() {
        return false;
    }
    if TARGET.load(Ordering::Acquire) == window as isize {
        return true;
    }
    // GWLP_WNDPROC is -4; this target is x86, so SetWindowLongW carries the function pointer.
    let previous = SetWindowLongW(window, -4, window_proc as *const () as usize as i32);
    if previous == 0 {
        return false;
    }
    ORIGINAL.store(previous as isize, Ordering::Release);
    TARGET.store(window as isize, Ordering::Release);
    let _ = crate::log::info(
        "lifecycle",
        "orderly shutdown monitor attached to game window",
    );
    true
}

/// Attach from an ordinary worker, including when core features are in safe mode.
pub fn install_shutdown_monitor() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    GAME_PID.store(std::process::id(), Ordering::Release);
    let _ = std::thread::Builder::new()
        .name("sabse-shutdown-monitor".into())
        .spawn(|| {
            for _ in 0..600 {
                if unsafe { try_install() } {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = crate::log::warn(
                "lifecycle",
                "game window not found; orderly shutdown monitor unavailable",
            );
        });
}
