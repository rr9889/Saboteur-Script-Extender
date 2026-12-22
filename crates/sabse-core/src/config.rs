//! Strict configuration: `SABSE/sabse.ini`.
//!
//! Frozen contract: `sabse-research/external-prior-art/SABSE_PRODUCT_SPEC.md` §6.1–6.2.
//! - UTF-8 INI subset: `[section]`, `key=value`, `;`/`#` comments, trimmed, case-insensitive.
//! - Unknown section/key → ONE warning per key, not fatal.
//! - Bad value (type/range) → warning + default.
//! - Missing file → defaults are used and can be written with comments (`write_default`).
//! - Every effective value is logged on startup; hot-reload is explicit (`reload`) and reports a diff.
//!
//! This module is pure (string in → typed config + diagnostics). File IO is a thin wrapper.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

/// One diagnostic produced while parsing (never fails the parse; startup decides what to log).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diag {
    pub severity: Severity,
    pub key: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Warn,
    Info,
}

impl fmt::Display for Diag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}: {}", self.severity, self.key, self.message)
    }
}

/// A value that requires a restart when changed.
pub const RESTART_KEYS: &[&str] = &[
    "core.api_safe",
    "core.autorun",
    "core.allow_unknown_build",
    "core.force_build",
    "console.key",
    "safety.safe_mode",
    "hooks.detour_pump",
];

#[derive(Debug, Clone, PartialEq)]
pub struct CoreCfg {
    pub log_level: String,
    pub api_safe: bool,
    pub autorun: bool,
    pub allow_unknown_build: bool,
    pub force_build: String,
}

