//! Stable log-line formatting, safe-mode state machine and the `sabse.about()` report
//! (product spec §5.1–§5.6).
//!
//! Exact line shape (spec §5.2):
//!
//! ```text
//! YYYY-MM-DD HH:MM:SS.mmm [LEVEL] [component] message
//! ```
//!
//! `LEVEL` is one of `TRACE DEBUG INFO WARN ERROR FATAL`, upper-case and padded to 5 characters
//! (left-aligned, e.g. `[INFO ]`); `component` is one of
//! `core gate vm console mods cfg hook safety iohook`. Mod messages additionally start with
//! `[mod:<name>]`. Lines are single-line (newlines escaped) and capped at 8 KiB.
//!
//! Time is **injected** by the caller (no clocks here); the model only formats.

use crate::errors::{sanitize_for_line, Diagnostic, ErrorCode};

/// Maximum log line size in bytes (spec §5.2: 8 KiB).
pub const MAX_LOG_LINE_BYTES: usize = 8 * 1024;

/// Marker appended when a message is truncated (spec §5.2).
pub const TRUNCATION_MARKER: &str = "…(truncated)";

/// Session header first line (spec §5.3).
pub const SESSION_HEADER: &str = "=== SABSE session ===";

/// Core-log prefix used in message text for SABSE-owned messages.
pub const SABSE_PREFIX: &str = "[sabse]";

/// Console log prefix (spec §4.4/§5.2).
pub const CONSOLE_PREFIX: &str = "[console]";

/// Default `[safety] auto_safe_after` (spec §5.5).
pub const DEFAULT_AUTO_SAFE_AFTER: u32 = 2;

/// Log severity, ordered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    /// Verbose tracing.
    Trace,
    /// Debug diagnostics.
    Debug,
    /// Normal information (session header, lifecycle).
    Info,
    /// Recoverable problem.
    Warn,
    /// Mod/feature error.
    Error,
    /// Cannot continue.
    Fatal,
}

impl LogLevel {
    /// Every level, ascending.
    pub const ALL: [LogLevel; 6] = [
        LogLevel::Trace,
        LogLevel::Debug,
        LogLevel::Info,
        LogLevel::Warn,
        LogLevel::Error,
        LogLevel::Fatal,
    ];

    /// 5-character upper-case token (`TRACE`, `DEBUG`, `INFO`, `WARN`, `ERROR`, `FATAL`).
    pub const fn as_str(self) -> &'static str {
        match self {
            LogLevel::Trace => "TRACE",
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
            LogLevel::Fatal => "FATAL",
        }
    }

    /// Parse a case-insensitive level name (used by `/log`; E036 is raised by the console module).
    pub fn parse(text: &str) -> Option<LogLevel> {
        match text.to_ascii_lowercase().as_str() {
            "trace" => Some(LogLevel::Trace),
            "debug" => Some(LogLevel::Debug),
            "info" => Some(LogLevel::Info),
            "warn" | "warning" => Some(LogLevel::Warn),
            "error" => Some(LogLevel::Error),
            "fatal" => Some(LogLevel::Fatal),
            _ => None,
        }
    }

    /// The bracketed, padded level field: `[INFO ]`.
    pub fn bracketed(self) -> String {
        format!("[{:<5}]", self.as_str())
    }
}

/// Log component (spec §5.2: `core gate vm console mods cfg hook safety iohook`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogComponent {
    /// Boot/core plumbing.
    Core,
    /// Build identity/signature gate.
    Gate,
    /// VM/`lua_State` management.
    Vm,
    /// Console/REPL.
    Console,
    /// Mod manager.
    Mods,
    /// Configuration.
    Cfg,
    /// Hook layer.
    Hook,
    /// Safety/error budget/safe mode.
    Safety,
    /// I/O hooks (file redirection etc.).
    Iohook,
}

impl LogComponent {
    /// Every component.
    pub const ALL: [LogComponent; 9] = [
        LogComponent::Core,
        LogComponent::Gate,
        LogComponent::Vm,
        LogComponent::Console,
        LogComponent::Mods,
        LogComponent::Cfg,
        LogComponent::Hook,
        LogComponent::Safety,
        LogComponent::Iohook,
    ];

