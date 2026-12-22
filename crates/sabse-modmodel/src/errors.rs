//! Stable SABSE error-code register (product spec Appendix A), with the message templates and the
//! `SABSE mod '<dir>' rejected: <CODE> <message>` formatting rule (§2.5).
//!
//! The codes are **stable**: they appear in logs, console output and support requests. Modules in this
//! crate raise the codes they can decide purely (manifest parse/validation, load order, console
//! registry); the remaining codes are defined here so core code shares one register and tests can
//! assert message stability.

/// One stable SABSE error code from the frozen product spec Appendix A.
///
/// Not every code is raised by this crate: E020 (entry init), E034/E035 (per-mod config), E040
/// (install-manifest verification) are raised by later core modules. They are still defined here so
/// the register is single-sourced and message text is frozen with the spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(clippy::upper_case_acronyms)] // names are the frozen E0xx identifiers
pub enum ErrorCode {
    /// manifest missing / not a file / too large / not UTF-8 (spec §2.5).
    E000,
    /// invalid name (spec §2.2).
    E001,
    /// invalid displayName (spec §2.2).
    E002,
    /// invalid version (spec §2.2).
    E003,
    /// invalid author (spec §2.2).
    E004,
    /// apiVersion too new (spec §2.2).
    E005,
    /// apiVersion too old (spec §2.2).
    E006,
    /// invalid gameBuilds (unknown id, or "any" combined) (spec §2.2).
    E007,
    /// priority out of range (spec §2.2).
    E008,
    /// dependency entry malformed (spec §2.2).
    E009,
    /// dependency missing / version unsatisfied (spec §3.7).
    E010,
    /// declared conflict (spec §3.7).
    E011,
    /// invalid/nonexistent entry path (spec §2.6).
    E012,
    /// invalid load mode (spec §2.2).
    E013,
    /// invalid settings schema (spec §2.2).
    E014,
    /// manifest did not return exactly one table (spec §2.5).
    E015,
    /// dependency on self (spec §2.5).
    E016,
    /// duplicate mod name (spec §2.5).
    E017,
    /// unsafe runtime path (spec §2.6).
    E018,
    /// dependency cycle (spec §3.2).
    E019,
    /// entry did not return a table / init exceeded budget (spec §3.4).
    E020,
    /// command/event name already registered (spec §3.4).
    E021,
    /// unknown mod (spec §4.3).
    E030,
    /// mod blocked (dependency/gate/conflict) (spec §4.3).
    E031,
    /// mod lock (re-enable limit) (spec §3.6).
    E032,
    /// mod not active (spec §4.3).
    E033,
    /// unknown mod/key in `/cfg` (spec §6.3).
    E034,
    /// config value type/range invalid (spec §6.3).
    E035,
    /// bad log level (spec §4.3).
    E036,
    /// install-manifest verification mismatch (spec §8.4).
    E040,
}

impl ErrorCode {
    /// Every code in ascending order, for coverage tests and docs.
    pub const ALL: [ErrorCode; 30] = [
        ErrorCode::E000,
        ErrorCode::E001,
        ErrorCode::E002,
        ErrorCode::E003,
        ErrorCode::E004,
        ErrorCode::E005,
        ErrorCode::E006,
        ErrorCode::E007,
        ErrorCode::E008,
        ErrorCode::E009,
        ErrorCode::E010,
        ErrorCode::E011,
        ErrorCode::E012,
        ErrorCode::E013,
        ErrorCode::E014,
        ErrorCode::E015,
        ErrorCode::E016,
        ErrorCode::E017,
        ErrorCode::E018,
        ErrorCode::E019,
        ErrorCode::E020,
        ErrorCode::E021,
        ErrorCode::E030,
        ErrorCode::E031,
        ErrorCode::E032,
        ErrorCode::E033,
        ErrorCode::E034,
        ErrorCode::E035,
        ErrorCode::E036,
        ErrorCode::E040,
    ];

