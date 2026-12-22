//! Bootstrap: ordered, fail-closed initialization.
//!
//! Order (frozen architecture §2 / product spec §1): log → config → build identity/signature gate →
//! safe-mode decision → (M1+) hooks/VM. M0 implements the first four offline. Each step logs its outcome;
//! a failure never aborts the game, it disables the corresponding capability and reports a `Step`.
//!
//! The loader entry point (`SabseInitializeASI`) runs this on a worker thread (DLL rules: no real work
//! under the loader lock). The fake host calls [`bootstrap`] with injected paths, so the exact same code
//! is exercised offline.

use std::path::{Path, PathBuf};

use crate::buildgate::{self, BuildIdentity, GateReport, SignatureCheck, Tier};
use crate::catalogue_glue;
use crate::config::{self, Config};
use crate::diag::{About, Breadcrumb};
use crate::log;
use crate::modman;
use crate::safe_mode::{self, Decision as SafeDecision, PersistedState, SafeModeConfig};

/// Initialization step result. Non-zero = fail-closed refusal reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Ok = 0,
    Logging = 1,
    Config = 2,
    Identity = 3,
    Hooks = 4,
    Panic = 5,
}

/// Paths and overrides for one bootstrap (all optional: the loader derives them from the module path;
/// tests/host inject temp paths).
#[derive(Debug, Clone, Default)]
pub struct BootOptions {
    pub game_dir: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub log_path: Option<PathBuf>,
    pub exe_path: Option<PathBuf>,
    pub sentinel_path: Option<PathBuf>,
    pub breadcrumb_path: Option<PathBuf>,
    /// Persisted safe-mode state (clean marker + consecutive dirty-run counter); defaults next to the
    /// breadcrumb. Audit MF6/§5: auto safe mode must actually be reachable after N crashes.
    pub state_path: Option<PathBuf>,
    /// Skip the build gate (used by pure unit tests / host smoke tests).
    pub skip_build_gate: bool,
    /// Expected identity/signatures for the gate (integration; defaults are the frozen family values).
    pub identity: Option<BuildIdentity>,
    pub signatures: Vec<SignatureCheck>,
}

/// Result of a bootstrap: everything the rest of the programme needs to log and expose.
#[derive(Debug, Clone)]
pub struct BootResult {
    pub step: Step,
    pub about: About,
    pub config: Config,
    pub gate: Option<GateReport>,
    pub safe_mode: SafeDecision,
    pub breadcrumb_clean_before: bool,
}

impl BootResult {
    pub fn ok(&self) -> bool {
        self.step == Step::Ok
    }
    pub fn engine_features_allowed(&self) -> bool {
        self.step == Step::Ok
            && self
                .gate
                .as_ref()
                .map(GateReport::engine_features_allowed)
                .unwrap_or(false)
    }
}

/// Path of the persisted state file: next to the breadcrumb (`SABSE/state.txt` by default).
pub fn state_file_for(breadcrumb_path: &Path) -> PathBuf {
    breadcrumb_path
        .parent()
        .map(|p| p.join("state.txt"))
        .unwrap_or_else(|| PathBuf::from("state.txt"))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PersistedFile {
    clean: bool,
    dirty_run: u32,
}

fn read_state_file(path: &Path) -> Option<PersistedFile> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut out = PersistedFile::default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("clean=") {
            out.clean = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("dirty_run=") {
            out.dirty_run = v.trim().parse().unwrap_or(0);
        }
    }
    Some(out)
}

fn write_state_file(path: &Path, clean: bool, dirty_run: u32) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let text = format!(
        "clean={}\ndirty_run={}\n",
        if clean { 1 } else { 0 },
        dirty_run
    );
    let _ = std::fs::write(path, text);
}

fn read_prev_state(breadcrumb: &Breadcrumb, state_path: &Path) -> PersistedState {
    // A missing state file means "first run": treat it as clean (nothing to recover).
    let file = read_state_file(state_path).unwrap_or(PersistedFile {
        clean: true,
        dirty_run: 0,
    });
    let previous_run_clean = breadcrumb.previous_run_was_clean() && file.clean;
    // `dirty_run` counts *completed* consecutive dirty runs. If the previous run was not clean, the run
    // that just ended is one more completed dirty run.
    let completed_dirty = if previous_run_clean {
        0
    } else {
        file.dirty_run.saturating_add(1)
    };
    PersistedState {
        previous_run_clean,
        consecutive_dirty_runs: completed_dirty,
        sentinel_present: false, // filled by the caller with the real path
    }
}

