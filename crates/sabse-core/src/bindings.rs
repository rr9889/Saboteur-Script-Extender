//! Lua binding registry and runtime catalogue verification plan (M0.5/M0.7 wire-up).
//!
//! The game publishes 26 namespace tables / 898 bindings (frozen research). SABSE adds its own tables and
//! must, per VM generation, verify that the catalogue still matches what the game published:
//!   - every table exists;
//!   - every catalogued `(table, name)` is a function;
//!   - (optional tier) the function pointer identity matches the catalogued thunk VA — only when a safe
//!     `lua_tocfunction` path exists; otherwise the documented existence+type fallback is used.
//!
//! This module is host-agnostic: it does not depend on a Lua header. The fake host (or the real VM on the
//! game thread) implements [`BindingProbe`]; tests use a [`SyntheticProbe`]. All engine facts come from
//! `sabse-catalogue` at integration time, never inline here.

use std::collections::BTreeMap;

/// Public API version of the Lua surface (`sabse.apiVersion`), frozen at 1 for v0.1.
pub const API_VERSION: u32 = 1;

/// Table names SABSE reserves for itself; mods may not register into `SABSE` or `SABSE.*`.
pub const RESERVED_TABLE_PREFIX: &str = "SABSE";

/// A catalogued binding (table name + Lua-visible function name + optional expected thunk VA).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindingSpec<'a> {
    pub table: &'a str,
    pub name: &'a str,
    /// Expected `lua_CFunction` pointer (thunk VA) when identity checking is possible.
    pub expected_ptr: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindError {
    EmptyTable,
    EmptyName,
    ReservedTable,
    InvalidName(String),
    Duplicate { table: String, name: String },
    TooManyTables { max: usize },
    TooManyBindingsPerTable { table: String, max: usize },
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BindError::EmptyTable => f.write_str("table name must not be empty"),
            BindError::EmptyName => f.write_str("function name must not be empty"),
            BindError::ReservedTable => {
                f.write_str("table name is reserved for the core (SABSE/SABSE.*)")
            }
            BindError::InvalidName(n) => write!(f, "invalid Lua function name '{n}'"),
            BindError::Duplicate { table, name } => write!(f, "duplicate binding {table}.{name}"),
            BindError::TooManyTables { max } => write!(f, "too many tables (max {max})"),
            BindError::TooManyBindingsPerTable { table, max } => {
                write!(f, "too many bindings in table '{table}' (max {max})")
            }
        }
    }
}

/// Sanity limits (generous; a buggy plugin must not be able to allocate unbounded structure).
pub const MAX_TABLES: usize = 256;
pub const MAX_BINDINGS_PER_TABLE: usize = 4096;

fn is_lua_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
        return false;
    }
    // No empty segments like "a..b"
    !name.split('.').any(|s| s.is_empty())
}

/// A table of bindings being assembled (one per VM generation; cleared and replayed on publish).
#[derive(Debug, Default, Clone)]
pub struct BindingRegistry {
    tables: BTreeMap<String, Vec<String>>,
    total: usize,
    /// When true, `SABSE`/`SABSE.*` are allowed (core bootstrap); mods register with `false`.
    allow_reserved: bool,
}

impl BindingRegistry {
    pub fn new(allow_reserved: bool) -> Self {
        Self {
            allow_reserved,
            ..Default::default()
        }
    }

    pub fn total(&self) -> usize {
        self.total
    }
    pub fn table_count(&self) -> usize {
        self.tables.len()
    }
    pub fn names(&self, table: &str) -> Option<&[String]> {
        self.tables.get(table).map(|v| v.as_slice())
    }

    pub fn register(&mut self, table: &str, name: &str) -> Result<(), BindError> {
        if table.is_empty() {
            return Err(BindError::EmptyTable);
        }
        if name.is_empty() {
            return Err(BindError::EmptyName);
        }
        if !self.allow_reserved
            && (table == RESERVED_TABLE_PREFIX
                || table.starts_with(&format!("{RESERVED_TABLE_PREFIX}.")))
        {
            return Err(BindError::ReservedTable);
        }
        if !is_lua_identifier(name) {
            return Err(BindError::InvalidName(name.to_string()));
        }
        if self.tables.len() >= MAX_TABLES && !self.tables.contains_key(table) {
            return Err(BindError::TooManyTables { max: MAX_TABLES });
        }
        let entry = self.tables.entry(table.to_string()).or_default();
        if entry.len() >= MAX_BINDINGS_PER_TABLE {
            return Err(BindError::TooManyBindingsPerTable {
                table: table.to_string(),
                max: MAX_BINDINGS_PER_TABLE,
            });
        }
        if entry.iter().any(|n| n == name) {
            return Err(BindError::Duplicate {
                table: table.to_string(),
                name: name.to_string(),
            });
        }
        entry.push(name.to_string());
        self.total += 1;
        Ok(())
    }

