//! M1-offline integration smoke: the **real SABSE core seams** against the **fake Lua 5.1.0 VM**.
//!
//! `sabse-fakehost smoke` wires the same core code paths the in-game build will use, with the game
//! process replaced by the offline fake VM. It proves, offline and with no game files:
//!
//! 1. **Boot** — `sabse_core::boot::bootstrap` with injected temp paths runs the frozen boot order
//!    (log → config → safe-mode → catalogue → mod discovery → ready), returns `Step::Ok`, writes the
//!    expected log lines, records a clean shutdown breadcrumb, and is re-runnable; the
//!    `SABSE.safe` sentinel forces safe mode.
//! 2. **Catalogue verification** — `sabse_core::catalogue_glue::verify_bindings` against the real
//!    synthetic `_G` (26 tables / 898 bindings):
//!    - tier 1 (honest offline tier): existence + function type, reported as
//!      "existence+type fallback" because the fake VM's C pointers are host markers, not game thunks;
//!    - tier 2 (verifier logic): pointer-identity branch exercised through a **host-owned map** from
//!      the fake per-binding marker pointers to the catalogued thunk VAs, plus a tampered-map negative
//!      that must be detected. This proves the verify algorithm/identity branch, *not* in-game
//!      thunk identity.
//! 3. **Binding registry + generation replay** — `sabse_core::bindings::BindingRegistry` rules
//!    (reserved tables, duplicates) and a registry → VM adapter; `sabse_core::vm::VmService` publish
//!    generations; `sabse_core::exec::CommandQueue` stamped work: stale-generation jobs are dropped,
//!    live-generation jobs run, and the namespace tables are reused on re-publish.
//! 4. **Console + mod manager** — `sabse_modmodel::console` classification/tokenizing/registry drives
//!    a command handler executed through the fake VM; `sabse_core::modman` discovers a temp
//!    `SABSE/mods` tree, builds the deterministic plan, and the host executes the planned entry
//!    chunks in order in the fake VM. A blocked (missing dependency), a rejected (invalid manifest)
//!    and a user-disabled mod must never run.
//!
//! Everything is temp-path based (`SABSE_FAKEHOST_SCRATCH` or `<exe dir>/sabse-fakehost-smoke`), so it
//! works as a normal developer command and in CI. What this proves vs. the game is written down in
//! `sabse/docs/M1_OFFLINE_INTEGRATION.md`; the short version: it proves the *seams and logic*, not
//! engine thunks/allocator/LTCG/hooks.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sabse_core::bindings::{self, BindError, BindingProbe, BindingRegistry};
use sabse_core::exec::CommandQueue;
use sabse_core::modman;
use sabse_core::vm::{VmService, VmState};
use sabse_core::{boot, catalogue_glue, diag};
use sabse_modmodel::console::{
    self, CommandRegistry, CommandSource, CommandSpec, ConsoleInput, HandlerId,
};
use sabse_modmodel::errors::ErrorCode;

use crate::check::CheckList;
use crate::lua::{Lua, LUA_TFUNCTION, LUA_TTABLE};
use crate::synthetic;
use crate::vm::{self, Value};

/// Run the complete M1-offline smoke suite.
pub fn run() -> CheckList {
    let mut checks = CheckList::new();

    // 0. Preconditions: provenance-pinned Lua source, frozen catalogue, game ABI.
    checks.append(crate::vendor::integrity_checks());
    checks.append(crate::catalogue::invariants());
    let facts = crate::abi::AbiFacts::probe();
    checks.check(
        facts.lua_number_size == 4 && facts.tvalue_size == 8 && facts.lua_version_num == 501,
        "smoke: fake VM is the game's Lua ABI (5.1.0 float, 8-byte TValue)",
        format!(
            "lua_Number={} TValue={} version={} size_t={}",
            facts.lua_number_size, facts.tvalue_size, facts.lua_version_num, facts.size_t_size
        ),
    );

    let scratch = match Scratch::new() {
        Ok(scratch) => scratch,
        Err(err) => {
            checks.fail("smoke: temp scratch workspace", err);
            return checks;
        }
    };
    checks.pass(
        "smoke: temp scratch workspace",
        scratch.root().display().to_string(),
    );

    // 1. Boot the real core offline.
    checks.append(boot_checks(scratch.root()));

    // 2-4. Everything else runs against one real stock Lua state with the synthetic engine `_G`.
    match Lua::new_with_stdlib() {
        Ok(lua) => {
            checks.pass(
                "smoke: created stock Lua 5.1.0 state (luaL_openlibs + 40-slot budget)",
                crate::GAME_LUA_ABI,
            );
            match synthetic::publish(&lua) {
                Ok(published) => {
                    checks.check(
                        published.tables == 26 && published.bindings == 898,
                        "smoke: published synthetic engine _G (26 tables / 898 bindings)",
                        format!("{published:?}"),
                    );
                    checks.append(catalogue_checks(&lua));
                    checks.append(registry_checks(&lua));
                    checks.append(console_checks(&lua));
                    checks.append(mods_checks(&lua, scratch.root()));
                    if lua.top() == 0 {
                        checks.pass("smoke: fake VM stack balanced at end", "top = 0");
                    } else {
                        checks.fail(
                            "smoke: fake VM stack balanced at end",
                            format!("top = {}", lua.top()),
                        );
                    }
                }
                Err(err) => checks.fail("smoke: publish synthetic engine _G", err),
            }
        }
        Err(err) => checks.fail("smoke: create stock Lua 5.1.0 state", err),
    }

    // Never leave a logger writer thread behind (the process must exit cleanly).
    sabse_core::log::shutdown();
    let ok = checks.is_ok();
    scratch.finish(ok);
    checks
}

