//! Native plugin host: inspect immutable metadata before running native code,
//! negotiate a sized C ABI, and deliver generation-scoped work on the game thread.
//!
//! Plugins are trusted native code. Rust panic containment around host services
//! does not catch access violations or repair memory corruption in a plugin.
//! Every loaded module and host context is retained until process exit.

use core::ffi::{c_char, c_void};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::thread::{self, ThreadId};

use crate::{hash, pe::PeImage};

pub const ABI_VERSION: u32 = 1;
pub const API_VERSION: u32 = 0x0001_0001;
pub const INFO_MAGIC: u32 = 0x5341_4250;
pub const INFO_BYTES: usize = 176;
pub const QUEUE_CAPACITY: usize = 256;
pub const OK: i32 = 0;
pub const INVALID: i32 = -1;
pub const UNAVAILABLE: i32 = -2;
pub const STALE: i32 = -3;
pub const FULL: i32 = -4;
pub const DISABLED: i32 = -5;
pub const WRONG_THREAD: i32 = -6;
pub const INTERNAL: i32 = -7;
pub const CONFLICT: i32 = -8;
pub const MAX_VALUES: usize = 16;
pub const MAX_STRING_BYTES: usize = 4095;
pub const EVENT_VM_READY: u32 = 1;
pub const EVENT_DISABLED: u32 = 2;
pub const EVENT_ACTION_RESULT: u32 = 3;
pub const EVENT_SHUTDOWN: u32 = 4;

#[repr(C)]
pub struct HostApi {
    pub struct_size: u32,
    pub abi_version: u32,
    pub api_version: u32,
    pub context: usize,
    pub log: unsafe extern "C" fn(usize, u32, *const c_char) -> i32,
    pub capability: unsafe extern "C" fn(usize, *const c_char) -> i32,
    pub queue_action: unsafe extern "C" fn(usize, u32, u32, *const c_char, *const c_char) -> i32,
    // API 1.1: only appended; API1.0 plugins retain the exact prefix layout.
    pub register_function: unsafe extern "C" fn(usize, *const NativeFunction) -> i32,
}

/// Borrowed scalar views for one native invocation. Strings are copied by the host
/// immediately after callback return and must remain valid until that copy finishes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeValue {
    pub kind: u32, // 0=nil, 1=boolean (number 0/1), 2=f32, 3=UTF-8 string
    pub number: f32,
    pub string: *const c_char,
    pub string_bytes: u32,
}

impl Default for NativeValue {
    fn default() -> Self {
        Self {
            kind: 0,
            number: 0.0,
            string: std::ptr::null(),
            string_bytes: 0,
        }
    }
}

#[repr(C)]
pub struct NativeCallContext {
    pub struct_size: u32,
    pub generation: u32,
}

