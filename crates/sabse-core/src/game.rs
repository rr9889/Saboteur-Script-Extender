//! Live engine bridge. All Lua calls occur inside the engine's protected-call entry.
//! The trampoline may chain a recognized sab_asi hook; unknown owners are refused.
use crate::log;
use core::ffi::{c_char, c_int, c_void};
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

type Pcall = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int) -> c_int;
type Gettop = unsafe extern "C" fn(*mut c_void) -> c_int;
type Settop = unsafe extern "C" fn(*mut c_void, c_int);
type Load = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
type Tolstr = unsafe extern "C" fn(*mut c_void, c_int, *mut usize) -> *const c_char;
type Number = unsafe extern "C" fn(*mut c_void, c_int) -> f32;
type Push = unsafe extern "C" fn(*mut c_void, f32);
#[repr(C)]
struct Reg {
    name: *const c_char,
    function: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
}
type Open = unsafe extern "C" fn(*mut c_void, *const c_char, *const Reg, c_int);
static ORIGINAL: OnceLock<Pcall> = OnceLock::new();
static STATE: AtomicUsize = AtomicUsize::new(0);
static READY: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static START: OnceLock<Instant> = OnceLock::new();
static SOURCE: OnceLock<String> = OnceLock::new();
static JOBS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static STORE: OnceLock<crate::storage::Store> = OnceLock::new();
static PLUGINS: Mutex<Option<crate::native_plugins::PluginManager>> = Mutex::new(None);
static GENERATION: AtomicUsize = AtomicUsize::new(0);
static PLUGIN_GENERATION: AtomicUsize = AtomicUsize::new(0);
static RETRY_AT: AtomicUsize = AtomicUsize::new(0);
static NEXT_SAVE_TOKEN: AtomicU64 = AtomicU64::new(1);