/// Run the offline bootstrap. Never panics; every failure is a `Step` + log line.
pub fn bootstrap(opts: &BootOptions) -> BootResult {
    let mut about = About {
        core_version: crate::SABSE_VERSION.to_string(),
        api_version: 1,
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        ..About::default()
    };

    // 1) Logger: must come first so every later failure is visible.
    let game_dir = opts.game_dir.clone().unwrap_or_else(default_game_dir);
    let log_path = opts.log_path.clone().unwrap_or_else(|| {
        let mut p = game_dir.clone();
        p.push("SABSE");
        p.push("SABSE.log");
        if is_dir_writable(p.parent().unwrap_or(Path::new("."))) {
            p
        } else {
            log::default_log_path()
        }
    });
    let mut cfg = Config::default();
    let config_path = opts.config_path.clone().unwrap_or_else(|| {
        let mut p = game_dir.clone();
        p.push("SABSE");
        p.push("sabse.ini");
        p
    });
    match log::init(cfg.log_config(log_path.clone())) {
        Ok(path) => about.log_path = path.display().to_string(),
        Err(e) => {
            eprintln!("SABSE: cannot initialize logger: {e}");
            return BootResult {
                step: Step::Logging,
                about,
                config: cfg,
                gate: None,
                safe_mode: safe_mode::decide(
                    &SafeModeConfig {
                        force_safe_mode: false,
                        auto_safe_after: 0,
                    },
                    &PersistedState::default(),
                ),
                breadcrumb_clean_before: true,
            };
        }
    }
    let _ = log::info(
        "boot",
        &format!(
            "SABSE core {} starting (M0 offline bootstrap)",
            crate::SABSE_VERSION
        ),
    );

    // 2) Config: missing file = documented defaults (first run may write the template later; M0 only logs).
    let parsed = Config::load_or_default(&config_path);
    cfg = parsed.config;
    if config_path.exists() {
        let _ = log::info("config", &format!("loaded {}", config_path.display()));
    } else {
        let _ = log::warn(
            "config",
            &format!("{} not found; using defaults", config_path.display()),
        );
    }
    for d in &parsed.diags {
        match d.severity {
            config::Severity::Warn => {
                let _ = log::warn("config", &d.to_string());
            }
            config::Severity::Info => {
                let _ = log::info("config", &d.to_string());
            }
        }
    }
    for (k, v) in cfg.effective_values() {
        let _ = log::info("config", &format!("{k} = {v}"));
    }

    // 3) Safe-mode decision (sentinel + previous-run cleanliness).
    let breadcrumb_path = opts.breadcrumb_path.clone().unwrap_or_else(|| {
        let mut p = game_dir.clone();
        p.push("SABSE");
        p.push("breadcrumb.txt");
        p
    });
    let state_path = opts
        .state_path
        .clone()
        .unwrap_or_else(|| state_file_for(&breadcrumb_path));
    let mut breadcrumb = Breadcrumb::new(breadcrumb_path, cfg.safety.breadcrumb_ticks);
    let mut state = read_prev_state(&breadcrumb, &state_path);
    let sentinel = opts.sentinel_path.clone().unwrap_or_else(|| {
        let mut p = game_dir.clone();
        p.push("SABSE");
        p.push("SABSE.safe");
        p
    });
    state.sentinel_present = sentinel.exists();
    let safe_cfg = SafeModeConfig {
        force_safe_mode: cfg.safety.safe_mode,
        auto_safe_after: cfg.safety.auto_safe_after,
    };
    let safe = safe_mode::decide(&safe_cfg, &state);
    let _ = log::info("safety", &safe_mode::startup_line(&safe));
    about.safe_mode = safe.active;
    if state.consecutive_dirty_runs > 0 {
        let _ = log::warn(
            "safety",
            &format!(
                "previous runs without clean shutdown: {} consecutive (auto_safe_after = {})",
                state.consecutive_dirty_runs, cfg.safety.auto_safe_after
            ),
        );
    }
    // Persist "this run is in progress and not clean"; `dirty_run` holds completed dirty runs so far.
    write_state_file(&state_path, false, state.consecutive_dirty_runs);
    breadcrumb.phase("boot", if safe.active { "safe-mode" } else { "normal" });

    // 4) Catalogue health + build identity/signature gate (D6: every engine fact comes from the catalogue).
    let mut gate = None;
    let exe_path = opts.exe_path.clone().unwrap_or_else(|| {
        let mut p = game_dir.clone();
        p.push("Saboteur.exe");
        p
    });
    match catalogue_glue::validate_catalogue() {
        Ok(stats) => {
            let _ = log::info(
                "catalogue",
                &format!(
                    "catalogue ok: {} bindings / {} tables / {} builds / {} addresses / {} address checks / {} hook sites (provenance {})",
                    stats.bindings,
                    stats.tables,
                    stats.builds,
                    stats.addresses,
                    stats.address_checks,
                    stats.hook_sites,
                    sabse_catalogue::provenance_hash()
                ),
            );
        }
        Err(e) => {
            let _ = log::error("catalogue", &e);
            breadcrumb.phase("boot", "catalogue-refused");
            log::flush_blocking();
            return BootResult {
                step: Step::Identity,
                about,
                config: cfg,
                gate: None,
                safe_mode: safe,
                breadcrumb_clean_before: state.previous_run_clean,
            };
        }
    }
    if !opts.skip_build_gate {
        match std::fs::read(&exe_path) {
            Ok(bytes) => {
                let identity = opts
                    .identity
                    .clone()
                    .unwrap_or_else(catalogue_glue::build_identity);
                let signatures = if opts.signatures.is_empty() {
                    catalogue_glue::signature_checks()
                } else {
                    opts.signatures.clone()
                };
                let report = buildgate::gate(&bytes, &identity, &signatures);
                about.game_build_sha256 = report.sha256.clone();
                about.build_tier = format!("{:?}", report.tier);
                let _ = log::info(
                    "buildgate",
                    &format!(
                        "sha256={} tier={:?} known_hash={} signatures={} failed={} missing={}",
                        report.sha256,
                        report.tier,
                        report.hash_known,
                        report.signatures_checked,
                        report.signatures_failed.len(),
                        report.signatures_missing.len()
                    ),
                );
                for r in &report.identity_reasons {
                    let _ = log::warn("buildgate", r);
                }
                if report.tier == Tier::Refused {
                    let _ = log::error(
                        "buildgate",
                        "REFUSED: engine features disabled for this build",
                    );
                }
                gate = Some(report);
            }
            Err(e) => {
                let _ = log::warn(
                    "buildgate",
                    &format!(
                        "cannot read {}: {e}; engine features disabled",
                        exe_path.display()
                    ),
                );
            }
        }
    }

    // 4b) Mod discovery + deterministic load plan (pure model; VM loading happens in M1).
    let ctx = modman::manifest_context(
        crate::bindings::API_VERSION,
        catalogue_glue::known_build_ids(),
        None,
    );
    let (discovered, plan) = modman::startup_scan(&game_dir, &ctx);
    let _ = log::info(
        "modman",
        &format!(
            "discovery: {} mod dirs, {} validated, {} rejected",
            discovered.found,
            discovered.mods.len(),
            discovered.rejected.len()
        ),
    );
    modman::log_plan(&game_dir, &plan, &discovered.rejected);

    // 5) Core identity line (fingerprint of our own module, best effort).
    about.game_dir = game_dir.display().to_string();
    breadcrumb.phase("boot", "ready");
    let _ = log::info(
        "boot",
        &format!(
            "ready: safe_mode={} engine_features={}",
            safe.active,
            gate.as_ref()
                .map(|g| g.engine_features_allowed())
                .unwrap_or(false)
        ),
    );
    log::flush_blocking();

    BootResult {
        step: Step::Ok,
        about,
        config: cfg,
        gate,
        safe_mode: safe,
        breadcrumb_clean_before: state.previous_run_clean,
    }
}