    /// Re-register all bindings into a collection (used by the fake host to publish a synthetic `_G`).
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.tables
            .iter()
            .flat_map(|(t, names)| names.iter().map(move |n| (t.as_str(), n.as_str())))
    }
}

/// What the host can answer about the live Lua state (implemented by the fake host or the real VM).
pub trait BindingProbe {
    fn table_exists(&mut self, table: &str) -> bool;
    fn field_is_function(&mut self, table: &str, name: &str) -> bool;
    /// Pointer identity when available: the C function pointer for `table.name`.
    fn function_ptr(&mut self, _table: &str, _name: &str) -> Option<u32> {
        None
    }
}

/// Outcome of one catalogue verification pass.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub checked: usize,
    pub tables_missing: Vec<String>,
    pub bindings_missing: Vec<String>,
    pub bindings_not_function: Vec<String>,
    pub identity_mismatch: Vec<String>,
    pub identity_available: bool,
}

impl VerifyReport {
    pub fn ok(&self) -> bool {
        self.tables_missing.is_empty()
            && self.bindings_missing.is_empty()
            && self.bindings_not_function.is_empty()
            && self.identity_mismatch.is_empty()
    }
    /// One-line summary for the log (`898/898 bindings verified`).
    pub fn summary(&self) -> String {
        let ok = self.checked.saturating_sub(
            self.tables_missing.len()
                + self.bindings_missing.len()
                + self.bindings_not_function.len()
                + self.identity_mismatch.len(),
        );
        let identity = if self.identity_available {
            "pointer identity available"
        } else {
            "existence+type fallback"
        };
        format!(
            "{ok}/{} catalogue bindings verified ({identity})",
            self.checked
        )
    }
}

