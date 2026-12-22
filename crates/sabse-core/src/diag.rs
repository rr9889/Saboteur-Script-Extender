//! Diagnostics: crash breadcrumb and the `about` report.
//!
//! Frozen contract: product spec §5 (logging/diagnostics) and §6.1 (`safety.breadcrumb_ticks`).
//! The breadcrumb is a small file written *before* risky operations and on every `N` ticks; if the next
//! start finds no clean-shutdown marker, the previous run crashed and SABSE can offer safe mode.
//!
//! File format is deliberately trivial (one record per line):
//!   `<epoch_ms> <phase> <detail>`           — normal record
//!   `<epoch_ms> CLEAN-SHUTDOWN <detail>`    — written by the orderly shutdown path
//!
//! M0: pure file logic + tests; the core calls it from boot/shutdown once wired.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Maximum size the breadcrumb may grow to before it is truncated (keeps the write cheap).
pub const MAX_BREADCRUMB_BYTES: u64 = 8 * 1024;

/// Clean-shutdown marker token.
pub const CLEAN_SHUTDOWN: &str = "CLEAN-SHUTDOWN";

#[derive(Debug, Clone)]
pub struct Breadcrumb {
    path: PathBuf,
    ticks_between: u32,
    tick: u32,
}

impl Breadcrumb {
    pub fn new(path: PathBuf, ticks_between: u32) -> Self {
        Self {
            path,
            ticks_between: ticks_between.max(1),
            tick: 0,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Record a phase transition (always written; used before risky operations).
    pub fn phase(&mut self, phase: &str, detail: &str) {
        self.append(&format!("{phase} {detail}"));
    }

    /// Record a tick (rate-limited by `breadcrumb_ticks`; 0 means every call is rate 1).
    pub fn tick(&mut self, phase: &str, detail: &str) {
        self.tick = self.tick.wrapping_add(1);
        if self.tick.is_multiple_of(self.ticks_between) {
            self.append(&format!("{phase} {detail}"));
        }
    }

    /// Write the clean-shutdown marker (call only from orderly shutdown).
    pub fn clean_shutdown(&mut self, detail: &str) {
        self.append(&format!("{CLEAN_SHUTDOWN} {detail}"));
    }

    /// True if the last record in the file is a clean-shutdown marker (or the file is absent = first run).
    pub fn previous_run_was_clean(&self) -> bool {
        match std::fs::read_to_string(&self.path) {
            Err(_) => true, // first run: nothing to recover
            Ok(text) => match text.lines().last() {
                None => true,
                Some(last) => last.contains(CLEAN_SHUTDOWN),
            },
        }
    }

    /// The most recent non-empty record, if any (for the crash report / logs).
    pub fn last_record(&self) -> Option<String> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        text.lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map(|s| s.to_string())
    }

    fn append(&mut self, payload: &str) {
        let ts = crate::log::now_ms();
        self.append_raw(&format!("{ts} {payload}"));
    }

    fn append_raw(&mut self, line: &str) {
        use std::io::Write as _;
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        // Truncate if oversized (crash diagnostics only need the tail of the story).
        if std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0) > MAX_BREADCRUMB_BYTES {
            let keep = std::fs::read_to_string(&self.path)
                .unwrap_or_default()
                .lines()
                .rev()
                .take(64)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            let _ = std::fs::write(&self.path, format!("{keep}\n"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = f.write_all(format!("{line}\n").as_bytes());
        }
    }
}

/// The `sabse.about` payload (frozen fields, product spec §5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct About {
    pub core_version: String,
    pub core_sha256: String,
    pub game_build_sha256: String,
    pub build_tier: String,
    pub api_version: u32,
    pub game_dir: String,
    pub log_path: String,
    pub loaded_mods: Vec<String>,
    pub disabled_mods: Vec<String>,
    pub safe_mode: bool,
    pub os: String,
    pub arch: String,
}

impl About {
    /// Render a human-readable, log-safe block (one `key: value` per line).
    pub fn render(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "SABSE about");
        let _ = writeln!(s, "  core_version:  {}", self.core_version);
        let _ = writeln!(s, "  core_sha256:   {}", self.core_sha256);
        let _ = writeln!(s, "  game_build:    {}", self.game_build_sha256);
        let _ = writeln!(s, "  build_tier:    {}", self.build_tier);
        let _ = writeln!(s, "  api_version:   {}", self.api_version);
        let _ = writeln!(s, "  safe_mode:     {}", self.safe_mode);
        let _ = writeln!(s, "  game_dir:      {}", self.game_dir);
        let _ = writeln!(s, "  log_path:      {}", self.log_path);
        let _ = writeln!(s, "  os:            {} ({})", self.os, self.arch);
        let _ = writeln!(s, "  mods_loaded:   {}", self.loaded_mods.join(", "));
        let _ = writeln!(s, "  mods_disabled: {}", self.disabled_mods.join(", "));
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(tag: &str) -> PathBuf {
        crate::testutil::tmp_file(tag, "breadcrumb.txt")
    }

    #[test]
    fn missing_file_means_clean() {
        let p = temp_file("missing");
        let b = Breadcrumb::new(p.clone(), 30);
        assert!(b.previous_run_was_clean());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn crash_then_clean_markers() {
        let p = temp_file("markers");
        {
            let mut b = Breadcrumb::new(p.clone(), 1);
            b.phase("boot", "start");
            b.phase("hooks", "install");
        }
        // No clean shutdown marker => previous run dirty.
        let b = Breadcrumb::new(p.clone(), 1);
        assert!(!b.previous_run_was_clean());
        let last = b.last_record().unwrap();
        assert!(last.contains("hooks install"), "last: {last}");
        {
            let mut b = Breadcrumb::new(p.clone(), 1);
            b.clean_shutdown("exit");
        }
        assert!(Breadcrumb::new(p.clone(), 1).previous_run_was_clean());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn tick_rate_limiting() {
        let p = temp_file("ticks");
        let mut b = Breadcrumb::new(p.clone(), 30);
        for _ in 0..29 {
            b.tick("tick", "frame");
        }
        // no write yet
        assert!(!p.exists() || std::fs::read_to_string(&p).unwrap().is_empty());
        b.tick("tick", "frame");
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text.lines().count(), 1);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn about_render_contains_fields() {
        let a = About {
            core_version: "0.1.0-m0".into(),
            core_sha256: "abc".into(),
            game_build_sha256: "7c72".into(),
            build_tier: "Supported".into(),
            api_version: 1,
            game_dir: r"C:\Saboteur\The Saboteur".into(),
            log_path: r"C:\Users\x\AppData\Local\SABSE\SABSE.log".into(),
            loaded_mods: vec!["a".into(), "b".into()],
            disabled_mods: vec!["c".into()],
            safe_mode: true,
            os: "windows".into(),
            arch: "x86".into(),
        };
        let text = a.render();
        assert!(text.contains("core_version:  0.1.0-m0"));
        assert!(text.contains("mods_loaded:   a, b"));
        assert!(text.contains("mods_disabled: c"));
        assert!(text.contains("safe_mode:     true"));
    }
}