    /// Lower-case token.
    pub const fn as_str(self) -> &'static str {
        match self {
            LogComponent::Core => "core",
            LogComponent::Gate => "gate",
            LogComponent::Vm => "vm",
            LogComponent::Console => "console",
            LogComponent::Mods => "mods",
            LogComponent::Cfg => "cfg",
            LogComponent::Hook => "hook",
            LogComponent::Safety => "safety",
            LogComponent::Iohook => "iohook",
        }
    }

    /// Parse a component token.
    pub fn parse(text: &str) -> Option<LogComponent> {
        LogComponent::ALL
            .into_iter()
            .find(|component| component.as_str() == text)
    }
}

/// Injected wall-clock timestamp for one log line (local time, millisecond precision).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogTimestamp {
    /// Four-digit year (e.g. 2026).
    pub year: u16,
    /// Month 1–12.
    pub month: u8,
    /// Day 1–31.
    pub day: u8,
    /// Hour 0–23.
    pub hour: u8,
    /// Minute 0–59.
    pub minute: u8,
    /// Second 0–59.
    pub second: u8,
    /// Milliseconds 0–999 (always rendered with 3 digits).
    pub millisecond: u16,
}

impl LogTimestamp {
    /// Construct a timestamp (callers pass already-normalised values; formatting pads fields).
    pub const fn new(
        year: u16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
        millisecond: u16,
    ) -> Self {
        LogTimestamp {
            year,
            month,
            day,
            hour,
            minute,
            second,
            millisecond,
        }
    }

    /// `YYYY-MM-DD HH:MM:SS.mmm` (local time; spec §5.2).
    pub fn format(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            self.year, self.month, self.day, self.hour, self.minute, self.second, self.millisecond
        )
    }
}

/// One log line: timestamp + level + component + message.
#[derive(Clone, Copy, Debug)]
pub struct LogLine<'a> {
    /// Injected timestamp.
    pub timestamp: LogTimestamp,
    /// Severity.
    pub level: LogLevel,
    /// Component.
    pub component: LogComponent,
    /// Message (may contain newlines; escaped on format).
    pub message: &'a str,
}

impl<'a> LogLine<'a> {
    /// Construct a line.
    pub const fn new(
        timestamp: LogTimestamp,
        level: LogLevel,
        component: LogComponent,
        message: &'a str,
    ) -> Self {
        LogLine {
            timestamp,
            level,
            component,
            message,
        }
    }

    /// Render the exact §5.2 line (escaped, capped at [`MAX_LOG_LINE_BYTES`]).
    pub fn format(&self) -> String {
        let prefix = format!(
            "{} {} [{}] ",
            self.timestamp.format(),
            self.level.bracketed(),
            self.component.as_str()
        );
        let escaped = sanitize_for_line(self.message);
        let available = MAX_LOG_LINE_BYTES.saturating_sub(prefix.len());
        let message = truncate_with_marker(&escaped, available);
        let mut line = String::with_capacity(prefix.len() + message.len());
        line.push_str(&prefix);
        line.push_str(&message);
        line
    }
}

/// Truncate `text` to at most `max_bytes` bytes (on a char boundary) and append
/// [`TRUNCATION_MARKER`] when truncated, keeping the total within `max_bytes`.
fn truncate_with_marker(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    if max_bytes <= TRUNCATION_MARKER.len() {
        return TRUNCATION_MARKER.chars().take(max_bytes).collect();
    }
    let budget = max_bytes - TRUNCATION_MARKER.len();
    let mut end = budget;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(max_bytes);
    out.push_str(&text[..end]);
    out.push_str(TRUNCATION_MARKER);
    out
}

/// `[mod:<name>]` message prefix (spec §5.2).
pub fn mod_message_prefix(name: &str) -> String {
    format!("[mod:{}]", sanitize_for_line(name))
}

/// Prefix a message with `[mod:<name>]`.
pub fn mod_line(name: &str, message: &str) -> String {
    format!("{} {}", mod_message_prefix(name), message)
}

/// Format the session-header `mods:` line (spec §5.3):
/// `mods: N validated, N active, N blocked, N rejected; order <a,b,c>`.
pub fn session_mods_line(
    validated: usize,
    active: usize,
    blocked: usize,
    rejected: usize,
    order: &[&str],
) -> String {
    let order = if order.is_empty() {
        "(none)".to_string()
    } else {
        order.join(",")
    };
    format!(
        "mods: {validated} validated, {active} active, {blocked} blocked, {rejected} rejected; order {order}"
    )
}

/// Build tier from the build gate (spec §5.3/§5.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuildTier {
    /// All catalogued signatures match.
    Supported,
    /// Core usable, engine features limited.
    Degraded,
    /// Engine features refused (SDK/log only).
    Refused,
}