// ---------------------------------------------------------------------------------------------------
// Scratch workspace
// ---------------------------------------------------------------------------------------------------

/// Per-run temp workspace. Lives under `SABSE_FAKEHOST_SCRATCH` when set (tests/CI), else next to the
/// executable, else in the OS temp dir — never a hard-coded machine path.
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new() -> Result<Scratch, String> {
        let base = if let Some(dir) = std::env::var_os("SABSE_FAKEHOST_SCRATCH") {
            if dir.is_empty() {
                default_scratch_base()?
            } else {
                PathBuf::from(dir)
            }
        } else {
            default_scratch_base()?
        };
        std::fs::create_dir_all(&base)
            .map_err(|e| format!("cannot create scratch base {}: {e}", base.display()))?;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = base.join(format!("run-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&root)
            .map_err(|e| format!("cannot create scratch run dir {}: {e}", root.display()))?;
        Ok(Scratch { root })
    }

    fn root(&self) -> &Path {
        &self.root
    }

    /// Best-effort cleanup (kept on failure for diagnosis).
    fn finish(&self, ok: bool) {
        if ok {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

fn default_scratch_base() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return Ok(dir.join("sabse-fakehost-smoke"));
        }
    }
    Ok(std::env::temp_dir().join("sabse-fakehost-smoke"))
}

// ---------------------------------------------------------------------------------------------------
// 1. Boot
// ---------------------------------------------------------------------------------------------------

fn boot_checks(scratch: &Path) -> CheckList {
    let mut checks = CheckList::new();
    let dir = scratch.join("boot-normal");
    let (result, _log_text) = run_bootstrap(&dir, false);
    checks.check(
        result.step == boot::Step::Ok,
        "boot: bootstrap Step::Ok",
        format!("step = {:?}", result.step),
    );
    checks.check(
        result.gate.is_none(),
        "boot: build gate skipped via BootOptions::skip_build_gate (host path)",
        "",
    );
    checks.check(
        !result.safe_mode.active,
        "boot: clean first run starts in normal mode",
        format!("{:?}", result.safe_mode),
    );
    checks.check(
        result.config.core.api_safe,
        "boot: default config loaded (core.api_safe)",
        format!(
            "api_safe={} log.max_mb={}",
            result.config.core.api_safe, result.config.log.max_mb
        ),
    );
    checks.check(
        result.about.log_path.ends_with("SABSE.log"),
        "boot: About reports the injected log path",
        result.about.log_path.clone(),
    );

    checks.append(bootstrap_log_line_checks(&dir));
    checks.append(breadcrumb_checks(&dir));
    checks.append(bootstrap_rerun_checks(&dir));
    checks.append(safe_mode_checks(scratch));

    // The logger is a process-global; leave it shut down for later sections.
    sabse_core::log::shutdown();
    checks
}

fn boot_options(dir: &Path) -> boot::BootOptions {
    let sabse = dir.join("SABSE");
    boot::BootOptions {
        game_dir: Some(dir.to_path_buf()),
        config_path: Some(sabse.join("sabse.ini")),
        log_path: Some(sabse.join("SABSE.log")),
        sentinel_path: Some(sabse.join("SABSE.safe")),
        breadcrumb_path: Some(sabse.join("breadcrumb.txt")),
        skip_build_gate: true,
        ..Default::default()
    }
}

/// Run one bootstrap and return `(result, log text)`; the logger is shut down before reading.
fn run_bootstrap(dir: &Path, force_safe: bool) -> (boot::BootResult, String) {
    sabse_core::log::shutdown();
    if force_safe {
        let sabse = dir.join("SABSE");
        let _ = std::fs::create_dir_all(&sabse);
        let _ = std::fs::write(sabse.join("SABSE.safe"), b"");
    }
    let opts = boot_options(dir);
    let result = boot::bootstrap(&opts);
    boot::shutdown_orderly(opts.breadcrumb_path.as_deref());
    sabse_core::log::shutdown();
    let log_path = opts.log_path.clone().unwrap_or_default();
    let log_text = std::fs::read_to_string(&log_path)
        .unwrap_or_else(|e| format!("<cannot read log {}: {e}>", log_path.display()));
    (result, log_text)
}

fn bootstrap_log_line_checks(dir: &Path) -> CheckList {
    let mut checks = CheckList::new();
    let log_path = dir.join("SABSE").join("SABSE.log");
    let text = std::fs::read_to_string(&log_path).unwrap_or_default();
    checks.check(
        log_path.is_file(),
        "boot: log file created at the injected path",
        log_path.display().to_string(),
    );
    for (name, needle) in [
        ("boot", "boot: SABSE core 0.1.0-m0 starting"),
        ("config", "config: "),
        ("safety", "safety: safe mode OFF: normal mode"),
        (
            "catalogue",
            "catalogue: catalogue ok: 898 bindings / 26 tables / 5 builds / 36 addresses",
        ),
        ("modman", "modman: discovery: 0 mod dirs"),
        (
            "ready",
            "boot: ready: safe_mode=false engine_features=false",
        ),
        ("shutdown", "boot: SABSE core shutting down"),
    ] {
        let present = text.contains(needle);
        checks.check(
            present,
            format!("boot: log line present ({name})"),
            if present {
                needle.to_string()
            } else {
                format!("missing {needle:?} in {} bytes of log", text.len())
            },
        );
    }
    checks
}

fn breadcrumb_checks(dir: &Path) -> CheckList {
    let mut checks = CheckList::new();
    let path = dir.join("SABSE").join("breadcrumb.txt");
    checks.check(
        path.is_file(),
        "boot: breadcrumb written by the boot phase/shutdown",
        path.display().to_string(),
    );
    let clean = diag::Breadcrumb::new(path, 1).previous_run_was_clean();
    checks.check(
        clean,
        "boot: orderly shutdown recorded a clean breadcrumb",
        format!("previous_run_was_clean = {clean}"),
    );
    checks
}

fn bootstrap_rerun_checks(dir: &Path) -> CheckList {
    let mut checks = CheckList::new();
    let (result, _) = run_bootstrap(dir, false);
    checks.check(
        result.step == boot::Step::Ok,
        "boot: second bootstrap on the same install is Step::Ok",
        format!("step = {:?}", result.step),
    );
    checks.check(
        result.breadcrumb_clean_before,
        "boot: second run observes the previous clean shutdown",
        "",
    );
    checks
}

fn safe_mode_checks(scratch: &Path) -> CheckList {
    let mut checks = CheckList::new();
    let dir = scratch.join("boot-safe");
    let (result, log_text) = run_bootstrap(&dir, true);
    checks.check(
        result.step == boot::Step::Ok,
        "boot: safe-mode bootstrap Step::Ok (never refuses to load)",
        format!("step = {:?}", result.step),
    );
    checks.check(
        result.safe_mode.active && result.about.safe_mode,
        "boot: SABSE.safe sentinel forces safe mode",
        format!("{:?}", result.safe_mode),
    );
    checks.check(
        log_text.contains("safety: safe mode ACTIVE"),
        "boot: safe-mode log line present",
        log_text
            .lines()
            .find(|line| line.contains("safety:"))
            .unwrap_or("<no safety line>")
            .to_string(),
    );
    checks
}

// ---------------------------------------------------------------------------------------------------
// 2. Catalogue verification against the synthetic VM
// ---------------------------------------------------------------------------------------------------

/// Which tier the catalogue probe reports.
enum ProbeTier {
    /// Honest offline tier: the fake VM cannot expose game thunk pointers.
    ExistenceType,
    /// Verifier-logic tier: map the fake per-binding marker pointer to the catalogued thunk VA.
    SimulatedIdentity(BTreeMap<u32, u32>),
}

/// `BindingProbe` backed by the fake Lua VM (see `sabse_core::bindings::BindingProbe`).
struct FakeVmProbe<'a> {
    lua: &'a Lua,
    tier: ProbeTier,
}