fn address(name: &str) -> usize {
    sabse_catalogue::addresses()
        .iter()
        .find(|a| a.names.contains(&name))
        .map(|a| a.va as usize)
        .or_else(|| {
            sabse_catalogue::lua_api()
                .iter()
                .find(|a| a.name == name)
                .and_then(|a| a.va)
                .map(|v| v as usize)
        })
        .or_else(|| {
            include_str!("../runtime_abi.tsv")
                .lines()
                .skip(1)
                .find_map(|line| {
                    let fields: Vec<_> = line.split('\t').collect();
                    if fields.first() == Some(&name) {
                        usize::from_str_radix(fields[1], 16).ok()
                    } else {
                        None
                    }
                })
        })
        .expect("required ABI helper missing from catalogued evidence")
}
unsafe fn push_string(l: *mut c_void, value: Option<&str>) {
    if let Some(value) = value {
        if value.contains('\0') {
            push_expression(l, &format!("return {}", lua_quote(value)));
            return;
        }
    }
    let push: unsafe extern "C" fn(*mut c_void, *const c_char) =
        core::mem::transmute(address("lua_pushstring"));
    let text = value.and_then(|s| CString::new(s).ok());
    push(l, text.as_ref().map_or(core::ptr::null(), |s| s.as_ptr()));
}
unsafe fn string(l: *mut c_void, index: c_int) -> String {
    read_string(l, index, 4096).unwrap_or_else(|error| format!("<invalid: {error}>"))
}
unsafe fn read_string(l: *mut c_void, index: c_int, limit: usize) -> Result<String, String> {
    let f: Tolstr = core::mem::transmute(address("lua_tolstring"));
    let mut n = 0;
    let p = f(l, index, &mut n);
    if p.is_null() {
        return Err("expected string".into());
    }
    if n > limit {
        return Err(format!("string exceeds {limit} bytes"));
    }
    String::from_utf8(core::slice::from_raw_parts(p as *const u8, n).to_vec())
        .map_err(|_| "invalid UTF-8".into())
}
unsafe fn push_expression(l: *mut c_void, source: &str) {
    let load: Load = core::mem::transmute(address("luaL_loadstring"));
    let code = CString::new(source).unwrap();
    if load(l, code.as_ptr()) == 0 {
        ORIGINAL.get().unwrap()(l, 0, 1, 0);
    }
}
unsafe extern "C" fn host_log(l: *mut c_void) -> c_int {
    let _ = log::info(
        "lua",
        &format!("{} {} {}", string(l, 1), string(l, 2), string(l, 3)),
    );
    0
}
unsafe extern "C" fn host_clock(l: *mut c_void) -> c_int {
    let push: Push = core::mem::transmute(address("LUA_PUSHNUMBER"));
    push(l, START.get_or_init(Instant::now).elapsed().as_secs_f32());
    1
}
unsafe extern "C" fn host_token(l: *mut c_void) -> c_int {
    // Timestamp resolution alone is not a uniqueness guarantee on Windows. Include the process id
    // and an atomic sequence so two save callbacks in the same clock quantum cannot alias state.
    let process = std::process::id();
    let sequence = NEXT_SAVE_TOKEN.fetch_add(1, Ordering::Relaxed);
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let token = format!("s{process:x}-{epoch:x}-{sequence:x}");
    push_string(l, Some(&token));
    1
}
unsafe extern "C" fn host_read(l: *mut c_void) -> c_int {
    let result = (|| {
        let save = read_string(l, 1, 128)?;
        let id = read_string(l, 2, 64)?;
        STORE
            .get()
            .ok_or("storage unavailable".to_owned())?
            .read(&save, &id)
            .map_err(|e| e.to_string())
    })();
    match result {
        Ok(Some(value)) => {
            if let Some(warning) = value.warning {
                let _ = log::warn("storage", &warning);
            }
            push_string(l, Some(&value.json));
            1
        }
        Ok(None) => {
            push_string(l, None);
            1
        }
        Err(err) => {
            push_string(l, None);
            push_string(l, Some(&err));
            2
        }
    }
}
unsafe extern "C" fn host_write(l: *mut c_void) -> c_int {
    let result = (|| {
        let save = read_string(l, 1, 128)?;
        let id = read_string(l, 2, 64)?;
        let payload = read_string(l, 3, crate::storage::MAX_PAYLOAD_BYTES)?;
        STORE
            .get()
            .ok_or("storage unavailable".to_owned())?
            .write(&save, &id, &payload)
            .map_err(|e| e.to_string())
    })();
    let push: Push = core::mem::transmute(address("LUA_PUSHNUMBER"));
    push(l, if result.is_ok() { 1.0 } else { 0.0 });
    if let Err(err) = result {
        push_string(l, Some(&err));
        2
    } else {
        1
    }
}
unsafe extern "C" fn host_tick(l: *mut c_void) -> c_int {
    let number: Number = core::mem::transmute(address("lua_tonumber"));
    let dt = number(l, 1);
    crate::hud::tick();
    if let Ok(mut slot) = PLUGINS.try_lock() {
        if let Some(manager) = slot.as_mut() {
            let generation = GENERATION.load(Ordering::Acquire);
            if PLUGIN_GENERATION.load(Ordering::Acquire) != generation {
                match manager.publish(generation as u32) {
                    Ok(()) => {
                        PLUGIN_GENERATION.store(generation, Ordering::Release);
                    }
                    Err(err) => {
                        // Publication is attempted once per VM generation. An unrecoverable
                        // publication error must not be written to the log on every game tick.
                        PLUGIN_GENERATION.store(generation, Ordering::Release);
                        let _ = log::error("native", &err.to_string());
                        return 0;
                    }
                }
            }
            manager.tick(dt);
            let _ =
                manager.drain_actions(GENERATION.load(Ordering::Acquire) as u32, 16, |action| {
                    if action.action == "example.ping" {
                        let _ = log::info(
                            "native-action",
                            &format!("{}: {}", action.plugin_name, action.payload),
                        );
                        0
                    } else {
                        -2
                    }
                });
        }
    }
    0
}
unsafe extern "C" fn host_hud(l: *mut c_void) -> c_int {
    let number: Number = core::mem::transmute(address("lua_tonumber"));
    let result = crate::hud::show(&string(l, 1), &string(l, 2), number(l, 3));
    let push: Push = core::mem::transmute(address("LUA_PUSHNUMBER"));
    push(l, if result.is_ok() { 1.0 } else { 0.0 });
    if let Err(err) = result {
        push_string(l, Some(&err));
        2
    } else {
        1
    }
}
unsafe extern "C" fn host_cleanup(l: *mut c_void) -> c_int {
    crate::hud::cleanup(&string(l, 1));
    0
}
unsafe extern "C" fn host_native(l: *mut c_void) -> c_int {
    use crate::native_plugins::ScalarValue;
    let number: Number = core::mem::transmute(address("lua_tonumber"));
    let get: Gettop = core::mem::transmute(address("lua_gettop"));
    let top = get(l);
    let result = (|| -> Result<Vec<ScalarValue>, String> {
        if top < 2 || (top - 2) % 2 != 0 || (top - 2) / 2 > 16 {
            return Err("invalid native argument list".into());
        }
        let plugin = read_string(l, 1, 64)?;
        let name = read_string(l, 2, 127)?;
        let mut args = Vec::new();
        for i in (3..=top).step_by(2) {
            args.push(match read_string(l, i, 16)?.as_str() {
                "nil" => ScalarValue::Nil,
                "boolean" => ScalarValue::Bool(number(l, i + 1) != 0.0),
                "number" => ScalarValue::Number(number(l, i + 1)),
                "string" => ScalarValue::String(read_string(l, i + 1, 4095)?),
                _ => return Err("unsupported native scalar type".into()),
            });
        }
        let manager = PLUGINS.try_lock().map_err(|_| "native host busy")?;
        manager
            .as_ref()
            .ok_or("native host unavailable")?
            .invoke(
                &plugin,
                &name,
                GENERATION.load(Ordering::Acquire) as u32,
                &args,
            )
            .map_err(|code| format!("native function refused: {code}"))
    })();
    let push: Push = core::mem::transmute(address("LUA_PUSHNUMBER"));
    match result {
        Ok(values) => {
            push(l, 1.0);
            let n = values.len();
            for value in values {
                match value {
                    ScalarValue::Nil => push_string(l, None),
                    ScalarValue::Bool(v) => {
                        push_expression(l, if v { "return true" } else { "return false" })
                    }
                    ScalarValue::Number(v) => push(l, v),
                    ScalarValue::String(v) => push_string(l, Some(&v)),
                }
            }
            (n + 1) as c_int
        }
        Err(error) => {
            push(l, 0.0);
            push_string(l, Some(&error));
            2
        }
    }
}
#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(key: c_int) -> i16;
    fn GetForegroundWindow() -> *mut c_void;
    fn GetWindowThreadProcessId(window: *mut c_void, pid: *mut u32) -> u32;
}
unsafe extern "C" fn host_key(l: *mut c_void) -> c_int {
    let number: Number = core::mem::transmute(address("lua_tonumber"));
    let push: Push = core::mem::transmute(address("LUA_PUSHNUMBER"));
    let key = number(l, 1) as c_int;
    let mut pid = 0;
    GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
    push(
        l,
        if (1..=255).contains(&key)
            && pid == std::process::id()
            && (GetAsyncKeyState(key) as u16 & 0x8000) != 0
        {
            1.0
        } else {
            0.0
        },
    );
    1
}

