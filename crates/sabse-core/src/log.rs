//! Async bounded logger with rotation, JSONL mode, detach line and binary fingerprint.
//!
//! Contract (frozen: `sabse-research/external-prior-art/SABSE_PRODUCT_SPEC.md` §5, §6):
//! - one line per event: `timestamp.millis [T<tid>] LEVEL module: message` (stable, grep-able);
//! - bounded queue: a slow disk must never stall the game thread — overflow is **counted and dropped**;
//! - rotation by size (`max_mb`) with `keep` files; never grows without bound;
//! - optional JSONL mode for machine consumers;
//! - an orderly `shutdown()` writes a detach line and joins the writer;
//! - log path is chosen by the caller (`<game>\SABSE\` primary, `%LOCALAPPDATA%\SABSE\` fallback).
//!
//! M0 scope: everything above is implemented and tested offline. No Win32 file APIs are used (std only);
//! the only platform call is `GetCurrentThreadId` for the tid field.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

/// Log severity, ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Trace = 0,
    Debug = 1,
    Info = 2,
    Warn = 3,
    Error = 4,
    Fatal = 5,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Trace => "TRACE",
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
            Level::Fatal => "FATAL",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Level> {
        match s.trim().to_ascii_lowercase().as_str() {
            "trace" => Some(Level::Trace),
            "debug" => Some(Level::Debug),
            "info" => Some(Level::Info),
            "warn" | "warning" => Some(Level::Warn),
            "error" => Some(Level::Error),
            "fatal" => Some(Level::Fatal),
            _ => None,
        }
    }
}

/// Logger configuration (validated by the config layer; defaults here are safe).
#[derive(Debug, Clone)]
pub struct LogConfig {
    pub path: PathBuf,
    pub max_bytes: u64,
    pub keep: u32,
    pub jsonl: bool,
    pub min_level: Level,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            path: default_log_path(),
            max_bytes: 8 * 1024 * 1024,
            keep: 3,
            jsonl: false,
            min_level: Level::Info,
        }
    }
}

/// Default path: `%LOCALAPPDATA%\SABSE\SABSE.log`, falling back to the current directory.
pub fn default_log_path() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let mut p = PathBuf::from(local);
        p.push("SABSE");
        p.push("SABSE.log");
        p
    } else {
        PathBuf::from("SABSE.log")
    }
}

/// Number of lines dropped because the bounded queue was full (diagnostic).
pub static DROPPED_LINES: AtomicU64 = AtomicU64::new(0);

enum Msg {
    Line(String),
    Flush(SyncSender<()>),
    Shutdown(SyncSender<()>),
}

struct Logger {
    tx: SyncSender<Msg>,
    join: Option<JoinHandle<()>>,
    path: PathBuf,
    min_level: Level,
    jsonl: bool,
}

static LOGGER: OnceLock<Mutex<Option<Logger>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<Logger>> {
    LOGGER.get_or_init(|| Mutex::new(None))
}

/// Loader-lock-safe early hook: deliberately does nothing. Real initialization happens from the boot
/// worker thread, never under the loader lock.
pub fn init_early() {}

/// Install the global logger. Idempotent: a second call returns the existing path without error.
/// Creates the parent directory. Fails closed (returns Err) if the file cannot be opened, so the caller
/// can decide to run without logging rather than abort the game.
pub fn init(cfg: LogConfig) -> Result<PathBuf, String> {
    let mut guard = slot()
        .lock()
        .map_err(|_| "logger mutex poisoned".to_string())?;
    if let Some(existing) = guard.as_ref() {
        return Ok(existing.path.clone());
    }
    if let Some(parent) = cfg.path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create log dir {}: {e}", parent.display()))?;
        }
    }
    // Open before spawning so misconfiguration is reported synchronously.
    let file =
        open_log_file(&cfg.path).map_err(|e| format!("open log {}: {e}", cfg.path.display()))?;
    let (tx, rx) = sync_channel::<Msg>(4096);
    let path = cfg.path.clone();
    let max_bytes = cfg.max_bytes.max(1024);
    let keep = cfg.keep.min(64);
    let jsonl = cfg.jsonl;
    let join = thread::Builder::new()
        .name("sabse-log".to_string())
        .spawn(move || writer_loop(rx, file, path, max_bytes, keep, jsonl))
        .map_err(|e| format!("spawn log writer: {e}"))?;
    *guard = Some(Logger {
        tx,
        join: Some(join),
        path: cfg.path,
        min_level: cfg.min_level,
        jsonl,
    });
    Ok(guard.as_ref().unwrap().path.clone())
}