pub type NativeFunctionFn = unsafe extern "C" fn(
    usize,
    *const NativeCallContext,
    *const NativeValue,
    u32,
    *mut NativeValue,
    u32,
    *mut u32,
) -> i32;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeFunction {
    pub struct_size: u32,
    pub name: *const c_char,
    pub min_args: u32,
    pub max_args: u32,
    pub callback: Option<NativeFunctionFn>,
    pub user: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScalarValue {
    Nil,
    Bool(bool),
    Number(f32),
    String(String),
}

#[derive(Clone, Copy)]
struct RegisteredFunction {
    callback: NativeFunctionFn,
    user: usize,
    min_args: u32,
    max_args: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeEvent {
    pub struct_size: u32,
    pub event_type: u32,
    pub generation: u32,
    pub result: i32,
    pub request_id: u32,
}

impl NativeEvent {
    fn new(event_type: u32, generation: u32, result: i32, request_id: u32) -> Self {
        Self {
            struct_size: std::mem::size_of::<Self>() as u32,
            event_type,
            generation,
            result,
            request_id,
        }
    }
}

type LoadFn = unsafe extern "C" fn(*const HostApi) -> i32;
type EventFn = unsafe extern "C" fn(*const NativeEvent);
type TickFn = unsafe extern "C" fn(u32, f32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInfo {
    pub name: String,
    pub version: String,
    pub author: String,
    pub required_api: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError(pub String);
impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PluginError {}

fn invalid(why: &str) -> PluginError {
    PluginError(why.to_string())
}

fn word(d: &[u8], o: usize) -> Result<u32, PluginError> {
    let b = d
        .get(o..o.checked_add(4).ok_or_else(|| invalid("offset overflow"))?)
        .ok_or_else(|| invalid("truncated record"))?;
    Ok(u32::from_le_bytes(b.try_into().unwrap()))
}

fn field(d: &[u8]) -> Result<String, PluginError> {
    let end = d
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| invalid("unterminated metadata string"))?;
    let s = std::str::from_utf8(&d[..end]).map_err(|_| invalid("metadata is not UTF-8"))?;
    if s.is_empty() || s.chars().any(char::is_control) {
        return Err(invalid("empty or control-character metadata"));
    }
    Ok(s.to_owned())
}

pub fn parse_info(d: &[u8]) -> Result<PluginInfo, PluginError> {
    if d.len() < INFO_BYTES || word(d, 0)? != INFO_MAGIC {
        return Err(invalid("missing SABSE plugin metadata magic/size"));
    }
    let size = word(d, 4)? as usize;
    if !(INFO_BYTES..=4096).contains(&size) || size > d.len() {
        return Err(invalid("unsupported metadata size"));
    }
    if word(d, 8)? != ABI_VERSION {
        return Err(invalid("plugin ABI major mismatch"));
    }
    let required_api = word(d, 12)?;
    if required_api >> 16 != API_VERSION >> 16 || required_api > API_VERSION {
        return Err(invalid("plugin requires an incompatible/newer API"));
    }
    let name = field(&d[16..80])?;
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err(invalid("plugin name must be an ASCII identifier"));
    }
    Ok(PluginInfo {
        name,
        version: field(&d[80..112])?,
        author: field(&d[112..176])?,
        required_api,
    })
}

struct Export<'a> {
    rva: u32,
    bytes: &'a [u8],
}

fn rva_bytes(image: &PeImage, rva: u32, len: usize) -> Result<&[u8], PluginError> {
    let va = image
        .image_base
        .checked_add(rva)
        .ok_or_else(|| invalid("RVA overflow"))?;
    image
        .bytes_at_va(va, len)
        .ok_or_else(|| invalid("export RVA outside file-backed section"))
}

fn export<'a>(
    image: &'a PeImage,
    name: &str,
    len: usize,
) -> Result<Option<Export<'a>>, PluginError> {
    let data = image.data();
    let pe = word(data, 0x3c)? as usize;
    let opt = pe
        .checked_add(24)
        .ok_or_else(|| invalid("PE offset overflow"))?;
    if word(data, opt + 92)? == 0 {
        return Err(invalid("PE has no export directory"));
    }
    let dir = word(data, opt + 96)?;
    let dir_size = word(data, opt + 100)?;
    if dir == 0 || dir_size < 40 {
        return Err(invalid("PE has no export directory"));
    }
    let table = rva_bytes(image, dir, 40)?;
    let functions = word(table, 20)?;
    let names = word(table, 24)?;
    if functions > 65536 || names > 65536 {
        return Err(invalid("export table exceeds limits"));
    }
    let funcs = rva_bytes(image, word(table, 28)?, functions as usize * 4)?;
    let name_rvas = rva_bytes(image, word(table, 32)?, names as usize * 4)?;
    let ordinals = rva_bytes(image, word(table, 36)?, names as usize * 2)?;
    let mut found = None;
    for i in 0..names as usize {
        // Read only the bounded target name, not an arbitrary potentially huge export string.
        let ptr = word(name_rvas, i * 4)?;
        let Ok(label) = rva_bytes(image, ptr, name.len() + 1) else {
            continue;
        };
        if &label[..name.len()] != name.as_bytes() || label[name.len()] != 0 {
            continue;
        }
        if found.is_some() {
            return Err(invalid("duplicate export name"));
        }
        let ord = u16::from_le_bytes(ordinals[i * 2..i * 2 + 2].try_into().unwrap()) as u32;
        if ord >= functions {
            return Err(invalid("export ordinal exceeds function table"));
        }
        let rva = word(funcs, ord as usize * 4)?;
        if rva == 0
            || (rva >= dir
                && rva
                    < dir
                        .checked_add(dir_size)
                        .ok_or_else(|| invalid("export overflow"))?)
        {
            return Err(invalid("null or forwarded plugin export"));
        }
        found = Some(Export {
            rva,
            bytes: rva_bytes(image, rva, len)?,
        });
    }
    Ok(found)
}

/// Pure offline preflight. No DLL entry point or dependency is executed here.
pub fn inspect_plugin(bytes: Vec<u8>) -> Result<PluginInfo, PluginError> {
    let image = PeImage::parse(bytes).map_err(|e| PluginError(e.to_string()))?;
    if !image.is_x86() || image.characteristics & 0x2000 == 0 {
        return Err(invalid("native plugin must be an i386 PE DLL"));
    }
    let meta = export(&image, "SABSEPlugin_Info", INFO_BYTES)?
        .ok_or_else(|| invalid("SABSEPlugin_Info data export missing"))?;
    let meta_va = image
        .image_base
        .checked_add(meta.rva)
        .ok_or_else(|| invalid("metadata RVA overflow"))?;
    let sec = image
        .section_containing(meta_va)
        .ok_or_else(|| invalid("metadata section missing"))?;
    if sec.is_executable() || sec.is_writable() {
        return Err(invalid("metadata must be in a read-only data section"));
    }
    let size = word(meta.bytes, 4)? as usize;
    if !(INFO_BYTES..=4096).contains(&size) {
        return Err(invalid("unsupported metadata size"));
    }
    let info = parse_info(rva_bytes(&image, meta.rva, size)?)?;
    let load = export(&image, "SABSEPlugin_Load", 1)?
        .ok_or_else(|| invalid("SABSEPlugin_Load missing"))?;
    for (name, item) in [
        ("SABSEPlugin_Load", Some(load)),
        ("SABSEPlugin_Event", export(&image, "SABSEPlugin_Event", 1)?),
        ("SABSEPlugin_Tick", export(&image, "SABSEPlugin_Tick", 1)?),
    ] {
        if let Some(item) = item {
            let va = image
                .image_base
                .checked_add(item.rva)
                .ok_or_else(|| invalid("code RVA overflow"))?;
            if !image
                .section_containing(va)
                .is_some_and(|s| s.is_executable())
            {
                return Err(PluginError(format!("{name} is not executable code")));
            }
        }
    }
    Ok(info)
}

#[derive(Debug, Clone)]
pub struct NativeAction {
    pub plugin_id: u32,
    pub plugin_name: String,
    pub generation: u32,
    pub request_id: u32,
    pub action: String,
    pub payload: String,
}

pub struct HostServices {
    /// Immutable advertised capabilities. Include `action.NAME` only for handlers root can execute.
    pub capabilities: Vec<String>,
    pub logger: fn(&str, u32, &str),
}

