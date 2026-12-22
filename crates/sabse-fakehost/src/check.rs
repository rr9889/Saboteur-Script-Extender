//! Tiny PASS/FAIL check collector shared by the `selftest` command and the integration tests.
//!
//! The output format is intentionally machine-readable: each check prints one line, and the command
//! finishes with `PASS <n>` / `FAIL <n>` summary lines (exit code 0 only when `FAIL 0`).

#![forbid(unsafe_code)]

/// One named check with a human-readable detail (details are printed for failures and for checks
/// whose value is itself useful evidence, e.g. an observed `tostring(1/0)` string).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

/// Ordered collection of [`Check`]s.
#[derive(Debug, Default, Clone)]
pub struct CheckList {
    checks: Vec<Check>,
}

impl CheckList {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a passing check.
    pub fn pass(&mut self, name: impl Into<String>, detail: impl Into<String>) {
        self.checks.push(Check {
            name: name.into(),
            ok: true,
            detail: detail.into(),
        });
    }

    /// Record a failing check.
    pub fn fail(&mut self, name: impl Into<String>, detail: impl Into<String>) {
        self.checks.push(Check {
            name: name.into(),
            ok: false,
            detail: detail.into(),
        });
    }

    /// Record `ok` with the same detail either way.
    pub fn check(&mut self, ok: bool, name: impl Into<String>, detail: impl Into<String>) {
        let name = name.into();
        let detail = detail.into();
        self.checks.push(Check { name, ok, detail });
    }

    /// Record equality of two values; the detail shows both sides (debug-formatted).
    pub fn check_eq<T: PartialEq + std::fmt::Debug>(
        &mut self,
        name: impl Into<String>,
        got: T,
        want: T,
    ) {
        let ok = got == want;
        self.check(ok, name, format!("got {got:?}, want {want:?}"));
    }

    /// Merge another list into this one (e.g. per-section check lists in `selftest`).
    pub fn append(&mut self, mut other: CheckList) {
        self.checks.append(&mut other.checks);
    }

    pub fn checks(&self) -> &[Check] {
        &self.checks
    }

    pub fn total(&self) -> usize {
        self.checks.len()
    }

    pub fn passed(&self) -> usize {
        self.checks.iter().filter(|check| check.ok).count()
    }

    pub fn failed(&self) -> usize {
        self.checks.iter().filter(|check| !check.ok).count()
    }

    pub fn is_ok(&self) -> bool {
        self.failed() == 0
    }

    pub fn failures(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|check| !check.ok)
    }

    /// Full human-readable report: one `[ok]`/`[FAIL]` line per check, then the summary lines.
    ///
    /// The final two lines are exactly `PASS <n>` and `FAIL <n>` (the machine-readable contract).
    pub fn report(&self) -> String {
        let mut out = String::new();
        for check in &self.checks {
            if check.ok {
                out.push_str(&format!("[ok]   {} — {}\n", check.name, check.detail));
            } else {
                out.push_str(&format!("[FAIL] {} — {}\n", check.name, check.detail));
            }
        }
        out.push_str(&format!("PASS {}\nFAIL {}\n", self.passed(), self.failed()));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_and_counts() {
        let mut c = CheckList::new();
        c.pass("a", "fine");
        c.check_eq("b", 1, 2);
        assert_eq!(c.total(), 2);
        assert_eq!(c.passed(), 1);
        assert_eq!(c.failed(), 1);
        assert!(!c.is_ok());
        let report = c.report();
        assert!(report.contains("[ok]   a — fine"), "{report}");
        assert!(report.contains("[FAIL] b — got 1, want 2"), "{report}");
        assert!(report.ends_with("PASS 1\nFAIL 1\n"), "{report}");
    }
}