    /// The stable code token, e.g. `"E010"`.
    pub const fn code(self) -> &'static str {
        match self {
            ErrorCode::E000 => "E000",
            ErrorCode::E001 => "E001",
            ErrorCode::E002 => "E002",
            ErrorCode::E003 => "E003",
            ErrorCode::E004 => "E004",
            ErrorCode::E005 => "E005",
            ErrorCode::E006 => "E006",
            ErrorCode::E007 => "E007",
            ErrorCode::E008 => "E008",
            ErrorCode::E009 => "E009",
            ErrorCode::E010 => "E010",
            ErrorCode::E011 => "E011",
            ErrorCode::E012 => "E012",
            ErrorCode::E013 => "E013",
            ErrorCode::E014 => "E014",
            ErrorCode::E015 => "E015",
            ErrorCode::E016 => "E016",
            ErrorCode::E017 => "E017",
            ErrorCode::E018 => "E018",
            ErrorCode::E019 => "E019",
            ErrorCode::E020 => "E020",
            ErrorCode::E021 => "E021",
            ErrorCode::E030 => "E030",
            ErrorCode::E031 => "E031",
            ErrorCode::E032 => "E032",
            ErrorCode::E033 => "E033",
            ErrorCode::E034 => "E034",
            ErrorCode::E035 => "E035",
            ErrorCode::E036 => "E036",
            ErrorCode::E040 => "E040",
        }
    }

    /// Frozen one-line meaning, copied from the product spec Appendix A (stable for logs/docs).
    pub const fn summary(self) -> &'static str {
        match self {
            ErrorCode::E000 => "manifest missing / not a file / too large / not UTF-8",
            ErrorCode::E001 => "invalid name",
            ErrorCode::E002 => "invalid displayName",
            ErrorCode::E003 => "invalid version",
            ErrorCode::E004 => "invalid author",
            ErrorCode::E005 => "apiVersion too new",
            ErrorCode::E006 => "apiVersion too old",
            ErrorCode::E007 => "invalid gameBuilds (unknown id, or \"any\" combined)",
            ErrorCode::E008 => "priority out of range",
            ErrorCode::E009 => "dependency entry malformed",
            ErrorCode::E010 => "dependency missing / version unsatisfied",
            ErrorCode::E011 => "declared conflict",
            ErrorCode::E012 => "invalid/nonexistent entry path",
            ErrorCode::E013 => "invalid load mode",
            ErrorCode::E014 => "invalid settings schema",
            ErrorCode::E015 => "manifest did not return exactly one table",
            ErrorCode::E016 => "dependency on self",
            ErrorCode::E017 => "duplicate mod name",
            ErrorCode::E018 => "unsafe runtime path",
            ErrorCode::E019 => "dependency cycle",
            ErrorCode::E020 => "entry did not return a table / init exceeded budget",
            ErrorCode::E021 => "command/event name already registered",
            ErrorCode::E030 => "unknown mod",
            ErrorCode::E031 => "mod blocked (dependency/gate/conflict)",
            ErrorCode::E032 => "mod lock (re-enable limit)",
            ErrorCode::E033 => "mod not active",
            ErrorCode::E034 => "unknown mod/key in /cfg",
            ErrorCode::E035 => "config value type/range invalid",
            ErrorCode::E036 => "bad log level",
            ErrorCode::E040 => "install-manifest verification mismatch",
        }
    }

    /// Parse a code token (used by tests and diagnostics round-trips).
    pub fn from_code(code: &str) -> Option<ErrorCode> {
        ErrorCode::ALL.iter().copied().find(|c| c.code() == code)
    }
}

impl core::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.code())
    }
}

/// A coded, attributable problem: the only error shape this crate returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Stable code.
    pub code: ErrorCode,
    /// Human-readable detail appended after the code. Always ASCII-safe for log lines.
    pub message: String,
}

impl Diagnostic {
    /// Construct a diagnostic.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Diagnostic {
            code,
            message: message.into(),
        }
    }

    /// The exact product-spec §2.5 rejection line:
    /// `SABSE mod '<dir>' rejected: <CODE> <message>`.
    pub fn rejection(&self, mod_dir: &str) -> String {
        rejection_message(mod_dir, self.code, &self.message)
    }
}

/// Format the frozen rejection line (`SABSE mod '<dir>' rejected: <CODE> <message>`, spec §2.5).
pub fn rejection_message(mod_dir: &str, code: ErrorCode, message: &str) -> String {
    format!(
        "SABSE mod '{}' rejected: {} {}",
        sanitize_for_line(mod_dir),
        code.code(),
        message
    )
}

/// Escape a string for a single-line log message: `\n`, `\r`, `\t` become visible escapes and
/// control characters are dropped. Used by manifest/load-order diagnostics.
pub fn sanitize_for_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_has_a_unique_token_and_summary() {
        let mut seen = std::collections::BTreeSet::new();
        for code in ErrorCode::ALL {
            assert!(seen.insert(code.code()), "duplicate token {}", code.code());
            assert!(!code.summary().is_empty());
            assert_eq!(ErrorCode::from_code(code.code()), Some(code));
        }
        assert_eq!(seen.len(), 30);
        assert_eq!(ErrorCode::ALL.len(), 30);
    }

    #[test]
    fn rejection_line_matches_spec_example() {
        let diag = Diagnostic::new(
            ErrorCode::E010,
            "dependency 'hud_widget' >=1.0.0 not satisfied (found 0.9.2)",
        );
        assert_eq!(
            diag.rejection("mission_timer"),
            "SABSE mod 'mission_timer' rejected: E010 dependency 'hud_widget' >=1.0.0 not satisfied (found 0.9.2)"
        );
    }

    #[test]
    fn sanitizer_keeps_lines_single_line() {
        assert_eq!(sanitize_for_line("a\nb\tc\u{1}"), "a\\nb\\tc");
        assert_eq!(sanitize_for_line("plain ascii"), "plain ascii");
    }

    #[test]
    fn from_code_rejects_garbage() {
        assert_eq!(ErrorCode::from_code("E041"), None);
        assert_eq!(ErrorCode::from_code("e010"), None);
        assert_eq!(ErrorCode::from_code(""), None);
    }
}