fn default_logger(name: &str, level: u32, text: &str) {
    let severity = match level {
        1 => crate::log::Level::Warn,
        2 => crate::log::Level::Error,
        _ => crate::log::Level::Info,
    };
    let _ = crate::log::log(severity, &format!("native.{name}"), text);
}
impl Default for HostServices {
    fn default() -> Self {
        Self {
            capabilities: vec!["native.sdk.1".into()],
            logger: default_logger,
        }
    }
}

struct Shared {
    generation: AtomicU32,
    actions: Mutex<ActionQueue>,
    capabilities: BTreeSet<String>,
    logger: fn(&str, u32, &str),
    functions: Mutex<BTreeMap<(u32, String), RegisteredFunction>>,
}
#[derive(Default)]
struct ActionQueue {
    items: VecDeque<NativeAction>,
    pending: BTreeSet<(u32, u32)>,
}
struct Context {
    id: u32,
    name: String,
    active: AtomicBool,
    shared: Arc<Shared>,
    registration_open: AtomicBool,
    load_thread: ThreadId,
}

unsafe extern "C" fn host_register(ctx: usize, function: *const NativeFunction) -> i32 {
    boundary(|| {
        let Ok(c) = context(ctx) else { return INVALID };
        if !c.active.load(Ordering::Acquire) {
            return DISABLED;
        }
        if !c.registration_open.load(Ordering::Acquire) {
            return INVALID;
        }
        if c.load_thread != thread::current().id() {
            return WRONG_THREAD;
        }
        if function.is_null() {
            return INVALID;
        }
        if std::ptr::read_unaligned(function.cast::<u32>())
            < std::mem::size_of::<NativeFunction>() as u32
        {
            return INVALID;
        }
        let function = std::ptr::read_unaligned(function);
        let Some(callback) = function.callback else {
            return INVALID;
        };
        if function.min_args > function.max_args || function.max_args as usize > MAX_VALUES {
            return INVALID;
        }
        let Ok(name) = text_arg(function.name, 127) else {
            return INVALID;
        };
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            return INVALID;
        }
        let mut functions = match c.shared.functions.try_lock() {
            Ok(f) => f,
            Err(TryLockError::WouldBlock) => return FULL,
            Err(TryLockError::Poisoned(_)) => return INTERNAL,
        };
        if functions.contains_key(&(c.id, name.clone())) {
            return CONFLICT;
        }
        if functions.len() >= 256 || functions.keys().filter(|(id, _)| *id == c.id).count() >= 64 {
            return FULL;
        }
        functions.insert(
            (c.id, name),
            RegisteredFunction {
                callback,
                user: function.user,
                min_args: function.min_args,
                max_args: function.max_args,
            },
        );
        OK
    })
}

/// The pointer arguments come from trusted plugins. Invalid pointers/native faults cannot be
/// contained by catch_unwind; it only prevents Rust panics from crossing the ABI.
unsafe fn text_arg(ptr: *const c_char, max: usize) -> Result<String, i32> {
    if ptr.is_null() {
        return Err(INVALID);
    }
    for len in 0..=max {
        if *ptr.add(len) == 0 {
            let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len);
            return std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| INVALID);
        }
    }
    Err(INVALID)
}
fn boundary(f: impl FnOnce() -> i32) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(INTERNAL)
}
unsafe fn context<'a>(ctx: usize) -> Result<&'a Context, i32> {
    if ctx == 0 {
        Err(INVALID)
    } else {
        Ok(&*(ctx as *const Context))
    }
}
unsafe extern "C" fn host_log(ctx: usize, level: u32, text: *const c_char) -> i32 {
    boundary(|| {
        let Ok(c) = context(ctx) else { return INVALID };
        let Ok(s) = text_arg(text, 4095) else {
            return INVALID;
        };
        if !c.active.load(Ordering::Acquire) {
            return DISABLED;
        }
        (c.shared.logger)(&c.name, level, &s);
        OK
    })
}
unsafe extern "C" fn host_capability(ctx: usize, name: *const c_char) -> i32 {
    boundary(|| {
        let Ok(c) = context(ctx) else { return INVALID };
        let Ok(s) = text_arg(name, 127) else {
            return INVALID;
        };
        if !c.active.load(Ordering::Acquire) {
            return DISABLED;
        }
        i32::from(c.shared.capabilities.contains(&s))
    })
}
unsafe extern "C" fn host_queue(
    ctx: usize,
    generation: u32,
    request_id: u32,
    action: *const c_char,
    payload: *const c_char,
) -> i32 {
    boundary(|| {
        let Ok(c) = context(ctx) else { return INVALID };
        if !c.active.load(Ordering::Acquire) {
            return DISABLED;
        }
        if generation == 0 || generation != c.shared.generation.load(Ordering::Acquire) {
            return STALE;
        }
        if request_id == 0 {
            return INVALID;
        }
        let Ok(action) = text_arg(action, 127) else {
            return INVALID;
        };
        let Ok(payload) = text_arg(payload, 4095) else {
            return INVALID;
        };
        if action.is_empty()
            || !action
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            return INVALID;
        }
        if !c.shared.capabilities.contains(&format!("action.{action}")) {
            return UNAVAILABLE;
        }
        let mut q = match c.shared.actions.try_lock() {
            Ok(q) => q,
            Err(TryLockError::WouldBlock) => return FULL,
            Err(TryLockError::Poisoned(_)) => return INTERNAL,
        };
        // Recheck while owning the queue: a concurrent generation change cannot add stale work unnoticed.
        if generation != c.shared.generation.load(Ordering::Acquire) {
            return STALE;
        }
        if !c.active.load(Ordering::Acquire) {
            return DISABLED;
        }
        if q.pending.len() >= QUEUE_CAPACITY {
            return FULL;
        }
        if !q.pending.insert((c.id, request_id)) {
            return INVALID;
        }
        q.items.push_back(NativeAction {
            plugin_id: c.id,
            plugin_name: c.name.clone(),
            generation,
            request_id,
            action,
            payload,
        });
        OK
    })
}