impl BuildTier {
    /// Upper-case token.
    pub const fn as_str(self) -> &'static str {
        match self {
            BuildTier::Supported => "SUPPORTED",
            BuildTier::Degraded => "DEGRADED",
            BuildTier::Refused => "REFUSED",
        }
    }
}

/// Why safe mode is active (renderable in `/about` and the console status line).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SafeModeReason {
    /// The previous session did not detach cleanly and the crash count reached the threshold.
    UncleanSession {
        /// Consecutive unclean sessions observed.
        crash_count: u32,
    },
    /// The user/session created `state/safe_mode.flag`.
    FlagFile,
    /// `[safety] safe_mode=1` in the config.
    Config,
    /// `-sabse-safe` on the game command line.
    CommandLine,
}

impl SafeModeReason {
    /// Human-readable reason (`unclean session #2` etc., spec §5.5).
    pub fn text(&self) -> String {
        match self {
            SafeModeReason::UncleanSession { crash_count } => {
                format!("unclean session #{crash_count}")
            }
            SafeModeReason::FlagFile => "safe_mode.flag present".to_string(),
            SafeModeReason::Config => "[safety] safe_mode=1".to_string(),
            SafeModeReason::CommandLine => "-sabse-safe on the command line".to_string(),
        }
    }
}

/// Safe-mode decision for one start-up (spec §5.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafeModeDecision {
    /// True when mods and autorun must be skipped this run.
    pub safe_mode: bool,
    /// Reason when safe mode is active.
    pub reason: Option<SafeModeReason>,
    /// Crash counter value to persist after this decision.
    pub crash_count: u32,
    /// Warning to log/print when not entering safe mode after an unclean session.
    pub warning: Option<String>,
}

/// `[safety]` config relevant to safe mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SafeModeConfig {
    /// Consecutive unclean sessions that trigger automatic safe mode (`[safety] auto_safe_after`,
    /// default 2; clamped to `>= 1`).
    pub auto_safe_after: u32,
}

impl Default for SafeModeConfig {
    fn default() -> Self {
        SafeModeConfig {
            auto_safe_after: DEFAULT_AUTO_SAFE_AFTER,
        }
    }
}

impl SafeModeConfig {
    /// Construct with a clamp (`auto_safe_after >= 1`).
    pub const fn new(auto_safe_after: u32) -> Self {
        SafeModeConfig {
            auto_safe_after: if auto_safe_after == 0 {
                1
            } else {
                auto_safe_after
            },
        }
    }
}

/// Evaluate the safe-mode state machine at start-up (spec §5.5).
///
/// - An explicit external request (`state/safe_mode.flag`, `[safety] safe_mode=1`, `-sabse-safe`)
///   wins and enters safe mode immediately.
/// - Otherwise an unclean previous session increments the crash counter; at `>= auto_safe_after`
///   the run enters safe mode and the counter is reported for the flag/reset policy; below the
///   threshold the run is normal with a warning.
/// - A clean previous detach resets the counter and is normal.
pub fn evaluate_start(
    previous_unclean: bool,
    crash_count_before: u32,
    external_request: Option<SafeModeReason>,
    config: SafeModeConfig,
) -> SafeModeDecision {
    if let Some(reason) = external_request {
        return SafeModeDecision {
            safe_mode: true,
            reason: Some(reason),
            crash_count: crash_count_before,
            warning: None,
        };
    }
    if !previous_unclean {
        return SafeModeDecision {
            safe_mode: false,
            reason: None,
            crash_count: 0,
            warning: None,
        };
    }
    let crash_count = crash_count_before.saturating_add(1);
    if crash_count >= config.auto_safe_after {
        SafeModeDecision {
            safe_mode: true,
            reason: Some(SafeModeReason::UncleanSession { crash_count }),
            crash_count,
            warning: None,
        }
    } else {
        SafeModeDecision {
            safe_mode: false,
            reason: None,
            crash_count,
            warning: Some(format!(
                "previous session ended unexpectedly (unclean session #{crash_count}); \
                 safe mode starts automatically after {} — use /safe on to enable it now",
                config.auto_safe_after
            )),
        }
    }
}

/// Crash-count value after a clean detach (spec §5.5: `NORMAL after clean detach: crash_count = 0`).
pub const fn crash_count_after_clean_detach() -> u32 {
    0
}