unsafe fn execute(l: *mut c_void, source: &str) -> Result<(), String> {
    let get: Gettop = core::mem::transmute(address("lua_gettop"));
    let set: Settop = core::mem::transmute(address("lua_settop"));
    let load: Load = core::mem::transmute(address("luaL_loadstring"));
    let source = CString::new(source).map_err(|_| "NUL in chunk")?;
    let top = get(l);
    let mut code = load(l, source.as_ptr());
    if code == 0 {
        code = ORIGINAL.get().unwrap()(l, 0, 0, 0)
    }
    let result = if code == 0 {
        Ok(())
    } else {
        Err(format!("Lua status {code}: {}", string(l, -1)))
    };
    set(l, top);
    result
}

unsafe fn bootstrap(l: *mut c_void) -> Result<(), String> {
    let get: Gettop = core::mem::transmute(address("lua_gettop"));
    let set: Settop = core::mem::transmute(address("lua_settop"));
    let open: Open = core::mem::transmute(address("LUAL_OPENLIB"));
    let regs = [
        Reg {
            name: c"Log".as_ptr(),
            function: Some(host_log),
        },
        Reg {
            name: c"Clock".as_ptr(),
            function: Some(host_clock),
        },
        Reg {
            name: c"Key".as_ptr(),
            function: Some(host_key),
        },
        Reg {
            name: c"Token".as_ptr(),
            function: Some(host_token),
        },
        Reg {
            name: c"ReadState".as_ptr(),
            function: Some(host_read),
        },
        Reg {
            name: c"WriteState".as_ptr(),
            function: Some(host_write),
        },
        Reg {
            name: c"Hud".as_ptr(),
            function: Some(host_hud),
        },
        Reg {
            name: c"Cleanup".as_ptr(),
            function: Some(host_cleanup),
        },
        Reg {
            name: c"NativeCall".as_ptr(),
            function: Some(host_native),
        },
        Reg {
            name: c"Tick".as_ptr(),
            function: Some(host_tick),
        },
        Reg {
            name: core::ptr::null(),
            function: None,
        },
    ];
    let top = get(l);
    open(l, c"SABSEHost".as_ptr(), regs.as_ptr(), 0);
    set(l, top);
    let generation = GENERATION.load(Ordering::Acquire);
    execute(
        l,
        &format!(
            "local generation={generation};\n{}",
            SOURCE.get().ok_or("bootstrap source unavailable")?
        ),
    )
}

