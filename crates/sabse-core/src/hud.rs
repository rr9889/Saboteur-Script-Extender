//! Owned native HUD entries, game-thread delivery only.
//!
//! ABI/layout evidence: reference sab_asi/src/bodydrag/prompt.rs and
//! docs/bodydrag-context-prompt-investigation-2026-10-27.md. Addresses and fingerprints are
//! resolved from sabse-catalogue; no native calls occur until `verify` succeeds.
use core::ffi::c_void;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX_OWNERS: usize = 32;
const MAX_UNITS: usize = 120;
const PROMPT_SLOT: u32 = 0x13;
const WIDGET_BYTES: usize = 0xc90;
const ENTRY_COUNT_OFFSET: usize = 0xc88;
static ENABLED: AtomicBool = AtomicBool::new(false);
static STATE: OnceLock<Mutex<Service>> = OnceLock::new();

#[derive(Default)]
struct Service {
    entries: BTreeMap<String, Entry>,
    invalidate: bool,
}
struct Request {
    text: String,
    until: Option<Instant>,
}
struct Entry {
    prompt: Prompt,
    request: Option<Request>,
}
struct Prompt {
    widget: usize,
    id: i32,
    text: String,
}
impl Default for Prompt {
    fn default() -> Self {
        Self {
            widget: 0,
            id: -1,
            text: String::new(),
        }
    }
}
fn state() -> &'static Mutex<Service> {
    STATE.get_or_init(|| Mutex::new(Service::default()))
}
fn address(name: &str) -> Result<usize, String> {
    sabse_catalogue::addresses()
        .iter()
        .find(|a| a.names.contains(&name))
        .map(|a| a.va as usize)
        .ok_or_else(|| format!("HUD catalogue address missing: {name}"))
}

#[repr(C)]
struct MemoryInfo {
    base: *mut c_void,
    allocation_base: *mut c_void,
    allocation_protect: u32,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}
#[link(name = "kernel32")]
extern "system" {
    fn VirtualQuery(address: *const c_void, out: *mut MemoryInfo, length: usize) -> usize;
}
unsafe fn mapped(at: usize, size: usize, execute: bool) -> bool {
    if at == 0 || size == 0 {
        return false;
    }
    let Some(end) = at.checked_add(size) else {
        return false;
    };
    let mut info: MemoryInfo = core::mem::zeroed();
    if VirtualQuery(
        at as *const c_void,
        &mut info,
        core::mem::size_of::<MemoryInfo>(),
    ) == 0
    {
        return false;
    }
    info.state == 0x1000
        && info.protect & (0x100 | 0x01) == 0
        && (!execute || info.protect & 0xf0 != 0)
        && (info.base as usize)
            .checked_add(info.region_size)
            .is_some_and(|region_end| end <= region_end)
}
unsafe fn read(at: usize) -> Option<u32> {
    mapped(at, 4, false).then(|| core::ptr::read_unaligned(at as *const u32))
}