/// `sabse.about()` / `/about` data (spec §5.6: stable order, paste-ready).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AboutReport {
    /// Core version.
    pub core_version: String,
    /// Core API version.
    pub api_version: u32,
    /// Build id from the gate.
    pub build_id: String,
    /// Build tier.
    pub tier: BuildTier,
    /// Catalogue version.
    pub catalog_version: u32,
    /// Game exe path.
    pub exe_path: String,
    /// Exe file version.
    pub exe_file_version: String,
    /// Exe SHA-256.
    pub exe_sha256: String,
    /// PE timestamp.
    pub pe_timestamp: String,
    /// PE SizeOfImage.
    pub pe_size_of_image: String,
    /// PE entry point.
    pub pe_entry: String,
    /// Large-address-aware flag.
    pub laa: bool,
    /// SecuROM/`.secu` marker flag.
    pub secu: bool,
    /// Loader string (`Ultimate ASI Loader 9.7.4` / `none`).
    pub loader: String,
    /// Number of loaded ASI plugins.
    pub asi_plugins: usize,
    /// Whether `sab_asi.asi` is present.
    pub sab_asi_present: bool,
    /// `lua_State` pointer as hex.
    pub lua_pointer: String,
    /// Lua state string (`ok` / `pending` / `unavailable`).
    pub lua_state: String,
    /// Resolved Lua function count.
    pub lua_functions_resolved: u32,
    /// Needed Lua function count.
    pub lua_functions_needed: u32,
    /// Active mods.
    pub mods_active: usize,
    /// Total mods.
    pub mods_total: usize,
    /// Blocked mods.
    pub mods_blocked: usize,
    /// Rejected mods.
    pub mods_rejected: usize,
    /// Disabled mods.
    pub mods_disabled: usize,
    /// Config path.
    pub config_path: String,
    /// Log path.
    pub log_path: String,
    /// Safe-mode flag.
    pub safe_mode: bool,
    /// Crash count.
    pub crash_count: u32,
    /// Process id.
    pub pid: u32,
    /// Uptime in seconds.
    pub uptime_s: u64,
    /// Frame counter.
    pub frame: u64,
    /// Instruction-budget mechanism state.
    pub budget_on: bool,
}

impl AboutReport {
    /// Render the seven stable §5.6 lines (newline-terminated).
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "SABSE {} (api {}) — build {} [{}] catalog {}\n",
            self.core_version,
            self.api_version,
            self.build_id,
            self.tier.as_str(),
            self.catalog_version
        ));
        out.push_str(&format!(
            "exe      {} | {} | sha256 {} | pe {} {} {} laa={} secu={}\n",
            self.exe_path,
            self.exe_file_version,
            self.exe_sha256,
            self.pe_timestamp,
            self.pe_size_of_image,
            self.pe_entry,
            u8::from(self.laa),
            u8::from(self.secu)
        ));
        out.push_str(&format!(
            "loader   {} | asi {} | known: sab_asi.asi={}\n",
            self.loader,
            self.asi_plugins,
            if self.sab_asi_present {
                "present"
            } else {
                "absent"
            }
        ));
        out.push_str(&format!(
            "lua      L={} | state={} | fns {}/{} resolved\n",
            self.lua_pointer,
            self.lua_state,
            self.lua_functions_resolved,
            self.lua_functions_needed
        ));
        out.push_str(&format!(
            "mods     {}/{} active | blocked {} | rejected {} | disabled {}\n",
            self.mods_active,
            self.mods_total,
            self.mods_blocked,
            self.mods_rejected,
            self.mods_disabled
        ));
        out.push_str(&format!(
            "config   {} | log {} | safe-mode {} | crash-count {}\n",
            self.config_path,
            self.log_path,
            u8::from(self.safe_mode),
            self.crash_count
        ));
        out.push_str(&format!(
            "runtime  pid {} | x86 | uptime {} | frame {} | budget {}\n",
            self.pid,
            self.uptime_s,
            self.frame,
            if self.budget_on { "on" } else { "off" }
        ));
        out
    }
}

/// Crash breadcrumb written immediately before a mod/console call (spec §5.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrashBreadcrumb {
    /// ISO-8601 local timestamp (caller-formatted).
    pub timestamp: String,
    /// Session id.
    pub session: String,
    /// Mod name or `None` for console.
    pub module: Option<String>,
    /// Phase (`event:tick`, `command`, `entry`, ...).
    pub phase: String,
    /// Event name.
    pub event: Option<String>,
    /// Last console command.
    pub last_command: Option<String>,
    /// Order index.
    pub order_index: Option<usize>,
    /// Frame counter.
    pub frame: u64,
    /// `lua_gettop` before the call.
    pub lua_top_before: u32,
    /// Instruction budget remaining.
    pub budget_left: u32,
}

