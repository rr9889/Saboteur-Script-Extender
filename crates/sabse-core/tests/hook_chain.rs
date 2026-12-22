//! Real x86 MinHook composition over an existing E9 detour, entirely in this test process.
//! The pre-existing E9 models another independently owned detour. This does not
//! substitute for the live sab_asi/SABSE ownership and execution-context gate.
#![cfg(all(windows, target_arch = "x86"))]

use core::ffi::c_void;
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

type Function = unsafe extern "C" fn(i32) -> i32;
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ENTRY: AtomicUsize = AtomicUsize::new(0);
static BASE_CALLS: AtomicUsize = AtomicUsize::new(0);
static PRIOR_CALLS: AtomicUsize = AtomicUsize::new(0);
static NEW_CALLS: AtomicUsize = AtomicUsize::new(0);
static REENTRANT: AtomicUsize = AtomicUsize::new(0);
thread_local! { static IN_NEW: Cell<bool> = const { Cell::new(false) }; }

#[inline(never)]
unsafe extern "C" fn synthetic_original(value: i32) -> i32 {
    BASE_CALLS.fetch_add(1, Ordering::SeqCst);
    value * 2
}

#[inline(never)]
unsafe extern "C" fn existing_detour(value: i32) -> i32 {
    PRIOR_CALLS.fetch_add(1, Ordering::SeqCst);
    synthetic_original(value) + 10
}

#[inline(never)]
unsafe extern "C" fn sabse_detour(value: i32) -> i32 {
    NEW_CALLS.fetch_add(1, Ordering::SeqCst);
    let pointer = ORIGINAL.load(Ordering::Acquire);
    if pointer == 0 {
        return -9000;
    }
    let original: Function = std::mem::transmute(pointer);
    if IN_NEW.with(|busy| busy.replace(true)) {
        REENTRANT.fetch_add(1, Ordering::SeqCst);
        return original(value); // bypass only our additional work, preserve the prior owner
    }
    let nested = if value == 7 {
        let entry: Function = std::mem::transmute(ENTRY.load(Ordering::Acquire));
        entry(1)
    } else {
        0
    };
    let result = original(value) + 100 + nested;
    IN_NEW.with(|busy| busy.set(false));
    result
}

#[link(name = "kernel32")]
extern "system" {
    fn VirtualAlloc(at: *mut c_void, size: usize, allocation: u32, protection: u32) -> *mut c_void;
    fn VirtualFree(at: *mut c_void, size: usize, operation: u32) -> i32;
    fn FlushInstructionCache(process: *mut c_void, base: *const c_void, size: usize) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
}

struct TestHook {
    memory: *mut c_void,
    initialized_here: bool,
    created: bool,
}

impl TestHook {
    unsafe fn remove(&mut self) {
        if self.created {
            let _ = minhook_sys::MH_DisableHook(self.memory);
            let _ = minhook_sys::MH_RemoveHook(self.memory);
            self.created = false;
        }
    }
}

impl Drop for TestHook {
    fn drop(&mut self) {
        unsafe {
            self.remove();
            if self.initialized_here {
                let _ = minhook_sys::MH_Uninitialize();
            }
            if !self.memory.is_null() {
                let _ = VirtualFree(self.memory, 0, 0x8000); // MEM_RELEASE
            }
        }
        ORIGINAL.store(0, Ordering::Release);
        ENTRY.store(0, Ordering::Release);
    }
}

#[test]
fn actual_minhook_chains_existing_jump_once_preserves_reentrancy_and_restores_owner() {
    unsafe {
        let memory = VirtualAlloc(std::ptr::null_mut(), 4096, 0x3000, 0x40);
        assert!(!memory.is_null(), "allocate synthetic executable page");
        let mut owned = TestHook {
            memory,
            initialized_here: false,
            created: false,
        };
        let bytes = std::slice::from_raw_parts_mut(memory.cast::<u8>(), 32);
        bytes.fill(0x90);
        bytes[0] = 0xe9;
        let jump = (existing_detour as *const () as usize).wrapping_sub(memory as usize + 5) as u32;
        bytes[1..5].copy_from_slice(&jump.to_le_bytes());
        bytes[5] = 0xc3; // not reached, but bounds the synthetic function
        assert_ne!(FlushInstructionCache(GetCurrentProcess(), memory, 32), 0);
        let before = bytes.to_vec();
        ENTRY.store(memory as usize, Ordering::Release);
        let entry: Function = std::mem::transmute(std::hint::black_box(memory));
        assert_eq!(entry(3), 16, "pre-existing detour is active before MinHook");
        assert_eq!(BASE_CALLS.swap(0, Ordering::SeqCst), 1);
        assert_eq!(PRIOR_CALLS.swap(0, Ordering::SeqCst), 1);

        let status = minhook_sys::MH_Initialize();
        assert!(
            status == minhook_sys::MH_OK || status == minhook_sys::MH_ERROR_ALREADY_INITIALIZED
        );
        owned.initialized_here = status == minhook_sys::MH_OK;
        let mut trampoline = std::ptr::null_mut();
        assert_eq!(
            minhook_sys::MH_CreateHook(memory, sabse_detour as *mut c_void, &mut trampoline),
            minhook_sys::MH_OK,
            "MinHook accepts an existing external E9"
        );
        owned.created = true;
        assert!(!trampoline.is_null());
        ORIGINAL.store(trampoline as usize, Ordering::Release);
        assert_eq!(minhook_sys::MH_EnableHook(memory), minhook_sys::MH_OK);
        assert_eq!(entry(3), 116, "new + prior + original result composition");
        assert_eq!(
            BASE_CALLS.swap(0, Ordering::SeqCst),
            1,
            "original called once"
        );
        assert_eq!(
            PRIOR_CALLS.swap(0, Ordering::SeqCst),
            1,
            "prior owner called once"
        );
        assert_eq!(
            NEW_CALLS.swap(0, Ordering::SeqCst),
            1,
            "new owner called once"
        );

        // A second CreateHook in THIS MinHook instance is refused deterministically;
        // external ownership is represented by the pre-existing E9 above.
        let mut rejected = std::ptr::null_mut();
        assert_eq!(
            minhook_sys::MH_CreateHook(memory, existing_detour as *mut c_void, &mut rejected),
            minhook_sys::MH_ERROR_ALREADY_CREATED
        );
        assert_eq!(
            entry(7),
            136,
            "reentrant invocation preserves both original calls"
        );
        assert_eq!(BASE_CALLS.swap(0, Ordering::SeqCst), 2);
        assert_eq!(PRIOR_CALLS.swap(0, Ordering::SeqCst), 2);
        assert_eq!(NEW_CALLS.swap(0, Ordering::SeqCst), 2);
        assert_eq!(REENTRANT.swap(0, Ordering::SeqCst), 1);

        owned.remove();
        assert_eq!(std::slice::from_raw_parts(memory.cast::<u8>(), 32), &before);
        assert_eq!(
            entry(3),
            16,
            "unhook restores previous owner, not bare original"
        );
        assert_eq!(BASE_CALLS.swap(0, Ordering::SeqCst), 1);
        assert_eq!(PRIOR_CALLS.swap(0, Ordering::SeqCst), 1);
        assert_eq!(NEW_CALLS.swap(0, Ordering::SeqCst), 0);
    }
}