impl<'a> FakeVmProbe<'a> {
    fn new(lua: &'a Lua, tier: ProbeTier) -> Self {
        Self { lua, tier }
    }
}

impl BindingProbe for FakeVmProbe<'_> {
    fn table_exists(&mut self, table: &str) -> bool {
        let base = self.lua.top();
        let exists = self.lua.globals_get(table).is_ok() && self.lua.type_of(-1) == LUA_TTABLE;
        self.lua.restore_top(base);
        exists
    }

    fn field_is_function(&mut self, table: &str, name: &str) -> bool {
        let base = self.lua.top();
        let mut is_function = false;
        if self.lua.globals_get(table).is_ok() && self.lua.type_of(-1) == LUA_TTABLE {
            self.lua.get_field(-1, name);
            is_function = self.lua.type_of(-1) == LUA_TFUNCTION;
        }
        self.lua.restore_top(base);
        is_function
    }

    fn function_ptr(&mut self, table: &str, name: &str) -> Option<u32> {
        let ProbeTier::SimulatedIdentity(map) = &self.tier else {
            return None;
        };
        let base = self.lua.top();
        let mut pointer = None;
        if self.lua.globals_get(table).is_ok() && self.lua.type_of(-1) == LUA_TTABLE {
            self.lua.get_field(-1, name);
            pointer = self.lua.to_c_function(-1).map(|f| f as usize as u32);
        }
        self.lua.restore_top(base);
        pointer.and_then(|ptr| map.get(&ptr).copied())
    }
}