/// Verify all called entry points before native delivery. Call only in the supported game process.
pub unsafe fn verify() -> Result<(), String> {
    ENABLED.store(false, Ordering::Release);
    for name in [
        "GET_HUD_OBJECT",
        "HAS_PROMPT",
        "ADD_PROMPT",
        "UPDATE_PROMPT",
        "CLEAR_PROMPT",
    ] {
        let spec = sabse_catalogue::addresses()
            .iter()
            .find(|a| a.names.contains(&name))
            .ok_or_else(|| format!("HUD catalogue entry missing: {name}"))?;
        let at = spec.va as usize;
        if spec.expected_bytes.is_empty()
            || !mapped(at, spec.expected_bytes.len(), true)
            || core::slice::from_raw_parts(at as *const u8, spec.expected_bytes.len())
                != spec.expected_bytes
        {
            return Err(format!("HUD signature mismatch: {name}"));
        }
    }
    let global = address("HUD_MANAGER")?;
    if !mapped(global, 4, false) {
        return Err("HUD manager global unmapped".into());
    }
    ENABLED.store(true, Ordering::Release);
    Ok(())
}
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// Queue a mod-owned message. 0 seconds stays until replaced/cleaned; positive durations <= one hour.
/// Success means queued, not visually confirmed. Native work is performed by `tick` only.
pub fn show(owner: &str, text: &str, seconds: f32) -> Result<(), String> {
    if owner.is_empty()
        || owner.len() > 128
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err("invalid HUD owner".into());
    }
    if !seconds.is_finite() || !(0.0..=3600.0).contains(&seconds) {
        return Err("HUD duration must be 0..3600 finite seconds".into());
    }
    if !enabled() {
        return Err("native HUD unavailable".into());
    }
    let mut service = state().lock().unwrap_or_else(|p| p.into_inner());
    if !service.entries.contains_key(owner) && service.entries.len() >= MAX_OWNERS {
        return Err("HUD owner limit reached".into());
    }
    let entry = service
        .entries
        .entry(owner.to_string())
        .or_insert_with(|| Entry {
            prompt: Prompt::default(),
            request: None,
        });
    entry.request = if text.is_empty() {
        None
    } else {
        Some(Request {
            text: text.to_string(),
            until: (seconds > 0.0).then(|| Instant::now() + Duration::from_secs_f32(seconds)),
        })
    };
    Ok(())
}

/// Clear only this owner's pending/native entry on the next game-thread tick.
pub fn cleanup(owner: &str) {
    let mut service = state().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(entry) = service.entries.get_mut(owner) {
        entry.request = None;
    }
}

/// Forget widget IDs when engine objects are recreated; stale IDs must never clear new stock prompts.
pub fn invalidate() {
    state().lock().unwrap_or_else(|p| p.into_inner()).invalidate = true;
}

/// Escape native binding markup and fit UTF-16 without splitting surrogate pairs.
pub fn wide(text: &str) -> Vec<u16> {
    let mut out = Vec::with_capacity(MAX_UNITS + 1);
    for c in text.chars() {
        let c = match c {
            '<' => '(',
            '>' => ')',
            '\0' => ' ',
            c => c,
        };
        let mut units = [0; 2];
        let encoded = c.encode_utf16(&mut units);
        if out.len() + encoded.len() > MAX_UNITS {
            break;
        }
        out.extend_from_slice(encoded);
    }
    out.push(0);
    out
}

unsafe fn widget() -> Option<usize> {
    let manager = read(address("HUD_MANAGER").ok()?)? as usize;
    if !mapped(manager, 0x34 + 4 * (PROMPT_SLOT as usize + 1), false) {
        return None;
    }
    let get: unsafe extern "thiscall" fn(usize, u32) -> usize =
        core::mem::transmute(address("GET_HUD_OBJECT").ok()?);
    let w = get(manager, PROMPT_SLOT);
    if !mapped(w, WIDGET_BYTES, false) {
        return None;
    }
    let vtable = read(w)? as usize;
    let ready = read(vtable.checked_add(8)?)? as usize;
    if !mapped(ready, 1, true) {
        return None;
    }
    let ready: unsafe extern "thiscall" fn(usize) -> u8 = core::mem::transmute(ready);
    (ready(w) != 0).then_some(w)
}