impl CrashBreadcrumb {
    /// Render the fixed small JSON schema (spec §5.4; manual escaping, no serde).
    pub fn to_json(&self) -> String {
        fn opt(value: Option<&str>) -> String {
            match value {
                Some(text) => format!("\"{}\"", json_escape(text)),
                None => "null".to_string(),
            }
        }
        format!(
            "{{\"ts\":\"{}\",\"session\":\"{}\",\"mod\":{},\"phase\":\"{}\",\"event\":{},\"last_command\":{},\"order_index\":{},\"frame\":{},\"lua_top_before\":{},\"budget_left\":{}}}",
            json_escape(&self.timestamp),
            json_escape(&self.session),
            opt(self.module.as_deref()),
            json_escape(&self.phase),
            opt(self.event.as_deref()),
            opt(self.last_command.as_deref()),
            match self.order_index {
                Some(index) => index.to_string(),
                None => "null".to_string(),
            },
            self.frame,
            self.lua_top_before,
            self.budget_left
        )
    }
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Convenience: an E040 verification-mismatch diagnostic line builder (spec §8.4).
pub fn verify_mismatch(file: &str) -> Diagnostic {
    Diagnostic::new(
        ErrorCode::E040,
        format!("install-manifest mismatch: {}", sanitize_for_line(file)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts() -> LogTimestamp {
        LogTimestamp::new(2026, 11, 10, 2, 41, 28, 123)
    }

    #[test]
    fn line_format_is_exact_and_padded() {
        let line = LogLine::new(ts(), LogLevel::Info, LogComponent::Core, "session start");
        assert_eq!(
            line.format(),
            "2026-11-10 02:41:28.123 [INFO ] [core] session start"
        );
        let warn = LogLine::new(ts(), LogLevel::Warn, LogComponent::Mods, "x");
        assert_eq!(warn.format(), "2026-11-10 02:41:28.123 [WARN ] [mods] x");
        let err = LogLine::new(ts(), LogLevel::Error, LogComponent::Safety, "x");
        assert_eq!(err.format(), "2026-11-10 02:41:28.123 [ERROR] [safety] x");
    }

    #[test]
    fn newlines_are_escaped() {
        let line = LogLine::new(ts(), LogLevel::Info, LogComponent::Console, "a\nb\tc");
        let text = line.format();
        assert!(!text.contains('\n'));
        assert!(text.ends_with("a\\nb\\tc"));
    }

    #[test]
    fn overlong_lines_are_truncated_with_marker() {
        let message = "x".repeat(MAX_LOG_LINE_BYTES * 2);
        let line = LogLine::new(ts(), LogLevel::Info, LogComponent::Core, &message);
        let text = line.format();
        assert!(text.len() <= MAX_LOG_LINE_BYTES, "len={}", text.len());
        assert!(text.ends_with(TRUNCATION_MARKER));
    }

    #[test]
    fn level_and_component_tokens_are_stable() {
        for level in LogLevel::ALL {
            // `as_str()` is the unpadded upper-case token; the bracketed field is padded to 5 chars.
            assert!(level.as_str().len() >= 4 && level.as_str().len() <= 5);
            assert_eq!(level.bracketed().len(), 7);
            assert_eq!(
                LogLevel::parse(&level.as_str().to_ascii_lowercase()),
                Some(level)
            );
        }
        for component in LogComponent::ALL {
            assert_eq!(LogComponent::parse(component.as_str()), Some(component));
        }
        assert_eq!(LogLevel::parse("warning"), Some(LogLevel::Warn));
        assert_eq!(LogLevel::parse("nope"), None);
    }

    #[test]
    fn mod_prefix_and_session_line() {
        assert_eq!(mod_message_prefix("hello"), "[mod:hello]");
        assert_eq!(mod_line("hello", "ready"), "[mod:hello] ready");
        assert_eq!(
            session_mods_line(3, 2, 1, 0, &["a", "b"]),
            "mods: 3 validated, 2 active, 1 blocked, 0 rejected; order a,b"
        );
    }

    #[test]
    fn safe_mode_state_machine() {
        let config = SafeModeConfig::default();
        let clean = evaluate_start(false, 7, None, config);
        assert!(!clean.safe_mode);
        assert_eq!(clean.crash_count, 0);

        let first_crash = evaluate_start(true, 0, None, config);
        assert!(!first_crash.safe_mode);
        assert_eq!(first_crash.crash_count, 1);
        assert!(first_crash.warning.is_some());

        let second_crash = evaluate_start(true, 1, None, config);
        assert!(second_crash.safe_mode);
        assert_eq!(
            second_crash.reason,
            Some(SafeModeReason::UncleanSession { crash_count: 2 })
        );
        assert_eq!(
            second_crash.reason.as_ref().unwrap().text(),
            "unclean session #2"
        );

        let flagged = evaluate_start(false, 0, Some(SafeModeReason::FlagFile), config);
        assert!(flagged.safe_mode);
        assert_eq!(flagged.reason, Some(SafeModeReason::FlagFile));
        assert_eq!(crash_count_after_clean_detach(), 0);
        assert_eq!(SafeModeConfig::new(0).auto_safe_after, 1);
    }

    #[test]
    fn about_report_has_stable_seven_lines() {
        let report = AboutReport {
            core_version: "0.1.0-m0".into(),
            api_version: 1,
            build_id: "7c722494".into(),
            tier: BuildTier::Supported,
            catalog_version: 1,
            exe_path: "C:/Saboteur/The Saboteur/Saboteur.exe".into(),
            exe_file_version: "1.0.0.1".into(),
            exe_sha256: "7c72…".into(),
            pe_timestamp: "0x4b22c67e".into(),
            pe_size_of_image: "0x123ca40".into(),
            pe_entry: "0x6f96e7".into(),
            laa: false,
            secu: true,
            loader: "Ultimate ASI Loader 9.7.4".into(),
            asi_plugins: 2,
            sab_asi_present: true,
            lua_pointer: "0x0a6b16e0".into(),
            lua_state: "ok".into(),
            lua_functions_resolved: 898,
            lua_functions_needed: 898,
            mods_active: 2,
            mods_total: 3,
            mods_blocked: 1,
            mods_rejected: 0,
            mods_disabled: 0,
            config_path: "SABSE/sabse.ini".into(),
            log_path: "SABSE/logs/sabse.log".into(),
            safe_mode: false,
            crash_count: 0,
            pid: 1234,
            uptime_s: 42,
            frame: 777,
            budget_on: true,
        };
        let text = report.render();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 7);
        assert_eq!(
            lines[0],
            "SABSE 0.1.0-m0 (api 1) — build 7c722494 [SUPPORTED] catalog 1"
        );
        assert!(lines[1].starts_with("exe      C:/Saboteur"));
        assert!(lines[2].contains("known: sab_asi.asi=present"));
        assert_eq!(
            lines[3],
            "lua      L=0x0a6b16e0 | state=ok | fns 898/898 resolved"
        );
        assert_eq!(
            lines[4],
            "mods     2/3 active | blocked 1 | rejected 0 | disabled 0"
        );
        assert_eq!(
            lines[5],
            "config   SABSE/sabse.ini | log SABSE/logs/sabse.log | safe-mode 0 | crash-count 0"
        );
        assert_eq!(
            lines[6],
            "runtime  pid 1234 | x86 | uptime 42 | frame 777 | budget on"
        );
    }

    #[test]
    fn breadcrumb_json_is_valid_escaping() {
        let crumb = CrashBreadcrumb {
            timestamp: "2026-11-10T02:41:28.123-05:00".into(),
            session: "abc".into(),
            module: Some("mission_timer".into()),
            phase: "event:tick".into(),
            event: Some("tick".into()),
            last_command: Some("sabse.list()".into()),
            order_index: Some(7),
            frame: 12_345,
            lua_top_before: 3,
            budget_left: 19_980_000,
        };
        let json = crumb.to_json();
        assert!(json.starts_with('{') && json.ends_with('}'));
        assert!(json.contains("\"mod\":\"mission_timer\""));
        assert!(json.contains("\"order_index\":7"));
        assert!(json.contains("\"frame\":12345"));
        assert!(!json.contains('\n'));
        let none = CrashBreadcrumb {
            module: None,
            event: None,
            last_command: None,
            order_index: None,
            ..crumb
        };
        let json = none.to_json();
        assert!(json.contains("\"mod\":null"));
        assert!(json.contains("\"order_index\":null"));
    }
}