/// Orderly shutdown: clean-shutdown marker + detach line + logger join (idempotent).
pub fn shutdown_orderly(breadcrumb_path: Option<&Path>) {
    if let Some(path) = breadcrumb_path {
        let mut b = Breadcrumb::new(path.to_path_buf(), 1);
        b.clean_shutdown("exit");
        write_state_file(&state_file_for(path), true, 0);
    }
    let _ = log::info("boot", "SABSE core shutting down");
    log::shutdown();
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(".sabse-write-probe");
    match std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Default game directory when no override is supplied: the process's own module directory.
pub fn default_game_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = module_dir_windows() {
            return p;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(windows)]
fn module_dir_windows() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> usize;
        fn GetModuleFileNameW(module: usize, filename: *mut u16, size: u32) -> u32;
    }
    const MAX_PATH_LONG: usize = 32768;
    let mut buf = vec![0u16; MAX_PATH_LONG];
    // SAFETY: both calls are standard Win32 identity queries with a valid null module handle (current image)
    // and a properly sized writable buffer.
    unsafe {
        let module = GetModuleHandleW(core::ptr::null());
        if module == 0 {
            return None;
        }
        let len = GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) as usize;
        if len == 0 || len >= buf.len() {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(&buf[..len]));
        path.parent().map(|p| p.to_path_buf())
    }
}