fn catalogue_checks(lua: &Lua) -> CheckList {
    let mut checks = CheckList::new();
    let base = lua.top();

    // Tier 1 — existence + function type (what the fake VM can honestly prove).
    let mut probe = FakeVmProbe::new(lua, ProbeTier::ExistenceType);
    let report = catalogue_glue::verify_bindings(&mut probe);
    checks.check(
        report.ok(),
        "catalogue: verify_bindings 898/898 against the synthetic VM (existence+type tier)",
        report.summary(),
    );
    checks.check(
        report.checked == 898,
        "catalogue: verify_bindings checked all 898 catalogued bindings",
        format!("checked = {}", report.checked),
    );
    checks.check(
        !report.identity_available,
        "catalogue: tier 1 honestly reports existence+type fallback (no pointer identity)",
        report.summary(),
    );
    if !report.ok() {
        checks.fail(
            "catalogue: tier-1 failure detail",
            format!(
                "tables_missing={:?} bindings_missing={:?} not_function={:?}",
                report.tables_missing, report.bindings_missing, report.bindings_not_function
            ),
        );
    }
    checks.check(
        lua.top() == base,
        "catalogue: tier-1 probe leaves the VM stack balanced",
        format!("top = {}", lua.top()),
    );

    // Tier 2 — pointer-identity branch, exercised through a host-owned fake-pointer → thunk-VA map.
    match simulated_identity_map() {
        Ok(map) => {
            checks.check(
                map.len() == 898,
                "catalogue: host-owned fake-pointer → catalogued-thunk-VA map covers 898 bindings",
                format!("{} entries", map.len()),
            );
            let mut identity_probe =
                FakeVmProbe::new(lua, ProbeTier::SimulatedIdentity(map.clone()));
            let identity_report = catalogue_glue::verify_bindings(&mut identity_probe);
            checks.check(
                identity_report.ok(),
                "catalogue: verifier identity branch accepts the mapped pointers (898/898)",
                identity_report.summary(),
            );
            checks.check(
                identity_report.identity_available,
                "catalogue: tier 2 reports pointer identity available",
                identity_report.summary(),
            );
            if !identity_report.ok() {
                checks.fail(
                    "catalogue: tier-2 failure detail",
                    format!("identity_mismatch={:?}", identity_report.identity_mismatch),
                );
            }

            // Negative control: one corrupted pointer→VA mapping must be detected precisely.
            let mut tampered = map;
            if let Some((pointer, expected)) = tampered.iter().next().map(|(p, v)| (*p, *v)) {
                tampered.insert(pointer, expected.wrapping_add(4));
            }
            let mut bad_probe = FakeVmProbe::new(lua, ProbeTier::SimulatedIdentity(tampered));
            let bad_report = catalogue_glue::verify_bindings(&mut bad_probe);
            checks.check(
                !bad_report.ok() && bad_report.identity_mismatch.len() == 1,
                "catalogue: identity tier detects a tampered thunk-pointer mapping (negative control)",
                format!(
                    "mismatches = {} ({:?})",
                    bad_report.identity_mismatch.len(),
                    bad_report.identity_mismatch
                ),
            );
            checks.check(
                lua.top() == base,
                "catalogue: tier-2 probe leaves the VM stack balanced",
                format!("top = {}", lua.top()),
            );
        }
        Err(err) => checks.fail("catalogue: build pointer-identity map", err),
    }

    // Honesty line: keep the tier distinction visible in the smoke output.
    checks.pass(
        "catalogue: tier honesty",
        "existence+type is the real offline tier; the identity tier is exercised through a \
         host-owned fake-pointer→catalogued-VA map and does NOT prove in-game thunk identity",
    );
    checks
}

/// Map every fake per-binding marker pointer to the catalogued thunk VA for the same `(table, name)`.
fn simulated_identity_map() -> Result<BTreeMap<u32, u32>, String> {
    let pointers = crate::catalogue::marker_pointers();
    let pointer_count = pointers.len();
    if pointer_count != 898 {
        return Err(format!("expected 898 marker pointers, got {pointer_count}"));
    }
    let catalogue = sabse_catalogue::bindings();
    let mut map = BTreeMap::new();
    let mut unresolved = Vec::new();
    for (table, name, pointer) in pointers {
        match catalogue
            .iter()
            .find(|row| row.table == table && row.lua_name == name)
        {
            Some(row) => {
                map.insert(pointer, row.thunk_va);
            }
            None => unresolved.push(format!("{table}.{name}")),
        }
    }
    if !unresolved.is_empty() {
        return Err(format!(
            "{} marker bindings have no catalogue thunk VA (e.g. {:?})",
            unresolved.len(),
            &unresolved[..unresolved.len().min(3)]
        ));
    }
    if map.len() != pointer_count {
        return Err(format!(
            "fake pointer map is not injective: {} entries for {pointer_count} pointers",
            map.len()
        ));
    }
    Ok(map)
}

// ---------------------------------------------------------------------------------------------------
// 3. Binding registry, VM generations and queued work
// ---------------------------------------------------------------------------------------------------