fn open_log_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

/// True if a logger is installed.
pub fn is_initialized() -> bool {
    slot().lock().map(|g| g.is_some()).unwrap_or(false)
}

/// Path of the active log file, if any.
pub fn current_log_path() -> Option<PathBuf> {
    slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|l| l.path.clone()))
}

/// Write one formatted line. Returns false if the logger is absent, filtered, or the bounded queue is full.
pub fn log(level: Level, module: &str, message: &str) -> bool {
    let Ok(mut guard) = slot().lock() else {
        return false;
    };
    let Some(logger) = guard.as_mut() else {
        return false;
    };
    if level < logger.min_level {
        return false;
    }
    let ts = now_ms();
    let tid = current_thread_id();
    let line = if logger.jsonl {
        format_json(ts, tid, level, module, message)
    } else {
        format_line(ts, tid, level, module, message)
    };
    match logger.tx.try_send(Msg::Line(line)) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) => {
            DROPPED_LINES.fetch_add(1, Ordering::Relaxed);
            false
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}

pub fn trace(module: &str, message: &str) -> bool {
    log(Level::Trace, module, message)
}
pub fn debug(module: &str, message: &str) -> bool {
    log(Level::Debug, module, message)
}
pub fn info(module: &str, message: &str) -> bool {
    log(Level::Info, module, message)
}
pub fn warn(module: &str, message: &str) -> bool {
    log(Level::Warn, module, message)
}
pub fn error(module: &str, message: &str) -> bool {
    log(Level::Error, module, message)
}
pub fn fatal(module: &str, message: &str) -> bool {
    log(Level::Fatal, module, message)
}

/// Flush the queue synchronously (used before risky operations and by tests).
pub fn flush_blocking() {
    let (tx, rx) = sync_channel::<()>(1);
    let sent = {
        let Ok(guard) = slot().lock() else { return };
        match guard.as_ref() {
            Some(l) => l.tx.try_send(Msg::Flush(tx)).is_ok(),
            None => false,
        }
    };
    if sent {
        let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
    }
}

/// Write the detach line, stop the writer thread and drop the logger. Idempotent.
pub fn shutdown() {
    let logger = {
        let Ok(mut guard) = slot().lock() else { return };
        guard.take()
    };
    if let Some(mut logger) = logger {
        let (tx, rx) = sync_channel::<()>(1);
        let _ = logger.tx.try_send(Msg::Shutdown(tx));
        let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
        if let Some(join) = logger.join.take() {
            let _ = join.join();
        }
    }
}

/// Loader-lock-safe shutdown: signal the writer to write the detach line and exit, **without waiting or
/// joining**. Used from `DllMain(DLL_PROCESS_DETACH)` where blocking is unsafe (audit MF2). If the process
/// is killed immediately after, the detach line may be missing — acceptable and visible in the log.
pub fn shutdown_async() {
    let logger = {
        let Ok(mut guard) = slot().lock() else { return };
        guard.take()
    };
    if let Some(mut logger) = logger {
        let (tx, rx) = sync_channel::<()>(1);
        drop(rx); // nobody waits: the writer's final ack send is ignored
        let _ = logger.tx.try_send(Msg::Shutdown(tx));
        // Do not join the writer: it exits after flushing the detach line.
        drop(logger.join.take());
    }
}

/// Pure formatting (deterministic; golden-tested).
pub fn format_line(ts_ms: i64, tid: u32, level: Level, module: &str, message: &str) -> String {
    let (secs, millis) = split_ts(ts_ms);
    format!(
        "{secs}.{millis:03} [T{tid}] {:<5} {module}: {message}",
        level.as_str()
    )
}