impl Prompt {
    unsafe fn set(&mut self, widget: Option<usize>, text: Option<&str>) -> Option<String> {
        let Some(w) = widget else {
            let was = self.id != -1;
            *self = Self::default();
            return was.then(|| "widget unavailable; forgot stale entry".into());
        };
        if self.widget != w {
            *self = Self {
                widget: w,
                ..Self::default()
            };
        }
        let has: unsafe extern "thiscall" fn(usize, i32) -> u8 =
            core::mem::transmute(address("HAS_PROMPT").ok()?);
        let alive = self.id != -1 && has(w, self.id) != 0;
        let Some(text) = text else {
            if alive {
                let clear: unsafe extern "thiscall" fn(usize, i32) -> u8 =
                    core::mem::transmute(address("CLEAR_PROMPT").ok()?);
                clear(w, self.id);
            }
            let was = self.id != -1;
            *self = Self {
                widget: w,
                ..Self::default()
            };
            return was.then(|| "cleared owned entry".into());
        };
        if alive && self.text == text {
            return None;
        }
        let buffer = wide(text);
        if alive {
            let update: unsafe extern "thiscall" fn(
                usize,
                i32,
                f32,
                *const u16,
                *const u16,
                u8,
            ) -> u8 = core::mem::transmute(address("UPDATE_PROMPT").ok()?);
            if update(w, self.id, 0.0, buffer.as_ptr(), core::ptr::null(), 1) != 0 {
                self.text = text.to_string();
                return Some(format!("updated entry {}: {text}", self.id));
            }
            // An entry that still belongs to us must not leak if the native update refused.
            let clear: unsafe extern "thiscall" fn(usize, i32) -> u8 =
                core::mem::transmute(address("CLEAR_PROMPT").ok()?);
            clear(w, self.id);
            self.id = -1;
            self.text.clear();
            return Some("owned update refused; cleared and retrying next tick".into());
        }
        if read(w + ENTRY_COUNT_OFFSET).is_none_or(|count| count >= 4) {
            if self.text == "<full>" {
                return None;
            }
            self.id = -1;
            self.text = "<full>".into();
            return Some("widget full; waiting without evicting stock entries".into());
        }
        let add: unsafe extern "thiscall" fn(usize, f32, f32, *const u16, *const u16, u32) -> i32 =
            core::mem::transmute(address("ADD_PROMPT").ok()?);
        let id = add(w, 0.0, 0.0, buffer.as_ptr(), core::ptr::null(), 0);
        if id == -1 {
            return None;
        }
        self.id = id;
        self.text = text.to_string();
        Some(format!("added entry {id}: {text}"))
    }
}

/// Deliver queued messages, retry a full widget, and expire/clear owned entries. Game thread only.
pub unsafe fn tick() {
    if !enabled() {
        return;
    }
    let Ok(mut service) = state().try_lock() else {
        return;
    };
    if service.invalidate {
        for entry in service.entries.values_mut() {
            entry.prompt = Prompt::default();
        }
        service.invalidate = false;
    }
    let widget = widget();
    let now = Instant::now();
    for (owner, entry) in &mut service.entries {
        if entry
            .request
            .as_ref()
            .and_then(|r| r.until)
            .is_some_and(|until| now >= until)
        {
            entry.request = None;
        }
        if let Some(line) = entry
            .prompt
            .set(widget, entry.request.as_ref().map(|r| r.text.as_str()))
        {
            let _ = crate::log::info("hud", &format!("owner={owner} {line}"));
        }
    }
    service
        .entries
        .retain(|_, entry| entry.request.is_some() || entry.prompt.id != -1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_text_sanitizes_markup_nuls_and_surrogate_boundary() {
        let buffer = wide("target <TARG>\0 x");
        assert_eq!(
            String::from_utf16(&buffer[..buffer.len() - 1]).unwrap(),
            "target (TARG)  x"
        );
        let long = format!("{}😀", "a".repeat(119));
        let buffer = wide(&long);
        assert_eq!(buffer.len(), 120); // 119 ASCII units plus NUL; no dangling surrogate
        assert_eq!(*buffer.last().unwrap(), 0);
        assert_eq!(wide(&"a".repeat(200)).len(), MAX_UNITS + 1);
    }

    #[test]
    fn queue_refuses_invalid_owner_duration_and_unverified_native_delivery() {
        assert!(show("../foreign", "test", 1.0).is_err());
        assert!(show("valid", "test", f32::NAN).is_err());
        assert!(show("valid", "test", -1.0).is_err());
        assert!(show("valid", "test", 3601.0).is_err());
        assert!(show("valid", "test", 1.0).is_err());
    }
}