fn registry_checks(lua: &Lua) -> CheckList {
    let mut checks = CheckList::new();
    let base = lua.top();

    // Generation lifecycle.
    let mut vm = VmService::new();
    checks.check(
        vm.state() == VmState::NotReady && !vm.can_execute(),
        "registry: VmService starts NotReady (no work may execute)",
        format!("state = {:?}", vm.state()),
    );
    let gen1 = vm.on_publish();
    checks.check(
        gen1.generation == 1 && vm.can_execute(),
        "registry: publish starts generation 1 and enables work",
        format!("generation = {}", gen1.generation),
    );

    // Core registry (reserved tables allowed) and a mod-like registry (reserved tables refused).
    let mut core_registry = BindingRegistry::new(true);
    let core_registered = core_registry.register("SABSE", "Log").is_ok()
        && core_registry.register("SABSE", "Version").is_ok();
    checks.check(
        core_registered && core_registry.total() == 2,
        "registry: core may register SABSE.* bindings",
        format!("total = {}", core_registry.total()),
    );
    let mut mod_registry = BindingRegistry::new(false);
    let mod_registered = mod_registry.register("SmokeMod", "Hello").is_ok();
    checks.check(
        mod_registered && mod_registry.total() == 1,
        "registry: mod table registration accepted",
        format!("total = {}", mod_registry.total()),
    );
    checks.check_eq(
        "registry: mod cannot claim the reserved SABSE namespace",
        mod_registry.register("SABSE", "Evil"),
        Err(BindError::ReservedTable),
    );
    checks.check_eq(
        "registry: duplicate binding rejected",
        core_registry.register("SABSE", "Log"),
        Err(BindError::Duplicate {
            table: "SABSE".into(),
            name: "Log".into(),
        }),
    );

    // Publish generation 1 into the fake VM and call the registered bindings from Lua.
    let published = publish_registries(lua, &[&core_registry, &mod_registry]);
    checks.check(
        published.is_ok(),
        "registry: publish generation 1 into the fake VM",
        format!("{published:?}"),
    );
    let _ = vm::run_chunk(
        lua,
        "=(remember-namespaces)",
        "SABSE_SMOKE_TABLE = SABSE; SABSE_SMOKE_MOD = SmokeMod",
    );
    checks.append(expect_chunk_run(
        lua,
        "registry: Lua calls a core-registered binding through the VM",
        "return SABSE.Log(1, 2)",
        vec![Value::String("stub:SABSE.Log/2".into())],
    ));
    checks.append(expect_chunk_run(
        lua,
        "registry: Lua calls a mod-registered binding through the VM",
        "return SmokeMod.Hello()",
        vec![Value::String("stub:SmokeMod.Hello/0".into())],
    ));

    // Generation 2: work stamped for generation 1 becomes stale and must be dropped.
    let gen2 = vm.on_publish();
    checks.check(
        !vm.accepts(gen1.generation) && vm.accepts(gen2.generation),
        "registry: generation 2 invalidates generation-1 work",
        format!(
            "gen1 accepted = {}, gen2 accepted = {}",
            vm.accepts(gen1.generation),
            vm.accepts(gen2.generation)
        ),
    );
    let mut queue: CommandQueue<&'static str> = CommandQueue::with_capacity(8);
    queue
        .push(gen1.generation, "return 'stale-generation-1'")
        .expect("queue accepts first item");
    let dropped = queue.drop_stale(gen2.generation);
    checks.check(
        dropped == 1 && queue.is_empty(),
        "exec: queued stale-generation work is dropped on publish",
        format!("dropped = {dropped}, remaining = {}", queue.len()),
    );

    // Registry replay for the new generation (the core replays registrations per publish).
    let mut core_registry_gen2 = BindingRegistry::new(true);
    let replayed = core_registry_gen2.register("SABSE", "Log").is_ok()
        && core_registry_gen2.register("SABSE", "Version").is_ok();
    checks.check(
        replayed,
        "registry: generation replay re-registers the same binding set",
        format!("total = {}", core_registry_gen2.total()),
    );
    let republished = publish_registries(lua, &[&core_registry_gen2]);
    checks.check(
        republished.is_ok(),
        "registry: re-publish generation 2 into the same VM (stock create-or-reuse)",
        format!("{republished:?}"),
    );

    // Queue drain executes only live-generation chunks; stale entries encountered in flight are dropped.
    queue
        .push(gen2.generation, "return SABSE.Version()")
        .expect("queue accepts live item");
    queue
        .push(gen1.generation, "return 'stale-generation-1-in-flight'")
        .expect("queue accepts stale item");
    let mut ran: Vec<String> = Vec::new();
    let executed = queue.drain(gen2.generation, 8, |chunk: &mut &'static str| {
        let source = *chunk;
        match vm::run_chunk(lua, "=(queued-work)", source) {
            Ok(values) => {
                ran.push(
                    values
                        .iter()
                        .map(Value::render)
                        .collect::<Vec<_>>()
                        .join(","),
                );
                true
            }
            Err(_) => false,
        }
    });
    checks.check(
        executed == 1 && ran == vec!["stub:SABSE.Version/0".to_string()],
        "exec: drain executes only live-generation queued chunks",
        format!("executed = {executed}, ran = {ran:?}"),
    );
    checks.check(
        queue.stats().dropped_stale >= 2 && queue.stats().drained == 1,
        "exec: stale chunks dropped during drain are counted",
        format!("{:?}", queue.stats()),
    );

    // The re-publish must reuse the namespace tables (stock luaL_register behavior).
    checks.append(expect_chunk_run(
        lua,
        "registry: re-publish reuses the SABSE namespace table",
        "return rawequal(SABSE_SMOKE_TABLE, SABSE)",
        vec![Value::Bool(true)],
    ));
    checks.append(expect_chunk_run(
        lua,
        "registry: re-publish reuses the mod namespace table",
        "return rawequal(SABSE_SMOKE_MOD, SmokeMod)",
        vec![Value::Bool(true)],
    ));

    checks.check(
        lua.top() == base,
        "registry: registry/queue checks leave the VM stack balanced",
        format!("top = {}", lua.top()),
    );
    checks
}