/// JSONL formatting (deterministic; golden-tested). `message` and `module` are escaped.
pub fn format_json(ts_ms: i64, tid: u32, level: Level, module: &str, message: &str) -> String {
    format!(
        "{{\"ts\":{ts_ms},\"tid\":{tid},\"lvl\":\"{}\",\"mod\":\"{}\",\"msg\":\"{}\"}}",
        level.as_str(),
        escape_json(module),
        escape_json(message)
    )
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn split_ts(ts_ms: i64) -> (i64, i64) {
    let secs = ts_ms.div_euclid(1000);
    let millis = ts_ms.rem_euclid(1000);
    (secs, millis)
}

pub fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(_) => 0,
    }
}

fn writer_loop(
    rx: Receiver<Msg>,
    mut file: File,
    path: PathBuf,
    max_bytes: u64,
    keep: u32,
    jsonl: bool,
) {
    let mut written: u64 = file.metadata().map(|m| m.len()).unwrap_or(0);
    loop {
        match rx.recv() {
            Ok(Msg::Line(line)) => {
                let mut line = line;
                if !line.ends_with('\n') {
                    line.push('\n');
                }
                let bytes = line.as_bytes();
                if written + bytes.len() as u64 > max_bytes {
                    let _ = file.flush();
                    rotate(&path, keep);
                    if let Ok(f) = open_log_file(&path) {
                        file = f;
                        written = 0;
                    }
                }
                if file.write_all(bytes).is_ok() {
                    written += bytes.len() as u64;
                }
            }
            Ok(Msg::Flush(ack)) => {
                let _ = file.flush();
                let _ = ack.send(());
            }
            Ok(Msg::Shutdown(ack)) => {
                let detach = if jsonl {
                    format_json(
                        now_ms(),
                        current_thread_id(),
                        Level::Info,
                        "core",
                        "=== SABSE detach (process exit) ===",
                    )
                } else {
                    format_line(
                        now_ms(),
                        current_thread_id(),
                        Level::Info,
                        "core",
                        "=== SABSE detach (process exit) ===",
                    )
                };
                let mut detach = detach;
                if !detach.ends_with('\n') {
                    detach.push('\n');
                }
                let _ = file.write_all(detach.as_bytes());
                let _ = file.flush();
                let _ = ack.send(());
                break;
            }
            Err(_) => break,
        }
    }
}

/// Rename `path` -> `path.1` -> `path.2` ... keeping at most `keep` rotated files.
fn rotate(path: &Path, keep: u32) {
    if keep == 0 {
        let _ = std::fs::remove_file(path);
        return;
    }
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    for idx in (1..=keep).rev() {
        let src = if idx == 1 {
            path.to_path_buf()
        } else {
            dir.join(format!("{name}.{}", idx - 1))
        };
        let dst = dir.join(format!("{name}.{idx}"));
        let _ = std::fs::rename(&src, &dst);
    }
}

// --- FNV-1a 64: build fingerprint (same family as the prior project's `build fnv64`) -----------------

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Fingerprint a file's bytes (e.g. the installed `SABSE.asi`, for session/build correlation).
pub fn file_fingerprint(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    Some(fnv1a64(&bytes))
}

// --- Platform tid -----------------------------------------------------------------------------------

#[cfg(windows)]
pub fn current_thread_id() -> u32 {
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    // SAFETY: GetCurrentThreadId is a side-effect-free kernel32 function that always succeeds.
    unsafe { GetCurrentThreadId() }
}