unsafe fn surface_ready(l: *mut c_void) -> bool {
    let get: Gettop = core::mem::transmute(address("lua_gettop"));
    let set: Settop = core::mem::transmute(address("lua_settop"));
    let load: Load = core::mem::transmute(address("luaL_loadstring"));
    let number: Number = core::mem::transmute(address("lua_tonumber"));
    let top = get(l);
    let status = load(
        l,
        c"return type(Util)=='table' and type(Util.RegisterLuaUpdate)=='function' and 1 or 0"
            .as_ptr(),
    );
    let ready = status == 0 && ORIGINAL.get().unwrap()(l, 0, 1, 0) == 0 && number(l, -1) == 1.0;
    set(l, top);
    ready
}

unsafe extern "C" fn detour(l: *mut c_void, n: c_int, r: c_int, e: c_int) -> c_int {
    if !BUSY.swap(true, Ordering::AcqRel) {
        let previous = STATE.swap(l as usize, Ordering::AcqRel);
        if previous != l as usize {
            GENERATION.fetch_add(1, Ordering::AcqRel);
            READY.store(false, Ordering::Release);
            crate::hud::invalidate();
            let _ = log::info("game", &format!("VM observed L={l:p}"));
        }
        let elapsed = START.get_or_init(Instant::now).elapsed().as_millis() as usize;
        if !READY.load(Ordering::Acquire) && elapsed >= RETRY_AT.load(Ordering::Relaxed) {
            if surface_ready(l) {
                match bootstrap(l) {
                    Ok(()) => {
                        READY.store(true, Ordering::Release);
                        let _ = log::info("game", "runtime bootstrap complete");
                    }
                    Err(err) => {
                        RETRY_AT.store(elapsed + 1000, Ordering::Relaxed);
                        let _ = log::error("game", &err);
                    }
                }
            } else {
                // The hook can see Lua states while the game is still constructing globals.
                // Probe at 1 Hz instead of loading/checking a chunk on every protected call.
                RETRY_AT.store(elapsed + 1000, Ordering::Relaxed);
            }
        }
        // Console jobs and live calls are unsafe until the host is fully initialized.
        if READY.load(Ordering::Acquire) {
            if let Ok(mut q) = JOBS.try_lock() {
                for source in q.drain(..) {
                    if let Err(err) = execute(l, &source) {
                        let _ = log::error("game", &err);
                    }
                }
            }
        }
        BUSY.store(false, Ordering::Release);
    }
    ORIGINAL.get().unwrap()(l, n, r, e)
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleExW(flags: u32, address: *const u16, module: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: usize, path: *mut u16, len: u32) -> u32;
}
unsafe fn owner(at: usize) -> Option<String> {
    let mut module = core::ptr::null_mut();
    if GetModuleHandleExW(6, at as *const u16, &mut module) == 0 {
        return None;
    }
    let mut path = [0u16; 1024];
    let n = GetModuleFileNameW(module as usize, path.as_mut_ptr(), 1024);
    Some(String::from_utf16_lossy(&path[..n as usize]))
}