/// Publish a set of `BindingRegistry`s into the fake VM as Lua closure stubs.
///
/// This is the fake-host adapter for `sabse_core::bindings::BindingRegistry`: every registered
/// `(table, name)` becomes a Lua function returning `stub:<table>.<name>/<argc>`. The real core will
/// publish C functions with the game's ABI; the names/tables/replay contract is identical.
fn publish_registries(lua: &Lua, registries: &[&BindingRegistry]) -> Result<(), String> {
    let mut by_table: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for registry in registries {
        for (table, name) in registry.iter() {
            by_table
                .entry(table.to_string())
                .or_default()
                .insert(name.to_string());
        }
    }
    let mut source = String::new();
    for (table, names) in &by_table {
        source.push_str(&format!(
            "do\n  local t = rawget(_G, {}); if type(t) ~= \"table\" then t = {{}}; rawset(_G, {}, t) end\n",
            lua_string(table),
            lua_string(table)
        ));
        for name in names {
            source.push_str(&format!(
                "  t[{}] = function(...) return \"stub:{}.{}\" .. \"/\" .. tostring(select(\"#\", ...)) end\n",
                lua_string(name),
                table,
                name
            ));
        }
        source.push_str("end\n");
    }
    vm::run_chunk(lua, "=(publish-registries)", &source)
        .map(|_| ())
        .map_err(|err| format!("{err}"))
}

fn expect_chunk_run(lua: &Lua, name: &str, source: &str, expected: Vec<Value>) -> CheckList {
    let mut checks = CheckList::new();
    match vm::run_chunk(lua, "=(smoke)", source) {
        Ok(values) => checks.check_eq(name, values, expected),
        Err(err) => checks.fail(name, format!("{err}")),
    }
    checks
}

/// Escape a Rust string as a Lua string literal (ASCII paths/identifiers used here).
fn lua_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------------------------------
// 4. Console model + mod manager
// ---------------------------------------------------------------------------------------------------

fn console_checks(lua: &Lua) -> CheckList {
    let mut checks = CheckList::new();
    let base = lua.top();

    let mut registry = CommandRegistry::with_core_commands();
    let core_count = registry.len();
    checks.check(
        core_count >= 5 && registry.lookup("help").is_some(),
        "console: v0.1 core command set registered",
        format!("{core_count} commands: {:?}", registry.names()),
    );

    let spec = CommandSpec::new(
        "smoke.echo",
        vec!["echo".to_string()],
        "/smoke.echo <text>",
        "Echo text through the fake Lua VM (M1 offline smoke)",
        CommandSource::Mod("m1-smoke".to_string()),
        HandlerId(1001),
    );
    checks.check(
        registry.register(spec).is_ok(),
        "console: mod command registration succeeds",
        "/smoke.echo (mod m1-smoke, handler 1001)",
    );
    let duplicate = registry.register(CommandSpec::new(
        "smoke.echo",
        Vec::new(),
        "/smoke.echo",
        "duplicate",
        CommandSource::Core,
        HandlerId(1002),
    ));
    checks.check(
        matches!(&duplicate, Err(diagnostic) if diagnostic.code == ErrorCode::E021),
        "console: duplicate command rejected with E021",
        format!("{duplicate:?}"),
    );

    // Parse a console line through the model, then execute its handler through the fake VM.
    let line = "/smoke.echo \"hello world\"";
    match console::classify_line(line) {
        Ok(ConsoleInput::Command(command)) => {
            checks.check(
                command.name == "smoke.echo" && command.args == vec!["hello world".to_string()],
                "console: classify/tokenize quoted command arguments",
                format!("{command:?}"),
            );
            let handler = registry.lookup(&command.name).map(|spec| spec.handler);
            checks.check_eq(
                "console: command lookup returns the mod handler id",
                handler,
                Some(HandlerId(1001)),
            );
            let handler_id = handler.map(|h| h.0).unwrap_or(0);
            match vm::run_chunk(lua, "=(console-handlers)", console_handler_bootstrap()) {
                Ok(_) => {
                    let dispatch = format!(
                        "return SABSE_CONSOLE.handlers[{handler_id}]({})",
                        lua_string(&command.args[0])
                    );
                    checks.append(expect_chunk_run(
                        lua,
                        "console: handler executes through the fake VM",
                        &dispatch,
                        vec![Value::String("echo:hello world".into())],
                    ));
                }
                Err(err) => checks.fail(
                    "console: handler executes through the fake VM",
                    format!("cannot define handler table: {err}"),
                ),
            }
        }
        other => checks.fail(
            "console: classify/tokenize quoted command arguments",
            format!("unexpected classification: {other:?}"),
        ),
    }

    // Unknown commands produce the frozen exact message.
    checks.check_eq(
        "console: unknown command message is exact",
        CommandRegistry::unknown_command_message("nope"),
        "E: unknown command '/nope' (try /help)".to_string(),
    );
    checks.check(
        registry.lookup("nope").is_none(),
        "console: unknown command is not resolvable",
        "",
    );
    checks.check(
        registry.render_help().contains("/smoke.echo <text>"),
        "console: help rendering includes mod commands",
        registry
            .render_command_help("smoke.echo")
            .unwrap_or_default(),
    );

    // Expression / statement modes go through the same fake VM.
    match console::classify_line("= 1+1") {
        Ok(ConsoleInput::Expression { expr }) => {
            let source = format!("return ({expr})");
            checks.append(expect_chunk_run(
                lua,
                "console: `= expr` mode evaluates through the fake VM",
                &source,
                vec![Value::Number(2.0)],
            ));
        }
        other => checks.fail(
            "console: `= expr` mode evaluates through the fake VM",
            format!("unexpected classification: {other:?}"),
        ),
    }
    match console::classify_line("SABSE_SMOKE_MARKER = 7") {
        Ok(ConsoleInput::Lua { source }) => {
            let run = vm::run_chunk(lua, "=(console-lua)", &source).and_then(|_| {
                vm::run_chunk(lua, "=(console-lua-read)", "return SABSE_SMOKE_MARKER")
            });
            match run {
                Ok(values) => checks.check_eq(
                    "console: raw Lua statement mode executes through the fake VM",
                    values,
                    vec![Value::Number(7.0)],
                ),
                Err(err) => checks.fail(
                    "console: raw Lua statement mode executes through the fake VM",
                    format!("{err}"),
                ),
            }
        }
        other => checks.fail(
            "console: raw Lua statement mode executes through the fake VM",
            format!("unexpected classification: {other:?}"),
        ),
    }

    checks.check(
        lua.top() == base,
        "console: console checks leave the VM stack balanced",
        format!("top = {}", lua.top()),
    );
    checks
}