impl Default for CoreCfg {
    fn default() -> Self {
        Self {
            log_level: "info".into(),
            api_safe: true,
            autorun: false,
            allow_unknown_build: false,
            force_build: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleCfg {
    pub key: u32,
    pub history: u32,
    pub consume_cmd: bool,
    pub allow_absolute: bool,
    pub max_lines: u32,
}

impl Default for ConsoleCfg {
    fn default() -> Self {
        Self {
            key: 0x77,
            history: 200,
            consume_cmd: true,
            allow_absolute: false,
            max_lines: 500,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogCfg {
    pub level: String,
    pub max_mb: u32,
    pub keep: u32,
    pub console_mirror: bool,
}

impl Default for LogCfg {
    fn default() -> Self {
        Self {
            level: "info".into(),
            max_mb: 8,
            keep: 3,
            console_mirror: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SafetyCfg {
    pub error_budget_n: u32,
    pub error_budget_s: u32,
    pub breadcrumb_ticks: u32,
    pub auto_safe_after: u32,
    pub instruction_budget: u64,
    pub safe_mode: bool,
}

impl Default for SafetyCfg {
    fn default() -> Self {
        Self {
            error_budget_n: 3,
            error_budget_s: 10,
            breadcrumb_ticks: 30,
            auto_safe_after: 2,
            instruction_budget: 20_000_000,
            safe_mode: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HooksCfg {
    pub tick_event: bool,
    pub player_poll_ticks: u32,
    pub detour_pump: bool,
}

impl Default for HooksCfg {
    fn default() -> Self {
        Self {
            tick_event: true,
            player_poll_ticks: 30,
            detour_pump: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub core: CoreCfg,
    pub console: ConsoleCfg,
    pub log: LogCfg,
    pub safety: SafetyCfg,
    pub hooks: HooksCfg,
}

/// Result of parsing: typed config plus diagnostics (warn-once keys).
#[derive(Debug, Clone)]
pub struct Parsed {
    pub config: Config,
    pub diags: Vec<Diag>,
}

impl Parsed {
    pub fn warnings(&self) -> impl Iterator<Item = &Diag> {
        self.diags.iter().filter(|d| d.severity == Severity::Warn)
    }
}

fn warn(diags: &mut Vec<Diag>, key: &str, message: impl Into<String>) {
    // warn once per key
    if !diags.iter().any(|d| d.key == key) {
        diags.push(Diag {
            severity: Severity::Warn,
            key: key.to_string(),
            message: message.into(),
        });
    }
}

fn strip_comment(line: &str) -> &str {
    // Full-line comments and inline comments introduced by whitespace + ';' or '#'.
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if (c == b';' || c == b'#') && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return &line[..i];
        }
        i += 1;
    }
    line
}

/// Parse ini text into a typed config. Never panics; never returns Err.
pub fn parse(text: &str) -> Parsed {
    let mut cfg = Config::default();
    let mut diags = Vec::new();
    let mut section = String::new();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();

    for (lineno, raw) in text.lines().enumerate() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            if !line.ends_with(']') {
                warn(
                    &mut diags,
                    &format!("line{lineno}"),
                    "malformed section header; ignored",
                );
                continue;
            }
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            if !matches!(
                section.as_str(),
                "core" | "console" | "log" | "safety" | "hooks"
            ) {
                warn(
                    &mut diags,
                    &format!("section:{section}"),
                    "unknown section; its keys are ignored",
                );
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            warn(
                &mut diags,
                &format!("line{lineno}"),
                "line is not key=value; ignored",
            );
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let value = v.trim();
        if key.is_empty() {
            warn(&mut diags, &format!("line{lineno}"), "empty key; ignored");
            continue;
        }
        let full = format!("{section}.{key}");
        *seen.entry(full.clone()).or_insert(0) += 1;
        if seen[&full] > 1 {
            diags.push(Diag {
                severity: Severity::Info,
                key: full.clone(),
                message: "duplicate key; last value wins".into(),
            });
        }
        apply(&mut cfg, &mut diags, &section, &key, value);
    }
    Parsed { config: cfg, diags }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_u32(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok()
}

fn parse_vk(value: &str) -> Option<u32> {
    let v = value.trim();
    let parsed = if let Some(hex) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        v.parse::<u32>().ok()
    };
    parsed.filter(|k| (1..=0xFE).contains(k))
}

fn range_u32(value: &str, lo: u32, hi: u32) -> Option<u32> {
    parse_u32(value).filter(|n| (lo..=hi).contains(n))
}

fn apply(cfg: &mut Config, diags: &mut Vec<Diag>, section: &str, key: &str, value: &str) {
    // `log.level` is an alias of `core.log_level`; log.level wins when present (documented).
    match (section, key) {
        ("core", "log_level") => cfg.core.log_level = value.to_ascii_lowercase(),
        ("log", "level") => cfg.log.level = value.to_ascii_lowercase(),
        ("core", "api_safe") => match parse_bool(value) {
            Some(b) => cfg.core.api_safe = b,
            None => warn(
                diags,
                "core.api_safe",
                format!("bad boolean '{value}'; using default"),
            ),
        },
        ("core", "autorun") => match parse_bool(value) {
            Some(b) => cfg.core.autorun = b,
            None => warn(
                diags,
                "core.autorun",
                format!("bad boolean '{value}'; using default"),
            ),
        },
        ("core", "allow_unknown_build") => match parse_bool(value) {
            Some(b) => cfg.core.allow_unknown_build = b,
            None => warn(
                diags,
                "core.allow_unknown_build",
                format!("bad boolean '{value}'; using default"),
            ),
        },
        ("core", "force_build") => cfg.core.force_build = value.to_string(),
        ("console", "key") => match parse_vk(value) {
            Some(k) => cfg.console.key = k,
            None => warn(
                diags,
                "console.key",
                format!("bad VK code '{value}' (want 1..254 or 0xNN); using default"),
            ),
        },
        ("console", "history") => match range_u32(value, 0, 1000) {
            Some(n) => cfg.console.history = n,
            None => warn(
                diags,
                "console.history",
                format!("'{value}' out of range 0..1000; using default"),
            ),
        },
        ("console", "consume_cmd") => match parse_bool(value) {
            Some(b) => cfg.console.consume_cmd = b,
            None => warn(
                diags,
                "console.consume_cmd",
                format!("bad boolean '{value}'; using default"),
            ),
        },
        ("console", "allow_absolute") => match parse_bool(value) {
            Some(b) => cfg.console.allow_absolute = b,
            None => warn(
                diags,
                "console.allow_absolute",
                format!("bad boolean '{value}'; using default"),
            ),
        },
        ("console", "max_lines") => match range_u32(value, 100, 5000) {
            Some(n) => cfg.console.max_lines = n,
            None => warn(
                diags,
                "console.max_lines",
                format!("'{value}' out of range 100..5000; using default"),
            ),
        },
        ("log", "max_mb") => match range_u32(value, 1, 64) {
            Some(n) => cfg.log.max_mb = n,
            None => warn(
                diags,
                "log.max_mb",
                format!("'{value}' out of range 1..64; using default"),
            ),
        },
        ("log", "keep") => match range_u32(value, 0, 9) {
            Some(n) => cfg.log.keep = n,
            None => warn(
                diags,
                "log.keep",
                format!("'{value}' out of range 0..9; using default"),
            ),
        },
        ("log", "console_mirror") => match parse_bool(value) {
            Some(b) => cfg.log.console_mirror = b,
            None => warn(
                diags,
                "log.console_mirror",
                format!("bad boolean '{value}'; using default"),
            ),
        },
        ("safety", "error_budget_n") => match range_u32(value, 1, 100) {
            Some(n) => cfg.safety.error_budget_n = n,
            None => warn(
                diags,
                "safety.error_budget_n",
                format!("'{value}' out of range 1..100; using default"),
            ),
        },
        ("safety", "error_budget_s") => match range_u32(value, 1, 600) {
            Some(n) => cfg.safety.error_budget_s = n,
            None => warn(
                diags,
                "safety.error_budget_s",
                format!("'{value}' out of range 1..600; using default"),
            ),
        },
        ("safety", "breadcrumb_ticks") => match range_u32(value, 0, 600) {
            Some(n) => cfg.safety.breadcrumb_ticks = n,
            None => warn(
                diags,
                "safety.breadcrumb_ticks",
                format!("'{value}' out of range 0..600; using default"),
            ),
        },
        ("safety", "auto_safe_after") => match range_u32(value, 0, 10) {
            Some(n) => cfg.safety.auto_safe_after = n,
            None => warn(
                diags,
                "safety.auto_safe_after",
                format!("'{value}' out of range 0..10; using default"),
            ),
        },
        ("safety", "instruction_budget") => {
            let parsed = value.trim().parse::<u64>().ok();
            match parsed {
                Some(0) => cfg.safety.instruction_budget = 0,
                Some(n) if (1_000_000..=1_000_000_000).contains(&n) => {
                    cfg.safety.instruction_budget = n
                }
                _ => warn(
                    diags,
                    "safety.instruction_budget",
                    format!("'{value}' invalid (0 = off, else 1e6..1e9); using default"),
                ),
            }
        }
        ("safety", "safe_mode") => match parse_bool(value) {
            Some(b) => cfg.safety.safe_mode = b,
            None => warn(
                diags,
                "safety.safe_mode",
                format!("bad boolean '{value}'; using default"),
            ),
        },
        ("hooks", "tick_event") => match parse_bool(value) {
            Some(b) => cfg.hooks.tick_event = b,
            None => warn(
                diags,
                "hooks.tick_event",
                format!("bad boolean '{value}'; using default"),
            ),
        },
        ("hooks", "player_poll_ticks") => match range_u32(value, 1, 600) {
            Some(n) => cfg.hooks.player_poll_ticks = n,
            None => warn(
                diags,
                "hooks.player_poll_ticks",
                format!("'{value}' out of range 1..600; using default"),
            ),
        },
        ("hooks", "detour_pump") => match parse_bool(value) {
            Some(b) => cfg.hooks.detour_pump = b,
            None => warn(
                diags,
                "hooks.detour_pump",
                format!("bad boolean '{value}'; using default"),
            ),
        },
        _ => warn(diags, &format!("{section}.{key}"), "unknown key; ignored"),
    }
}

impl Config {
    /// Effective values as `(key, value)` pairs for the startup log (spec §6.1: log every value).
    pub fn effective_values(&self) -> Vec<(String, String)> {
        let mut v = vec![
            ("core.log_level".to_string(), self.core.log_level.clone()),
            ("core.api_safe".to_string(), b(self.core.api_safe)),
            ("core.autorun".to_string(), b(self.core.autorun)),
            (
                "core.allow_unknown_build".to_string(),
                b(self.core.allow_unknown_build),
            ),
            (
                "core.force_build".to_string(),
                self.core.force_build.clone(),
            ),
            (
                "console.key".to_string(),
                format!("0x{:02x}", self.console.key),
            ),
            (
                "console.history".to_string(),
                self.console.history.to_string(),
            ),
            (
                "console.consume_cmd".to_string(),
                b(self.console.consume_cmd),
            ),
            (
                "console.allow_absolute".to_string(),
                b(self.console.allow_absolute),
            ),
            (
                "console.max_lines".to_string(),
                self.console.max_lines.to_string(),
            ),
            ("log.level".to_string(), self.log.level.clone()),
            ("log.max_mb".to_string(), self.log.max_mb.to_string()),
            ("log.keep".to_string(), self.log.keep.to_string()),
            ("log.console_mirror".to_string(), b(self.log.console_mirror)),
            (
                "safety.error_budget_n".to_string(),
                self.safety.error_budget_n.to_string(),
            ),
            (
                "safety.error_budget_s".to_string(),
                self.safety.error_budget_s.to_string(),
            ),
            (
                "safety.breadcrumb_ticks".to_string(),
                self.safety.breadcrumb_ticks.to_string(),
            ),
            (
                "safety.auto_safe_after".to_string(),
                self.safety.auto_safe_after.to_string(),
            ),
            (
                "safety.instruction_budget".to_string(),
                self.safety.instruction_budget.to_string(),
            ),
            ("safety.safe_mode".to_string(), b(self.safety.safe_mode)),
            ("hooks.tick_event".to_string(), b(self.hooks.tick_event)),
            (
                "hooks.player_poll_ticks".to_string(),
                self.hooks.player_poll_ticks.to_string(),
            ),
            ("hooks.detour_pump".to_string(), b(self.hooks.detour_pump)),
        ];
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// Parse a file; missing file returns defaults with an Info diagnostic (spec: defaults on first run).
    pub fn load_or_default(path: &Path) -> Parsed {
        match std::fs::read_to_string(path) {
            Ok(text) => parse(&text),
            Err(e) => Parsed {
                config: Config::default(),
                diags: vec![Diag {
                    severity: Severity::Info,
                    key: path.display().to_string(),
                    message: format!("config not readable ({e}); using defaults"),
                }],
            },
        }
    }
}

fn b(v: bool) -> String {
    if v {
        "1".into()
    } else {
        "0".into()
    }
}

/// Apply a parsed config, returning a diff suitable for logging. Restart-required changes are marked.
#[derive(Debug, Clone, PartialEq)]
pub struct Diff {
    pub changed: Vec<(String, String, String)>,
    pub restart_required: Vec<String>,
}

pub fn diff(old: &Config, new: &Config) -> Diff {
    let mut changed = Vec::new();
    let mut restart = Vec::new();
    let om: BTreeMap<_, _> = old.effective_values().into_iter().collect();
    let nm: BTreeMap<_, _> = new.effective_values().into_iter().collect();
    for (k, newv) in &nm {
        if let Some(oldv) = om.get(k) {
            if oldv != newv {
                changed.push((k.clone(), oldv.clone(), newv.clone()));
                if RESTART_KEYS.contains(&k.as_str()) {
                    restart.push(k.clone());
                }
            }
        }
    }
    Diff {
        changed,
        restart_required: restart,
    }
}

/// Write a default `sabse.ini` with the documented keys and comments (first-run, spec §6.1).
pub fn default_ini_text() -> String {
    let c = Config::default();
    let mut s = String::new();
    s.push_str(
        "; SABSE configuration (generated on first run; edit, then run `sabse.cfg reload`)\n",
    );
    s.push_str(
        "; Keys are case-insensitive. Unknown keys/sections produce a warning, not a failure.\n\n",
    );
    s.push_str("[core]\n");
    s.push_str("log_level = info          ; trace..fatal\n");
    s.push_str("api_safe = 1              ; refuse mods newer than API 1\n");
    s.push_str("autorun = 0               ; run run/autorun.lua at startup\n");
    s.push_str("allow_unknown_build = 0   ; DEGRADED console-only on unknown build (unsafe)\n");
    s.push_str("force_build =             ; build id override\n\n");
    s.push_str("[console]\n");
    s.push_str("key = 0x77                ; virtual-key code (F8)\n");
    s.push_str("history = 200\n");
    s.push_str("consume_cmd = 1           ; rename run/sabse_cmd.lua after it runs\n");
    s.push_str("allow_absolute = 0\n");
    s.push_str("max_lines = 500\n\n");
    s.push_str("[log]\n");
    s.push_str(
        "level = info              ; alias of core.log_level (this one wins when present)\n",
    );
    s.push_str("max_mb = 8                ; 1..64 per file\n");
    s.push_str("keep = 3                  ; 0..9 rotated files\n");
    s.push_str("console_mirror = 1\n\n");
    s.push_str("[safety]\n");
    s.push_str("error_budget_n = 3        ; errors per window before a mod is disabled\n");
    s.push_str("error_budget_s = 10       ; window seconds\n");
    s.push_str("breadcrumb_ticks = 30     ; 0 = every call\n");
    s.push_str("auto_safe_after = 2       ; 0 = never auto-enter safe mode\n");
    s.push_str("instruction_budget = 20000000 ; 0 = off\n");
    s.push_str("safe_mode = 0             ; force safe mode\n\n");
    s.push_str("[hooks]\n");
    s.push_str("tick_event = 1\n");
    s.push_str("player_poll_ticks = 30\n");
    s.push_str("detour_pump = 1           ; 0 only for debugging\n");
    let _ = c; // keep defaults in one place; values above mirror the table in the product spec
    s
}

/// Derive the logger config from this configuration (path chosen by the caller).
impl Config {
    pub fn log_config(&self, path: std::path::PathBuf) -> crate::log::LogConfig {
        let level = crate::log::Level::from_str(&self.log.level)
            .or_else(|| crate::log::Level::from_str(&self.core.log_level))
            .unwrap_or(crate::log::Level::Info);
        crate::log::LogConfig {
            path,
            max_bytes: u64::from(self.log.max_mb) * 1024 * 1024,
            keep: self.log.keep,
            jsonl: false,
            min_level: level,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let c = Config::default();
        assert_eq!(c.console.key, 0x77);
        assert_eq!(c.log.max_mb, 8);
        assert_eq!(c.safety.error_budget_n, 3);
        assert_eq!(c.safety.instruction_budget, 20_000_000);
        assert!(c.hooks.detour_pump);
    }

    #[test]
    fn parse_all_keys_case_insensitive() {
        let text = r#"
; comment
[CORE]
LOG_LEVEL = debug
api_safe = 0
[Console]
Key = F8
history = 100
[log]
MAX_MB = 16
keep = 9
[safety]
error_budget_n = 5
instruction_budget = 0
[hooks]
detour_pump = false
"#;
        let p = parse(text);
        assert_eq!(p.config.core.log_level, "debug");
        assert!(!p.config.core.api_safe);
        // "F8" is not a valid numeric VK -> warning + default
        assert_eq!(p.config.console.key, 0x77);
        assert!(p.warnings().any(|d| d.key == "console.key"));
        assert_eq!(p.config.log.max_mb, 16);
        assert_eq!(p.config.log.keep, 9);
        assert_eq!(p.config.safety.error_budget_n, 5);
        assert_eq!(p.config.safety.instruction_budget, 0);
        assert!(!p.config.hooks.detour_pump);
    }

    #[test]
    fn bad_ranges_fall_back_to_defaults_with_warning() {
        let p = parse("[log]\nmax_mb = 0\nkeep = 99\n[safety]\nerror_budget_s = 9999\n");
        assert_eq!(p.config.log.max_mb, 8);
        assert_eq!(p.config.log.keep, 3);
        assert_eq!(p.config.safety.error_budget_s, 10);
        assert_eq!(p.warnings().count(), 3);
    }

    #[test]
    fn unknown_key_and_section_warn_once() {
        let p = parse("[wat]\nfoo = 1\n[core]\nunknown = 2\nunknown = 3\n");
        assert_eq!(p.warnings().filter(|d| d.key == "core.unknown").count(), 1);
        assert!(p.warnings().any(|d| d.key == "wat.foo"));
    }

    #[test]
    fn inline_comments_and_dup_keys() {
        let p = parse("[core]\nforce_build = abc ; trailing\nforce_build = def\n");
        assert_eq!(p.config.core.force_build, "def");
        assert!(p
            .diags
            .iter()
            .any(|d| d.severity == Severity::Info && d.key == "core.force_build"));
    }

    #[test]
    fn vk_hex_and_decimal() {
        assert_eq!(parse("[console]\nkey = 0x78\n").config.console.key, 0x78);
        assert_eq!(parse("[console]\nkey = 120\n").config.console.key, 120);
        assert_eq!(parse("[console]\nkey = 300\n").config.console.key, 0x77);
    }

    #[test]
    fn log_level_alias_wins() {
        let p = parse("[core]\nlog_level = warn\n[log]\nlevel = trace\n");
        assert_eq!(
            p.config
                .effective_values()
                .iter()
                .find(|(k, _)| k == "log.level")
                .unwrap()
                .1,
            "trace"
        );
        assert_eq!(p.config.core.log_level, "warn");
    }

    #[test]
    fn diff_marks_restart_keys() {
        let a = Config::default();
        let p = parse("[console]\nkey = 0x78\n[log]\nmax_mb = 4\n");
        let d = diff(&a, &p.config);
        assert!(d.changed.iter().any(|(k, _, _)| k == "console.key"));
        assert!(d.changed.iter().any(|(k, _, _)| k == "log.max_mb"));
        assert_eq!(d.restart_required, vec!["console.key".to_string()]);
    }

    #[test]
    fn default_ini_roundtrips_to_defaults() {
        let text = default_ini_text();
        let p = parse(&text);
        assert_eq!(
            p.config,
            Config::default(),
            "generated ini must parse back to defaults; diags: {:?}",
            p.diags
        );
    }

    #[test]
    fn every_effective_value_logged_shape() {
        let vals = Config::default().effective_values();
        assert_eq!(vals.len(), 23);
        assert!(
            vals.windows(2).all(|w| w[0].0 <= w[1].0),
            "sorted for deterministic logging"
        );
    }
}