/// Verify a catalogue against a live probe (fake host or the game VM). Does not assume identity support:
/// when the probe cannot supply pointers, existence+type is the accepted tier and is reported as such.
pub fn verify<P: BindingProbe>(probe: &mut P, specs: &[BindingSpec<'_>]) -> VerifyReport {
    let mut report = VerifyReport {
        checked: specs.len(),
        identity_available: false,
        ..Default::default()
    };
    let mut tables_seen: Vec<&str> = Vec::new();
    for spec in specs {
        if !tables_seen.contains(&spec.table) {
            tables_seen.push(spec.table);
            if !probe.table_exists(spec.table) {
                report.tables_missing.push(spec.table.to_string());
                continue;
            }
        }
        if !probe.field_is_function(spec.table, spec.name) {
            report
                .bindings_not_function
                .push(format!("{}.{}", spec.table, spec.name));
            continue;
        }
        if let Some(expected) = spec.expected_ptr {
            if let Some(actual) = probe.function_ptr(spec.table, spec.name) {
                report.identity_available = true;
                if actual != expected {
                    report
                        .identity_mismatch
                        .push(format!("{}.{}", spec.table, spec.name));
                }
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    type ProbeEntry = (&'static str, bool, Option<u32>);
    struct SyntheticProbe {
        tables: Vec<(&'static str, Vec<ProbeEntry>)>,
    }

    impl BindingProbe for SyntheticProbe {
        fn table_exists(&mut self, table: &str) -> bool {
            self.tables.iter().any(|(t, _)| *t == table)
        }
        fn field_is_function(&mut self, table: &str, name: &str) -> bool {
            self.tables
                .iter()
                .find(|(t, _)| *t == table)
                .map(|(_, f)| f.iter().any(|(n, is_fn, _)| *n == name && *is_fn))
                .unwrap_or(false)
        }
        fn function_ptr(&mut self, table: &str, name: &str) -> Option<u32> {
            self.tables
                .iter()
                .find(|(t, _)| *t == table)
                .and_then(|(_, f)| f.iter().find(|(n, _, _)| *n == name))
                .and_then(|(_, _, p)| *p)
        }
    }

    fn spec(table: &'static str, name: &'static str) -> BindingSpec<'static> {
        BindingSpec {
            table,
            name,
            expected_ptr: None,
        }
    }

    #[test]
    fn registration_rules() {
        let mut r = BindingRegistry::new(false);
        assert!(r.register("Actor", "Ragdoll").is_ok());
        assert_eq!(
            r.register("Actor", "Ragdoll"),
            Err(BindError::Duplicate {
                table: "Actor".into(),
                name: "Ragdoll".into()
            })
        );
        assert_eq!(r.register("SABSE", "Log"), Err(BindError::ReservedTable));
        assert_eq!(
            r.register("SABSE.Core", "Log"),
            Err(BindError::ReservedTable)
        );
        assert_eq!(r.register("", "x"), Err(BindError::EmptyTable));
        assert_eq!(r.register("T", ""), Err(BindError::EmptyName));
        assert!(matches!(
            r.register("T", "1bad"),
            Err(BindError::InvalidName(_))
        ));
        assert!(matches!(
            r.register("T", "a..b"),
            Err(BindError::InvalidName(_))
        ));
        assert!(r.register("T", "a_b.c1").is_ok());
        assert_eq!(r.total(), 2);
        assert_eq!(
            r.table_count(),
            2,
            "only Actor and T accepted; SABSE attempts were rejected"
        );
    }

    #[test]
    fn core_may_register_reserved() {
        let mut r = BindingRegistry::new(true);
        assert!(r.register("SABSE", "Log").is_ok());
        assert!(r.register("SABSE.Core", "Version").is_ok());
    }

    #[test]
    fn verify_passes_on_complete_synthetic_vm() {
        let specs = vec![
            spec("Actor", "Ragdoll"),
            spec("Util", "GetHandleByName"),
            spec("HUD", "AddUpdateBoxText"),
        ];
        let mut probe = SyntheticProbe {
            tables: vec![
                ("Actor", vec![("Ragdoll", true, Some(0x00714230))]),
                ("Util", vec![("GetHandleByName", true, Some(0x00758b30))]),
                ("HUD", vec![("AddUpdateBoxText", true, Some(0x0072cf40))]),
            ],
        };
        let r = verify(&mut probe, &specs);
        assert!(r.ok(), "report: {r:?}");
        assert_eq!(r.checked, 3);
        assert!(r.summary().contains("3/3"));
        assert!(!r.identity_available, "no expected_ptr on these specs");
    }

    #[test]
    fn verify_reports_missing_table_binding_and_nonfunction() {
        let specs = vec![
            spec("Actor", "Ragdoll"),
            spec("Nope", "Thing"),
            spec("Util", "NotAFunction"),
        ];
        let mut probe = SyntheticProbe {
            tables: vec![
                ("Actor", vec![("Ragdoll", true, None)]),
                ("Util", vec![("NotAFunction", false, None)]),
            ],
        };
        let r = verify(&mut probe, &specs);
        assert!(!r.ok());
        assert_eq!(r.tables_missing, vec!["Nope".to_string()]);
        assert_eq!(
            r.bindings_not_function,
            vec!["Util.NotAFunction".to_string()]
        );
    }

    #[test]
    fn verify_pointer_identity_when_available() {
        let specs = vec![BindingSpec {
            table: "Actor",
            name: "Ragdoll",
            expected_ptr: Some(0x00714230),
        }];
        let mut good = SyntheticProbe {
            tables: vec![("Actor", vec![("Ragdoll", true, Some(0x00714230))])],
        };
        let r = verify(&mut good, &specs);
        assert!(r.ok());
        assert!(r.identity_available);
        let mut bad = SyntheticProbe {
            tables: vec![("Actor", vec![("Ragdoll", true, Some(0xdead_beef))])],
        };
        let r2 = verify(&mut bad, &specs);
        assert!(!r2.ok());
        assert_eq!(r2.identity_mismatch, vec!["Actor.Ragdoll".to_string()]);
    }

    #[test]
    fn all_898_catalogued_shapes_iterate() {
        // Synthetic scale test: one table with many bindings, to prove iteration/total accounting.
        let mut r = BindingRegistry::new(true);
        for i in 0..898 {
            r.register("Big", &format!("f{i}")).unwrap();
        }
        assert_eq!(r.total(), 898);
        assert_eq!(r.iter().count(), 898);
    }
}