fn console_handler_bootstrap() -> &'static str {
    r#"
    SABSE_CONSOLE = { handlers = {} }
    SABSE_CONSOLE.handlers[1001] = function(text)
      return "echo:" .. tostring(text)
    end
    "#
}

fn mods_checks(lua: &Lua, scratch: &Path) -> CheckList {
    let mut checks = CheckList::new();
    let base = lua.top();

    let game = scratch.join("game-mods");
    let mods_dir = game.join(modman::MODS_SUBDIR);
    if let Err(err) = std::fs::create_dir_all(&mods_dir) {
        checks.fail("modman: create temp mod tree", format!("{err}"));
        return checks;
    }
    let out_path = scratch.join("mod-runs.txt");
    let entry = mod_entry_chunk();

    // Two startup mods: `beta` depends on `alpha`, so the plan order must be alpha → beta.
    let alpha = write_test_mod(&mods_dir, "alpha", &manifest("alpha", 10, &[]), entry);
    let beta = write_test_mod(&mods_dir, "beta", &manifest("beta", 20, &["alpha"]), entry);
    // Blocked: valid manifest, missing required dependency.
    let blocked = write_test_mod(
        &mods_dir,
        "blocked_mod",
        &manifest("blocked_mod", 30, &["missing_dep"]),
        entry,
    );
    // Rejected: invalid manifest (unsupported apiVersion).
    let rejected = write_test_mod(
        &mods_dir,
        "broken_manifest",
        r#"return {
  name = "broken_manifest",
  version = "1.0.0",
  author = "m1-smoke",
  apiVersion = 99,
  priority = 40,
  entry = "main.lua",
}
"#,
        entry,
    );
    // Disabled by the user.
    let disabled = write_test_mod(
        &mods_dir,
        "disabled_mod",
        &manifest("disabled_mod", 50, &[]),
        entry,
    );
    let disabled_list = game.join("SABSE/state/disabled.txt");
    let _ = std::fs::create_dir_all(disabled_list.parent().unwrap_or(Path::new(".")));
    let _ = std::fs::write(&disabled_list, "disabled_mod\n");

    checks.check(
        [&alpha, &beta, &blocked, &rejected, &disabled]
            .iter()
            .all(|manifest| manifest.is_file()),
        "modman: temp mod tree written (5 dirs, manifests + entries)",
        game.display().to_string(),
    );

    let ctx = modman::manifest_context(
        bindings::API_VERSION,
        catalogue_glue::known_build_ids(),
        None,
    );
    let (discovered, plan) = modman::startup_scan(&game, &ctx);

    checks.check_eq(
        "modman: discovered the 5 mod directories",
        discovered.found,
        5usize,
    );
    checks.check_eq(
        "modman: 4 manifests validated / 1 rejected",
        (discovered.mods.len(), discovered.rejected.len()),
        (4usize, 1usize),
    );
    checks.check_eq(
        "modman: deterministic startup order (priority + dependency)",
        plan.order_names(),
        vec!["alpha", "beta"],
    );
    checks.check(
        plan.blocked.len() == 1 && plan.blocked[0].name == "blocked_mod",
        "modman: missing-dependency mod is blocked with an attributable reason",
        plan.blocked
            .first()
            .map(|blocked| {
                format!(
                    "{} {} (chain {})",
                    blocked.diagnostic.code.code(),
                    blocked.diagnostic.message,
                    blocked.chain.join(" -> ")
                )
            })
            .unwrap_or_default(),
    );
    checks.check(
        plan.disabled.len() == 1 && plan.disabled[0].name == "disabled_mod",
        "modman: user-disabled mod is excluded from the startup order",
        format!(
            "{:?}",
            plan.disabled.iter().map(|m| &m.name).collect::<Vec<_>>()
        ),
    );
    let counts = plan.counts();
    checks.check(
        counts.active == 2
            && counts.blocked == 1
            && counts.disabled == 1
            && counts.validated == 4
            && counts.rejected == 0
            && discovered.rejected.len() == 1,
        "modman: plan counts (2 active, 1 blocked, 1 disabled; 1 rejected at discovery)",
        format!(
            "{counts:?}, discovery rejected = {}",
            discovered.rejected.len()
        ),
    );

    // Execute the planned entry chunks in order in the fake VM.
    let _ = std::fs::write(&out_path, b"");
    let set_out = format!(
        "SABSE_TEST_OUT = {}",
        lua_string(&out_path.display().to_string())
    );
    if let Err(err) = vm::run_chunk(lua, "=(mod-out)", &set_out) {
        checks.fail("mods: publish mod-run output path", format!("{err}"));
    }
    let entry_dir: BTreeMap<String, String> = discovered
        .mods
        .iter()
        .map(|mod_| (mod_.dir.clone(), mod_.manifest.entry.clone()))
        .collect();

    let mut executed_names: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for planned in &plan.ordered {
        let Some(entry_file) = entry_dir.get(&planned.dir) else {
            errors.push(format!("no entry file for {}", planned.dir));
            continue;
        };
        let entry_path = mods_dir.join(&planned.dir).join(entry_file);
        match std::fs::read_to_string(&entry_path) {
            Ok(source) => {
                // Per-mod environment: the mod name is the only ambient input the fake host gives the
                // entry chunk (a M1 placeholder for the per-mod environment table).
                let source = format!("SABSE_TEST_MOD = {}\n{source}", lua_string(&planned.name));
                match vm::run_chunk(lua, &format!("@{}", entry_path.display()), &source) {
                    Ok(_) => executed_names.push(planned.name.clone()),
                    Err(err) => errors.push(format!("{}: {err}", planned.name)),
                }
            }
            Err(err) => errors.push(format!("{}: cannot read entry: {err}", planned.name)),
        }
    }
    checks.check(
        errors.is_empty(),
        "mods: all planned entry chunks executed without error",
        if errors.is_empty() {
            format!("{} chunks", executed_names.len())
        } else {
            errors.join("; ")
        },
    );
    checks.check_eq(
        "mods: entry chunks executed in the planned order",
        executed_names,
        vec!["alpha".to_string(), "beta".to_string()],
    );
    let runs = std::fs::read_to_string(&out_path).unwrap_or_default();
    let run_lines: Vec<&str> = runs.lines().filter(|line| !line.is_empty()).collect();
    checks.check_eq(
        "mods: mod entry chunks wrote their markers in load order",
        run_lines,
        vec!["alpha", "beta"],
    );
    checks.check(
        !runs.contains("blocked_mod")
            && !runs.contains("disabled_mod")
            && !runs.contains("broken_manifest"),
        "mods: blocked/rejected/disabled mods never ran",
        format!("mod-run output = {runs:?}"),
    );
    checks.check(
        [&blocked, &rejected, &disabled]
            .iter()
            .all(|manifest| manifest.is_file()),
        "mods: the non-run mods did have entry chunks present (absence proves blocking, not a missing file)",
        "",
    );

    checks.check(
        lua.top() == base,
        "mods: mod-manager checks leave the VM stack balanced",
        format!("top = {}", lua.top()),
    );
    checks
}