/// Bootstrap from the fake host / tests (synchronous; temp paths, optional gate skip).
pub fn initialize_for_host(opts: &BootOptions) -> BootResult {
    bootstrap(opts)
}

/// Loader-safe entry: start the bootstrap on our own worker thread and return immediately.
///
/// `SabseInitializeASI` is called by the ASI loader during `LoadLibrary` (loader lock), so it must not
/// perform file I/O, create/join other threads synchronously, or block. The returned handle is detached by
/// the loader path; tests may join it. (Audit MF2.)
pub fn spawn_bootstrap(opts: BootOptions) -> std::io::Result<std::thread::JoinHandle<BootResult>> {
    std::thread::Builder::new()
        .name("sabse-boot".to_string())
        .spawn(move || bootstrap(&opts))
}

/// Synchronous bootstrap used by the loader entry **only in tests/hosts** (kept for explicit clarity).
pub fn initialize_from_loader_blocking() -> i32 {
    bootstrap(&BootOptions::default()).step as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        crate::testutil::tmp_dir(tag)
    }

    #[test]
    fn bootstrap_without_game_uses_defaults_and_logs() {
        let _serial = crate::testutil::serial();
        let dir = temp_dir("basic");
        log::shutdown();
        let opts = BootOptions {
            game_dir: Some(dir.clone()),
            config_path: Some(dir.join("sabse.ini")),
            log_path: Some(dir.join("SABSE.log")),
            sentinel_path: Some(dir.join("SABSE.safe")),
            breadcrumb_path: Some(dir.join("breadcrumb.txt")),
            skip_build_gate: true,
            ..Default::default()
        };
        let r = bootstrap(&opts);
        assert_eq!(r.step, Step::Ok, "boot result: {r:?}");
        assert!(r.config.core.api_safe);
        assert!(!r.safe_mode.active);
        assert!(dir.join("SABSE.log").exists());
        assert!(dir.join("breadcrumb.txt").exists());
        let logtext = std::fs::read_to_string(dir.join("SABSE.log")).unwrap();
        assert!(logtext.contains("SABSE core"));
        assert!(logtext.contains("config"));
        shutdown_orderly(Some(&dir.join("breadcrumb.txt")));
        assert!(Breadcrumb::new(dir.join("breadcrumb.txt"), 1).previous_run_was_clean());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sentinel_forces_safe_mode() {
        let _serial = crate::testutil::serial();
        let dir = temp_dir("safe");
        log::shutdown();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SABSE.safe"), b"").unwrap();
        let opts = BootOptions {
            game_dir: Some(dir.clone()),
            config_path: Some(dir.join("sabse.ini")),
            log_path: Some(dir.join("SABSE.log")),
            sentinel_path: Some(dir.join("SABSE.safe")),
            breadcrumb_path: Some(dir.join("breadcrumb.txt")),
            skip_build_gate: true,
            ..Default::default()
        };
        let r = bootstrap(&opts);
        assert!(r.safe_mode.active);
        assert!(r.about.safe_mode);
        log::shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_file_is_loaded() {
        let _serial = crate::testutil::serial();
        let dir = temp_dir("cfg");
        log::shutdown();
        std::fs::create_dir_all(dir.join("SABSE")).unwrap();
        let cfg_dir = dir.join("SABSE");
        std::fs::write(
            cfg_dir.join("sabse.ini"),
            "[log]\nmax_mb = 4\n[core]\napi_safe = 0\n",
        )
        .unwrap();
        let opts = BootOptions {
            game_dir: Some(dir.clone()),
            config_path: Some(cfg_dir.join("sabse.ini")),
            log_path: Some(dir.join("SABSE.log")),
            sentinel_path: Some(cfg_dir.join("SABSE.safe")),
            breadcrumb_path: Some(cfg_dir.join("breadcrumb.txt")),
            skip_build_gate: true,
            ..Default::default()
        };
        let r = bootstrap(&opts);
        assert_eq!(r.step, Step::Ok);
        assert!(!r.config.core.api_safe);
        assert_eq!(r.config.log.max_mb, 4);
        log::shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawn_bootstrap_runs_on_worker_thread() {
        // Audit MF2 regression: the loader entry hands bootstrap to a worker thread and returns immediately.
        let _serial = crate::testutil::serial();
        let dir = temp_dir("spawn");
        log::shutdown();
        let opts = BootOptions {
            game_dir: Some(dir.clone()),
            config_path: Some(dir.join("sabse.ini")),
            log_path: Some(dir.join("SABSE.log")),
            sentinel_path: Some(dir.join("SABSE.safe")),
            breadcrumb_path: Some(dir.join("breadcrumb.txt")),
            skip_build_gate: true,
            ..Default::default()
        };
        let handle = spawn_bootstrap(opts).expect("spawn boot worker");
        let result = handle.join().expect("boot worker must not panic");
        assert_eq!(result.step, Step::Ok);
        assert!(dir.join("SABSE.log").exists());
        log::shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn crash_opt(dir: &Path) -> BootOptions {
        let cfg = dir.join("SABSE").join("sabse.ini");
        let _ = std::fs::create_dir_all(cfg.parent().unwrap());
        let _ = std::fs::write(&cfg, "[safety]\nauto_safe_after = 2\n");
        BootOptions {
            game_dir: Some(dir.to_path_buf()),
            config_path: Some(cfg),
            log_path: Some(dir.join("SABSE.log")),
            sentinel_path: Some(dir.join("SABSE").join("SABSE.safe")),
            breadcrumb_path: Some(dir.join("SABSE").join("breadcrumb.txt")),
            skip_build_gate: true,
            ..Default::default()
        }
    }

    #[test]
    fn auto_safe_mode_is_reachable_after_consecutive_crashes() {
        // Audit §5 risk: consecutive_dirty_runs was hardcoded to 0, so auto_safe_after > 1 was unreachable.
        let _serial = crate::testutil::serial();
        let dir = temp_dir("auto-safe");
        log::shutdown();
        let opts = crash_opt(&dir);

        // Run 1: no previous state -> normal; simulate a crash (no orderly shutdown).
        let r1 = bootstrap(&opts);
        assert_eq!(r1.step, Step::Ok);
        assert!(
            !r1.safe_mode.active,
            "first run must be normal: {:?}",
            r1.safe_mode
        );
        assert!(r1.breadcrumb_clean_before);

        // Run 2: one completed dirty run -> still below auto_safe_after=2.
        let r2 = bootstrap(&opts);
        assert_eq!(r2.step, Step::Ok);
        assert!(
            !r2.safe_mode.active,
            "one dirty run should not trigger safe mode: {:?}",
            r2.safe_mode
        );
        assert!(!r2.breadcrumb_clean_before);

        // Run 3: two completed dirty runs -> auto safe mode.
        let r3 = bootstrap(&opts);
        assert_eq!(r3.step, Step::Ok);
        assert!(
            r3.safe_mode.active,
            "two dirty runs must trigger auto safe mode: {:?}",
            r3.safe_mode
        );
        assert_eq!(
            r3.safe_mode.reason,
            crate::safe_mode::SafeModeReason::TooManyConsecutiveDirtyRuns
        );

        // A clean shutdown resets the counter; the next run is normal again.
        shutdown_orderly(Some(&dir.join("SABSE").join("breadcrumb.txt")));
        log::shutdown();
        let r4 = bootstrap(&opts);
        assert!(
            !r4.safe_mode.active,
            "clean shutdown must reset the dirty counter: {:?}",
            r4.safe_mode
        );
        assert!(r4.breadcrumb_clean_before);
        shutdown_orderly(Some(&dir.join("SABSE").join("breadcrumb.txt")));
        log::shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