struct LoadedPlugin {
    info: PluginInfo,
    path: PathBuf,
    sha256: String,
    module: usize,
    context: &'static Context,
    event: Option<EventFn>,
    tick: Option<TickFn>,
}

#[derive(Debug, Clone)]
pub struct PluginStatus {
    pub id: u32,
    pub info: PluginInfo,
    pub path: PathBuf,
    pub sha256: String,
    pub enabled: bool,
}

pub struct PluginManager {
    shared: Arc<Shared>,
    plugins: Vec<LoadedPlugin>,
    names: BTreeSet<String>,
    game_thread: Option<ThreadId>,
    shutdown: bool,
}

impl PluginManager {
    pub fn new(services: HostServices) -> Self {
        Self {
            shared: Arc::new(Shared {
                generation: AtomicU32::new(0),
                actions: Mutex::new(ActionQueue::default()),
                capabilities: services.capabilities.into_iter().collect(),
                logger: services.logger,
                functions: Mutex::new(BTreeMap::new()),
            }),
            plugins: Vec::new(),
            names: BTreeSet::new(),
            game_thread: None,
            shutdown: false,
        }
    }

    pub fn statuses(&self) -> Vec<PluginStatus> {
        self.plugins
            .iter()
            .map(|p| PluginStatus {
                id: p.context.id,
                info: p.info.clone(),
                path: p.path.clone(),
                sha256: p.sha256.clone(),
                enabled: p.context.active.load(Ordering::Acquire),
            })
            .collect()
    }