/// Entry chunk used by the startup mods: appends the mod name to the fake host's temp output file.
fn mod_entry_chunk() -> &'static str {
    r#"
local file = assert(io.open(SABSE_TEST_OUT, "a"))
file:write(SABSE_TEST_MOD .. "\n")
file:close()
"#
}

fn manifest(name: &str, priority: i32, dependencies: &[&str]) -> String {
    let deps = if dependencies.is_empty() {
        "{}".to_string()
    } else {
        let items: Vec<String> = dependencies.iter().map(|dep| format!("{dep:?}")).collect();
        format!("{{ {} }}", items.join(", "))
    };
    format!(
        r#"return {{
  name = "{name}",
  version = "1.0.0",
  author = "m1-smoke",
  apiVersion = 1,
  priority = {priority},
  dependencies = {deps},
  entry = "main.lua",
}}
"#
    )
}

/// Write `<mods_dir>/<dir>/manifest.lua` + `main.lua`; returns the manifest path.
fn write_test_mod(mods_dir: &Path, dir: &str, manifest: &str, entry: &str) -> PathBuf {
    let mod_dir = mods_dir.join(dir);
    let _ = std::fs::create_dir_all(&mod_dir);
    let manifest_path = mod_dir.join(modman::MANIFEST_FILE);
    let _ = std::fs::write(&manifest_path, manifest);
    let _ = std::fs::write(mod_dir.join("main.lua"), entry);
    manifest_path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lua_string_escapes_paths_and_quotes() {
        assert_eq!(lua_string("plain"), "\"plain\"");
        assert_eq!(lua_string(r#"a"b"#), r#""a\"b""#);
        assert_eq!(lua_string(r"a\b"), r#""a\\b""#);
        assert_eq!(lua_string("a\nb"), r#""a\nb""#);
    }

    #[test]
    fn console_bootstrap_snippet_defines_the_handler() {
        let snippet = console_handler_bootstrap();
        assert!(snippet.contains("handlers[1001]"));
        assert!(snippet.contains("echo:"));
    }

    #[test]
    fn simulated_identity_map_is_complete_and_injective() {
        let map = simulated_identity_map().expect("identity map");
        assert_eq!(map.len(), 898);
        // Catalogue thunk VAs are real fixed-image addresses from the frozen fixture.
        assert!(map.values().all(|va| *va >= 0x0040_0000));
        assert!(map.values().any(|va| *va == 0x0071_67c0));
    }
}