#[cfg(not(windows))]
pub fn current_thread_id() -> u32 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::thread::current().id().hash(&mut h);
    (h.finish() & 0xffff_ffff) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        crate::testutil::tmp_file(tag, "test.log")
    }

    #[test]
    fn level_parse_and_order() {
        assert_eq!(Level::from_str("WARN"), Some(Level::Warn));
        assert_eq!(Level::from_str(" warning "), Some(Level::Warn));
        assert_eq!(Level::from_str("nope"), None);
        assert!(Level::Info < Level::Warn);
    }

    #[test]
    fn golden_line_format() {
        let line = format_line(
            1_700_000_000_123,
            4242,
            Level::Warn,
            "config",
            "unknown key: foo",
        );
        assert_eq!(
            line,
            "1700000000.123 [T4242] WARN  config: unknown key: foo"
        );
    }

    #[test]
    fn golden_json_format_escaping() {
        let json = format_json(1, 2, Level::Info, "a\"b", "line1\nline2\t\\");
        assert_eq!(
            json,
            r#"{"ts":1,"tid":2,"lvl":"INFO","mod":"a\"b","msg":"line1\nline2\t\\"}"#
        );
    }

    #[test]
    fn fnv1a64_known_vector() {
        assert_eq!(fnv1a64(b"hello"), 0xa430_d846_80aa_bd0b);
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn file_fingerprint_roundtrip() {
        let path = temp_path("fp");
        std::fs::write(&path, b"hello").unwrap();
        assert_eq!(file_fingerprint(&path), Some(fnv1a64(b"hello")));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn writer_writes_and_flushes() {
        let _serial = crate::testutil::serial();
        let path = temp_path("write");
        let _ = std::fs::remove_file(&path);
        shutdown();
        init(LogConfig {
            path: path.clone(),
            max_bytes: 1 << 20,
            keep: 2,
            jsonl: false,
            min_level: Level::Trace,
        })
        .unwrap();
        assert!(info("boot", "hello logger"));
        flush_blocking();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(text.contains("hello logger"), "log text: {text}");
        assert!(text.contains("INFO"));
        shutdown();
        let text2 = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(text2.contains("SABSE detach"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn jsonl_mode_produces_json_lines() {
        let _serial = crate::testutil::serial();
        let path = temp_path("jsonl");
        let _ = std::fs::remove_file(&path);
        shutdown();
        init(LogConfig {
            path: path.clone(),
            max_bytes: 1 << 20,
            keep: 1,
            jsonl: true,
            min_level: Level::Trace,
        })
        .unwrap();
        assert!(warn("mod:test", "quoted \"value\""));
        flush_blocking();
        shutdown();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let first = text.lines().next().unwrap_or_default();
        assert!(
            first.starts_with('{') && first.contains("\"lvl\":\"WARN\""),
            "first: {first}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rotation_keeps_bounded_files() {
        let _serial = crate::testutil::serial();
        let path = temp_path("rot");
        let _ = std::fs::remove_file(&path);
        for i in 0..5 {
            let _ = std::fs::remove_file(format!("{}.{i}", path.display()));
        }
        shutdown();
        init(LogConfig {
            path: path.clone(),
            max_bytes: 1024,
            keep: 2,
            jsonl: false,
            min_level: Level::Trace,
        })
        .unwrap();
        for i in 0..200 {
            assert!(log(
                Level::Info,
                "rot",
                &format!("line {i} padding padding padding")
            ));
        }
        flush_blocking();
        shutdown();
        assert!(path.exists(), "current log exists");
        assert!(
            PathBuf::from(format!("{}.1", path.display())).exists(),
            "one rotated file"
        );
        for suffix in ["", ".1", ".2", ".3"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn async_shutdown_is_nonblocking_and_writes_detach() {
        // Audit MF2 regression: the loader-lock detach path must not wait/join.
        let _serial = crate::testutil::serial();
        let path = temp_path("async-detach");
        let _ = std::fs::remove_file(&path);
        shutdown();
        init(LogConfig {
            path: path.clone(),
            max_bytes: 1 << 20,
            keep: 1,
            jsonl: false,
            min_level: Level::Trace,
        })
        .unwrap();
        assert!(info("boot", "before async detach"));
        flush_blocking();
        let t0 = std::time::Instant::now();
        shutdown_async();
        let elapsed = t0.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "shutdown_async blocked for {elapsed:?}"
        );
        // The writer thread should still flush the detach line shortly after.
        let mut found = false;
        for _ in 0..100 {
            if std::fs::read_to_string(&path)
                .map(|s| s.contains("SABSE detach"))
                .unwrap_or(false)
            {
                found = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(found, "detach line missing after async shutdown");
        let _ = std::fs::remove_file(&path);
    }
}