/// Called after the file-based executable gate; validates the live entry before any mutation.
pub fn install() -> Result<(), String> {
    unsafe {
        // Allow other installed ASIs to finish their startup before inspecting ownership.
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let base = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .ok_or("exe parent")?
            .to_path_buf();
        crate::hud::verify()?;
        let runtime = std::fs::read_to_string(base.join("SABSE/runtime/runtime.lua"))
            .map_err(|e| format!("runtime.lua: {e}"))?;
        let adapter = std::fs::read_to_string(base.join("SABSE/runtime/game.lua"))
            .map_err(|e| format!("game.lua: {e}"))?;
        STORE
            .set(
                crate::storage::Store::new(base.join("SABSE/state/cosaves"))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|_| "store already set")?;
        let context =
            crate::modman::manifest_context(1, crate::catalogue_glue::known_build_ids(), None);
        let (discovered, plan) = crate::modman::startup_scan(&base, &context);
        let mut mods = String::from("local SABSEPlan={");
        for planned in plan.ordered {
            if let Some(found) = discovered.mods.iter().find(|m| m.dir == planned.dir) {
                let settings = found
                    .manifest
                    .settings
                    .iter()
                    .map(|s| {
                        format!(
                            "[{}]={}",
                            lua_quote(&s.key),
                            match &s.default {
                                sabse_modmodel::manifest::SettingValue::String(value) =>
                                    lua_quote(value),
                                value => value.display_value(),
                            }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                let setting_specs = found
                    .manifest
                    .settings
                    .iter()
                    .map(|s| {
                        let min = s
                            .min
                            .map(|value| format!(",min={value}"))
                            .unwrap_or_default();
                        let max = s
                            .max
                            .map(|value| format!(",max={value}"))
                            .unwrap_or_default();
                        format!(
                            "{{key={},type={},default={}{}{} }}",
                            lua_quote(&s.key),
                            lua_quote(s.ty.as_str()),
                            match &s.default {
                                sabse_modmodel::manifest::SettingValue::String(value) =>
                                    lua_quote(value),
                                value => value.display_value(),
                            },
                            min,
                            max
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                let dependencies = planned
                    .dependencies
                    .iter()
                    .map(|name| lua_quote(name))
                    .collect::<Vec<_>>()
                    .join(",");
                mods.push_str(&format!("{{id={},dir={},entry={},config={{{settings}}},settings={{{setting_specs}}},deps={{{dependencies}}}}},",lua_quote(&planned.name),lua_quote(&planned.dir),lua_quote(&found.manifest.entry)));
            }
        }
        mods.push_str("};\n");
        let mut checks = String::from("local missing={};local checked=0;\n");
        for binding in sabse_catalogue::bindings() {
            checks.push_str(&format!("checked=checked+1;if type(_G[{t}])~='table' or type(_G[{t}][{n}])~='function' then missing[#missing+1]={q} end;\n",t=lua_quote(binding.table),n=lua_quote(binding.lua_name),q=lua_quote(&format!("{}.{}",binding.table,binding.lua_name))));
        }
        checks.push_str("SABSEHost.Log('catalogue','verify',tostring(checked-#missing)..'/'..checked..' existence+type; missing='..table.concat(missing,','));\n");
        let source =
            format!("local factory=(function()\n{runtime}\nend)();\n{mods}{checks}{adapter}");
        SOURCE.set(source).map_err(|_| "already installed")?;
        for line in include_str!("../runtime_abi.tsv").lines().skip(1) {
            let fields: Vec<_> = line.split('\t').collect();
            let va = usize::from_str_radix(fields[1], 16).map_err(|e| e.to_string())?;
            let bytes = fields[2]
                .split_whitespace()
                .map(|b| u8::from_str_radix(b, 16).unwrap())
                .collect::<Vec<_>>();
            if core::slice::from_raw_parts(va as *const u8, bytes.len()) != bytes {
                return Err(format!("supplemental ABI mismatch {}", fields[0]));
            }
        }
        let mut plugins =
            crate::native_plugins::PluginManager::new(crate::native_plugins::HostServices {
                capabilities: vec!["action.example.ping".into()],
                logger: |name, level, text| {
                    let _ = log::info("native", &format!("{name} {level}: {text}"));
                },
            });
        for (path, result) in plugins.load_directory(&base.join("SABSE/plugins")) {
            let _ = log::info("native-load", &format!("{}: {result:?}", path.display()));
        }
        *PLUGINS.lock().map_err(|_| "plugin lock poisoned")? = Some(plugins);
        let site = address("lua_pcall");
        let wanted = sabse_catalogue::lua_api()
            .iter()
            .find(|a| a.name == "lua_pcall")
            .and_then(|a| a.fingerprint)
            .unwrap();
        let actual = core::slice::from_raw_parts(site as *const u8, wanted.len());
        if actual != wanted {
            if actual[0] != 0xe9 {
                return Err(format!("unknown pcall patch {actual:02x?}"));
            }
            let rel = core::ptr::read_unaligned((site + 1) as *const i32);
            let target = (site + 5).wrapping_add_signed(rel as isize);
            let peer = owner(target).ok_or("pcall jump owner unknown")?;
            if !peer.to_ascii_lowercase().ends_with("\\sab_asi.asi") {
                return Err(format!("pcall owned by {peer}; refused"));
            }
            let _ = log::info(
                "game",
                &format!("coexistence: chaining existing pcall owner {peer}"),
            );
        }
        let init = minhook_sys::MH_Initialize();
        if init != minhook_sys::MH_OK && init != minhook_sys::MH_ERROR_ALREADY_INITIALIZED {
            return Err(format!("MinHook init {init}"));
        }
        let mut original = core::ptr::null_mut();
        let code =
            minhook_sys::MH_CreateHook(site as *mut c_void, detour as *mut c_void, &mut original);
        if code != minhook_sys::MH_OK {
            return Err(format!("create pcall hook {code}"));
        }
        ORIGINAL
            .set(core::mem::transmute::<*mut c_void, Pcall>(original))
            .map_err(|_| "original already set")?;
        let code = minhook_sys::MH_EnableHook(site as *mut c_void);
        if code != minhook_sys::MH_OK {
            return Err(format!("enable pcall hook {code}"));
        }
        let _ = log::info(
            "game",
            "protected-call hook installed; waiting for game thread",
        );
        Ok(())
    }
}

fn lua_quote(text: &str) -> String {
    let mut out = String::from("\"");
    for byte in text.bytes() {
        out.push_str(&format!("\\{byte:03}"));
    }
    out.push('"');
    out
}