    /// Load sorted DLLs without recursively traversing directories; failed DLLs are attributed individually.
    /// Must run before the first publish. This keeps Load callbacks off the game execution path.
    pub fn load_directory(&mut self, dir: &Path) -> Vec<(PathBuf, Result<u32, PluginError>)> {
        let mut paths = match std::fs::read_dir(dir) {
            Ok(rd) => rd
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll"))
                })
                .collect::<Vec<_>>(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => return vec![(dir.to_path_buf(), Err(PluginError(e.to_string())))],
        };
        paths.sort();
        paths
            .into_iter()
            .map(|p| {
                let result = self.load(&p);
                (p, result)
            })
            .collect()
    }

    pub fn load(&mut self, path: &Path) -> Result<u32, PluginError> {
        if self.game_thread.is_some() || self.shutdown {
            return Err(invalid("plugins load only before first VM publication"));
        }
        let path = path
            .canonicalize()
            .map_err(|e| PluginError(e.to_string()))?;
        // Hold an open handle denying Windows write/delete sharing for preflight + LoadLibrary.
        // Dependencies/DllMain are trusted, but the inspected file cannot be swapped in this window.
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1); // FILE_SHARE_READ only
        }
        let mut file = options
            .open(&path)
            .map_err(|e| PluginError(e.to_string()))?;
        use std::io::Read;
        let size = file
            .metadata()
            .map_err(|e| PluginError(e.to_string()))?
            .len();
        if size > 128 * 1024 * 1024 {
            return Err(invalid("plugin exceeds 128 MiB limit"));
        }
        let mut bytes = Vec::with_capacity(size as usize);
        file.read_to_end(&mut bytes)
            .map_err(|e| PluginError(e.to_string()))?;
        let sha256 = hash::sha256_hex(&bytes);
        let info = inspect_plugin(bytes)?;
        let key = info.name.to_ascii_lowercase();
        if self.names.contains(&key) {
            return Err(invalid("duplicate plugin name"));
        }
        let module = unsafe { platform::load(&path)? };
        // Once a DLL has executed, retain it even if its load callback declines.
        let load: LoadFn = unsafe {
            std::mem::transmute(
                platform::symbol(module, b"SABSEPlugin_Load\0")
                    .ok_or_else(|| invalid("loaded DLL lost its Load export"))?,
            )
        };
        let event = unsafe {
            platform::symbol(module, b"SABSEPlugin_Event\0")
                .map(|p| std::mem::transmute::<usize, EventFn>(p))
        };
        let tick = unsafe {
            platform::symbol(module, b"SABSEPlugin_Tick\0")
                .map(|p| std::mem::transmute::<usize, TickFn>(p))
        };
        let id = self.plugins.len() as u32 + 1;
        let context = Box::leak(Box::new(Context {
            id,
            name: info.name.clone(),
            active: AtomicBool::new(true),
            shared: self.shared.clone(),
            registration_open: AtomicBool::new(true),
            load_thread: thread::current().id(),
        }));
        let host = Box::leak(Box::new(HostApi {
            struct_size: std::mem::size_of::<HostApi>() as u32,
            abi_version: ABI_VERSION,
            api_version: API_VERSION,
            context: context as *const Context as usize,
            log: host_log,
            capability: host_capability,
            queue_action: host_queue,
            register_function: host_register,
        }));
        self.names.insert(key);
        let accepted = unsafe { load(host) } != 0;
        context.registration_open.store(false, Ordering::Release);
        context.active.store(accepted, Ordering::Release);
        (self.shared.logger)(
            &info.name,
            0,
            &format!(
                "{} sha256={sha256} {}",
                path.display(),
                if accepted { "enabled" } else { "declined" }
            ),
        );
        self.plugins.push(LoadedPlugin {
            info,
            path,
            sha256,
            module,
            context,
            event,
            tick,
        });
        if accepted {
            Ok(id)
        } else {
            Err(invalid(
                "plugin Load callback declined; DLL retained disabled",
            ))
        }
    }

    fn on_game_thread(&self) -> bool {
        self.game_thread == Some(thread::current().id())
    }

    /// Invoke a plugin-owned function at a verified game-thread execution point.
    /// This marshals only owned scalar values and never exposes engine or Lua pointers.
    pub fn invoke(
        &self,
        plugin: &str,
        function: &str,
        generation: u32,
        args: &[ScalarValue],
    ) -> Result<Vec<ScalarValue>, i32> {
        if !self.on_game_thread() {
            return Err(WRONG_THREAD);
        }
        if self.shutdown {
            return Err(DISABLED);
        }
        if generation == 0 || generation != self.shared.generation.load(Ordering::Acquire) {
            return Err(STALE);
        }
        let plugin = self
            .plugins
            .iter()
            .find(|p| p.info.name.eq_ignore_ascii_case(plugin))
            .ok_or(UNAVAILABLE)?;
        if !plugin.context.active.load(Ordering::Acquire) {
            return Err(DISABLED);
        }
        let call = {
            let registry = self.shared.functions.try_lock().map_err(|e| match e {
                TryLockError::WouldBlock => FULL,
                TryLockError::Poisoned(_) => INTERNAL,
            })?;
            *registry
                .get(&(plugin.context.id, function.to_owned()))
                .ok_or(UNAVAILABLE)?
        };
        if args.len() > MAX_VALUES
            || args.len() < call.min_args as usize
            || args.len() > call.max_args as usize
        {
            return Err(INVALID);
        }
        let mut input = Vec::with_capacity(args.len());
        for arg in args {
            input.push(match arg {
                ScalarValue::Nil => NativeValue::default(),
                ScalarValue::Bool(b) => NativeValue {
                    kind: 1,
                    number: if *b { 1.0 } else { 0.0 },
                    ..NativeValue::default()
                },
                ScalarValue::Number(n) => NativeValue {
                    kind: 2,
                    number: *n,
                    ..NativeValue::default()
                },
                ScalarValue::String(s) => {
                    if s.len() > MAX_STRING_BYTES {
                        return Err(INVALID);
                    }
                    NativeValue {
                        kind: 3,
                        string: s.as_ptr().cast(),
                        string_bytes: s.len() as u32,
                        ..NativeValue::default()
                    }
                }
            });
        }
        let context = NativeCallContext {
            struct_size: std::mem::size_of::<NativeCallContext>() as u32,
            generation,
        };
        let mut results = [NativeValue::default(); MAX_VALUES];
        let mut count = 0u32;
        // Native callback faults are trusted-code failures. Rust catch_unwind is not SEH.
        let status = unsafe {
            (call.callback)(
                call.user,
                &context,
                input.as_ptr(),
                input.len() as u32,
                results.as_mut_ptr(),
                MAX_VALUES as u32,
                &mut count,
            )
        };
        if status != OK {
            return Err(status);
        }
        if count as usize > MAX_VALUES {
            return Err(INVALID);
        }
        let mut out = Vec::with_capacity(count as usize);
        for value in &results[..count as usize] {
            out.push(match value.kind {
                0 => ScalarValue::Nil,
                1 if value.number == 0.0 || value.number == 1.0 => {
                    ScalarValue::Bool(value.number == 1.0)
                }
                2 => ScalarValue::Number(value.number),
                3 => {
                    if value.string_bytes as usize > MAX_STRING_BYTES {
                        return Err(INVALID);
                    }
                    if value.string_bytes == 0 {
                        ScalarValue::String(String::new())
                    } else {
                        if value.string.is_null() {
                            return Err(INVALID);
                        }
                        let bytes = unsafe {
                            std::slice::from_raw_parts(
                                value.string.cast::<u8>(),
                                value.string_bytes as usize,
                            )
                        };
                        ScalarValue::String(
                            std::str::from_utf8(bytes).map_err(|_| INVALID)?.to_owned(),
                        )
                    }
                }
                _ => return Err(INVALID),
            });
        }
        Ok(out)
    }

    /// Names owned by enabled plugins; used to generate Lua-facing native API documentation.
    pub fn functions(&self) -> Vec<(String, String)> {
        let Ok(registry) = self.shared.functions.lock() else {
            return Vec::new();
        };
        registry
            .keys()
            .filter_map(|(id, name)| {
                self.plugins
                    .iter()
                    .find(|p| p.context.id == *id && p.context.active.load(Ordering::Acquire))
                    .map(|p| (p.info.name.clone(), name.clone()))
            })
            .collect()
    }

    /// Actual engine/VM publication only; generation must strictly increase and cannot be zero.
    pub fn publish(&mut self, generation: u32) -> Result<(), PluginError> {
        if self.shutdown
            || generation == 0
            || generation <= self.shared.generation.load(Ordering::Acquire)
        {
            return Err(invalid("generation must increase and host must be active"));
        }
        if self.game_thread.is_some() && !self.on_game_thread() {
            return Err(invalid("publication from wrong thread"));
        }
        self.game_thread = Some(thread::current().id());
        self.shared.generation.store(generation, Ordering::Release);
        // Complete old requests explicitly as stale, rather than silently retargeting them.
        let old = {
            let mut q = self
                .shared
                .actions
                .lock()
                .map_err(|_| invalid("queue poisoned"))?;
            q.pending.clear();
            q.items.drain(..).collect::<Vec<_>>()
        };
        for item in old {
            self.notify(
                item.plugin_id,
                NativeEvent::new(EVENT_ACTION_RESULT, item.generation, STALE, item.request_id),
            );
        }
        let event = NativeEvent::new(EVENT_VM_READY, generation, OK, 0);
        for p in &self.plugins {
            Self::send(p, &event);
        }
        Ok(())
    }

    pub fn tick(&self, dt: f32) -> i32 {
        if !self.on_game_thread() {
            return WRONG_THREAD;
        }
        if self.shutdown || !dt.is_finite() || dt < 0.0 {
            return INVALID;
        }
        let generation = self.shared.generation.load(Ordering::Acquire);
        for p in &self.plugins {
            if p.context.active.load(Ordering::Acquire) {
                if let Some(tick) = p.tick {
                    unsafe {
                        tick(generation, dt);
                    }
                }
            }
        }
        OK
    }

    /// Execute a bounded snapshot. Requests queued by completion callbacks wait for the next drain.
    /// The dispatcher, owned by the game runtime, is the sole place that touches Lua/engine state.
    pub fn drain_actions(
        &self,
        generation: u32,
        budget: usize,
        mut run: impl FnMut(&NativeAction) -> i32,
    ) -> Result<usize, PluginError> {
        if !self.on_game_thread() {
            return Err(invalid("action drain from wrong thread"));
        }
        if self.shutdown || generation != self.shared.generation.load(Ordering::Acquire) {
            return Err(invalid("stale action drain generation"));
        }
        let jobs = {
            let mut q = self
                .shared
                .actions
                .lock()
                .map_err(|_| invalid("queue poisoned"))?;
            let count = budget.min(q.items.len());
            q.items.drain(..count).collect::<Vec<_>>()
        };
        let mut count = 0;
        for item in jobs {
            let Some(p) = self.plugins.iter().find(|p| p.context.id == item.plugin_id) else {
                continue;
            };
            if !p.context.active.load(Ordering::Acquire) {
                continue;
            }
            let result = if item.generation != generation {
                STALE
            } else {
                count += 1;
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&item)))
                    .unwrap_or(INTERNAL)
            };
            self.shared
                .actions
                .lock()
                .map_err(|_| invalid("queue poisoned"))?
                .pending
                .remove(&(item.plugin_id, item.request_id));
            self.notify(
                item.plugin_id,
                NativeEvent::new(
                    EVENT_ACTION_RESULT,
                    item.generation,
                    result,
                    item.request_id,
                ),
            );
        }
        Ok(count)
    }

    fn send(p: &LoadedPlugin, event: &NativeEvent) {
        if p.context.active.load(Ordering::Acquire) {
            if let Some(callback) = p.event {
                unsafe {
                    callback(event);
                }
            }
        }
    }
    fn notify(&self, id: u32, event: NativeEvent) {
        if let Some(p) = self.plugins.iter().find(|p| p.context.id == id) {
            Self::send(p, &event);
        }
    }

    pub fn disable(&self, id: u32, reason: &str) -> Result<(), PluginError> {
        if !self.on_game_thread() {
            return Err(invalid("disable from wrong thread"));
        }
        let p = self
            .plugins
            .iter()
            .find(|p| p.context.id == id)
            .ok_or_else(|| invalid("unknown plugin id"))?;
        if !p.context.active.load(Ordering::Acquire) {
            return Ok(());
        }
        Self::send(
            p,
            &NativeEvent::new(
                EVENT_DISABLED,
                self.shared.generation.load(Ordering::Acquire),
                DISABLED,
                0,
            ),
        );
        p.context.active.store(false, Ordering::Release);
        {
            let mut q = self
                .shared
                .actions
                .lock()
                .map_err(|_| invalid("queue poisoned"))?;
            q.items.retain(|w| w.plugin_id != id);
            q.pending.retain(|(owner, _)| *owner != id);
        }
        (self.shared.logger)(&p.info.name, 1, &format!("disabled: {reason}"));
        Ok(())
    }

    /// Orderly game-thread shutdown only. Never call this while holding the Windows loader lock.
    pub fn shutdown(&mut self) -> Result<(), PluginError> {
        if self.shutdown {
            return Ok(());
        }
        if self.game_thread.is_some() && !self.on_game_thread() {
            return Err(invalid("shutdown from wrong thread"));
        }
        let generation = self.shared.generation.load(Ordering::Acquire);
        for p in &self.plugins {
            Self::send(p, &NativeEvent::new(EVENT_SHUTDOWN, generation, OK, 0));
            p.context.active.store(false, Ordering::Release);
            let _retained_module = p.module;
        }
        {
            let mut q = self
                .shared
                .actions
                .lock()
                .map_err(|_| invalid("queue poisoned"))?;
            q.items.clear();
            q.pending.clear();
        }
        self.shutdown = true;
        Ok(())
    }
}

