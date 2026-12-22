//! Test-only filesystem helpers. Tests must write inside the Cargo target tree (the only path that is
//! reliably writable in this harness), never into system temp (which can be sandbox-restricted).

use std::path::PathBuf;

/// A unique, writable directory under `<target>/test-tmp/`.
pub fn tmp_dir(tag: &str) -> PathBuf {
    let base = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sabse-test-tmp");
    let dir = base.join(format!(
        "{tag}-{}-{}",
        std::process::id(),
        crate::log::now_ms()
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// A unique file path under [`tmp_dir`]'s parent root.
pub fn tmp_file(tag: &str, name: &str) -> PathBuf {
    let dir = tmp_dir(tag);
    dir.join(name)
}

/// Serialize tests that touch process-global state (the logger singleton) — Rust runs unit tests in
/// parallel threads by default, and the logger is deliberately process-global.
pub fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    match LOCK.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}