impl Drop for PluginManager {
    fn drop(&mut self) {
        // No callbacks here: root may be unwinding, on a different thread, or at process exit.
        // Contexts and modules intentionally outlive the manager for background plugin threads.
        for p in &self.plugins {
            p.context.active.store(false, Ordering::Release);
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    pub unsafe fn load(path: &Path) -> Result<usize, PluginError> {
        let wide = path
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        // Search the plugin directory and default safe directories, not the process CWD.
        let module = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x100 | 0x1000);
        if module.is_null() {
            Err(PluginError(format!(
                "LoadLibraryExW: {}",
                std::io::Error::last_os_error()
            )))
        } else {
            Ok(module as usize)
        }
    }
    pub unsafe fn symbol(module: usize, name: &[u8]) -> Option<usize> {
        let ptr = GetProcAddress(module as *mut c_void, name.as_ptr().cast());
        (!ptr.is_null()).then_some(ptr as usize)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    pub unsafe fn load(_: &Path) -> Result<usize, PluginError> {
        Err(invalid("native plugin loading requires Windows x86"))
    }
    pub unsafe fn symbol(_: usize, _: &[u8]) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn info_bytes() -> Vec<u8> {
        let mut d = vec![0; INFO_BYTES];
        for (o, v) in [
            (0, INFO_MAGIC),
            (4, INFO_BYTES as u32),
            (8, ABI_VERSION),
            (12, API_VERSION),
        ] {
            d[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        d[16..20].copy_from_slice(b"test");
        d[80..83].copy_from_slice(b"1.0");
        d[112..115].copy_from_slice(b"SDK");
        d
    }
    #[test]
    fn metadata_rejects_incompatible_versions_and_unterminated_strings() {
        assert_eq!(parse_info(&info_bytes()).unwrap().name, "test");
        let mut d = info_bytes();
        d[8..12].copy_from_slice(&2u32.to_le_bytes());
        assert!(parse_info(&d).is_err());
        let mut d = info_bytes();
        d[12..16].copy_from_slice(&(API_VERSION + 1).to_le_bytes());
        assert!(parse_info(&d).is_err());
        let mut d = info_bytes();
        d[16..80].fill(b'x');
        assert!(parse_info(&d).is_err());
        for n in 0..INFO_BYTES {
            assert!(parse_info(&info_bytes()[..n]).is_err());
        }
    }
    fn quiet(_: &str, _: u32, _: &str) {}
    fn shared_context() -> &'static Context {
        Box::leak(Box::new(Context {
            id: 1,
            name: "test".into(),
            active: AtomicBool::new(true),
            shared: Arc::new(Shared {
                generation: AtomicU32::new(1),
                actions: Mutex::new(ActionQueue::default()),
                capabilities: ["action.ping".into()].into_iter().collect(),
                logger: quiet,
                functions: Mutex::new(BTreeMap::new()),
            }),
            registration_open: AtomicBool::new(true),
            load_thread: thread::current().id(),
        }))
    }
    #[test]
    fn queue_services_enforce_capability_generation_uniqueness_and_bound() {
        let c = shared_context();
        let ptr = c as *const Context as usize;
        let ping = CString::new("ping").unwrap();
        let msg = CString::new("message").unwrap();
        let no = CString::new("no").unwrap();
        unsafe {
            assert_eq!(host_queue(ptr, 0, 1, ping.as_ptr(), msg.as_ptr()), STALE);
            assert_eq!(
                host_queue(ptr, 1, 1, no.as_ptr(), msg.as_ptr()),
                UNAVAILABLE
            );
            assert_eq!(host_queue(ptr, 1, 1, ping.as_ptr(), msg.as_ptr()), OK);
            assert_eq!(host_queue(ptr, 1, 1, ping.as_ptr(), msg.as_ptr()), INVALID);
            for id in 2..=QUEUE_CAPACITY as u32 {
                assert_eq!(host_queue(ptr, 1, id, ping.as_ptr(), msg.as_ptr()), OK);
            }
            assert_eq!(host_queue(ptr, 1, 999, ping.as_ptr(), msg.as_ptr()), FULL);
            c.active.store(false, Ordering::Release);
            assert_eq!(
                host_queue(ptr, 1, 999, ping.as_ptr(), msg.as_ptr()),
                DISABLED
            );
        }
    }
    #[test]
    fn host_services_contain_rust_panics_and_bad_arguments() {
        let c = shared_context();
        let ptr = c as *const Context as usize;
        assert_eq!(boundary(|| panic!("host bug")), INTERNAL);
        unsafe {
            assert_eq!(host_log(0, 0, std::ptr::null()), INVALID);
            assert_eq!(host_log(ptr, 0, std::ptr::null()), INVALID);
            let bad = CString::new(vec![0xff]).unwrap();
            assert_eq!(host_log(ptr, 0, bad.as_ptr()), INVALID);
        }
    }

    unsafe extern "C" fn no_results(
        _: usize,
        _: *const NativeCallContext,
        _: *const NativeValue,
        _: u32,
        _: *mut NativeValue,
        _: u32,
        count: *mut u32,
    ) -> i32 {
        *count = 0;
        OK
    }

    #[test]
    fn function_registration_is_owned_sized_and_load_thread_only() {
        let c = shared_context();
        let ptr = c as *const Context as usize;
        let name = CString::new("example.empty").unwrap();
        let mut desc = NativeFunction {
            struct_size: std::mem::size_of::<NativeFunction>() as u32,
            name: name.as_ptr(),
            min_args: 0,
            max_args: MAX_VALUES as u32,
            callback: Some(no_results),
            user: 0,
        };
        unsafe {
            assert_eq!(host_register(ptr, &desc), OK);
            assert_eq!(host_register(ptr, &desc), CONFLICT);
            desc.struct_size = 4;
            assert_eq!(host_register(ptr, &desc), INVALID);
            desc.struct_size = std::mem::size_of::<NativeFunction>() as u32;
            desc.max_args = 17;
            assert_eq!(host_register(ptr, &desc), INVALID);
        }
        thread::spawn(move || {
            let name = CString::new("example.other").unwrap();
            let desc = NativeFunction {
                struct_size: std::mem::size_of::<NativeFunction>() as u32,
                name: name.as_ptr(),
                min_args: 0,
                max_args: 0,
                callback: Some(no_results),
                user: 0,
            };
            assert_eq!(unsafe { host_register(ptr, &desc) }, WRONG_THREAD);
        })
        .join()
        .unwrap();
        c.registration_open.store(false, Ordering::Release);
        assert_eq!(unsafe { host_register(ptr, &desc) }, INVALID);
        assert_eq!(std::mem::size_of::<NativeValue>(), 16);
        assert_eq!(std::mem::size_of::<NativeFunction>(), 24);
        assert_eq!(std::mem::offset_of!(HostApi, register_function), 28);
    }
    #[test]
    fn lifecycle_rejects_replayed_generation_and_wrong_thread() {
        let mut manager = PluginManager::new(HostServices::default());
        assert_eq!(manager.tick(0.01), WRONG_THREAD);
        assert!(manager.publish(0).is_err());
        manager.publish(1).unwrap();
        assert!(manager.publish(1).is_err());
        assert_eq!(manager.tick(f32::NAN), INVALID);
        let manager = thread::spawn(move || {
            assert_eq!(manager.tick(0.01), WRONG_THREAD);
            manager
        })
        .join()
        .unwrap();
        assert_eq!(manager.tick(0.01), OK);
    }

    /// The separate SDK gate builds the real x86 C DLL before running this test.
    #[test]
    fn example_dll_preflight_load_lifecycle_queue_and_duplicate_gate() {
        let path = std::env::var_os("SABSE_NATIVE_TEST_PLUGIN").map(PathBuf::from);
        let Some(path) = path else {
            eprintln!("SKIP real DLL gate: run tools/native_sdk_gate.ps1");
            return;
        };
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(inspect_plugin(bytes.clone()).unwrap().name, "ExamplePlugin");
        let mut damaged = bytes.clone();
        damaged[0] = 0;
        assert!(inspect_plugin(damaged).is_err());
        let mut manager = PluginManager::new(HostServices {
            capabilities: vec!["action.example.ping".into()],
            logger: quiet,
        });
        let id = manager.load(&path).unwrap();
        let legacy = path.parent().unwrap().join("LegacyPlugin.dll");
        let legacy_id = manager
            .load(&legacy)
            .expect("API1.0 prefix DLL remains compatible");
        assert_ne!(legacy_id, id);
        assert_eq!(manager.statuses()[1].info.required_api, 0x0001_0000);
        assert!(manager
            .load(&path)
            .unwrap_err()
            .to_string()
            .contains("duplicate"));
        manager.publish(1).unwrap();
        assert!(manager
            .functions()
            .contains(&("ExamplePlugin".into(), "example.add".into())));
        assert_eq!(
            manager.invoke(
                "ExamplePlugin",
                "example.add",
                1,
                &[ScalarValue::Number(2.5), ScalarValue::Number(3.25)]
            ),
            Ok(vec![ScalarValue::Number(5.75)])
        );
        assert_eq!(
            manager.invoke(
                "ExamplePlugin",
                "example.add",
                1,
                &[ScalarValue::Number(2.5)]
            ),
            Err(INVALID)
        );
        assert_eq!(
            manager.invoke(
                "ExamplePlugin",
                "example.add",
                1,
                &[ScalarValue::Bool(true), ScalarValue::Number(1.0)]
            ),
            Err(INVALID)
        );
        for value in [
            ScalarValue::Nil,
            ScalarValue::Bool(true),
            ScalarValue::Number(-0.25),
            ScalarValue::String("UTF-8 café\0embedded NUL".into()),
        ] {
            assert_eq!(
                manager.invoke(
                    "ExamplePlugin",
                    "example.echo",
                    1,
                    std::slice::from_ref(&value)
                ),
                Ok(vec![value])
            );
        }
        assert_eq!(
            manager.invoke(
                "ExamplePlugin",
                "example.echo",
                1,
                &[ScalarValue::String("x".repeat(MAX_STRING_BYTES + 1))]
            ),
            Err(INVALID)
        );
        assert_eq!(
            manager.invoke("ExamplePlugin", "missing", 1, &[]),
            Err(UNAVAILABLE)
        );
        assert_eq!(
            manager.invoke("ExamplePlugin", "example.add", 2, &[]),
            Err(STALE)
        );
        let mut received = Vec::new();
        assert_eq!(
            manager
                .drain_actions(1, 8, |w| {
                    received.push((w.action.clone(), w.payload.clone()));
                    OK
                })
                .unwrap(),
            1
        );
        assert_eq!(
            received,
            vec![("example.ping".into(), "hello from native SDK".into())]
        );
        manager.publish(2).unwrap(); // leaves request pending
        manager.publish(3).unwrap(); // old request completes STALE; third generation queues anew
        assert_eq!(
            manager
                .drain_actions(3, 1, |w| {
                    assert_eq!(w.generation, 3);
                    OK
                })
                .unwrap(),
            1
        );
        manager.disable(id, "test disable").unwrap();
        assert!(!manager.statuses()[0].enabled);
        assert_eq!(
            manager.invoke(
                "ExamplePlugin",
                "example.add",
                3,
                &[ScalarValue::Number(1.0), ScalarValue::Number(2.0)]
            ),
            Err(DISABLED)
        );
        assert_eq!(
            manager
                .drain_actions(3, 8, |_| panic!("disabled work executed"))
                .unwrap(),
            0
        );
        manager.shutdown().unwrap();
        assert!(manager.publish(4).is_err());
    }
}
