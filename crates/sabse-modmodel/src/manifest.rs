//! `manifest.lua` — strict-subset parser, typed manifest model and field validator.
//!
//! The shipped format is a Lua source file that must `return` a table (product spec §2.1). The real
//! file is later evaluated by the game VM in a restricted environment; **this crate models the file as
//! data first**: a documented, strict subset of Lua table-literal syntax is parsed directly, so the
//! validator is deterministic, testable offline and cannot execute untrusted code at validation time.
//!
//! Subset grammar (normative for the model; the core loader must enforce the same subset or reject):
//!
//! ```text
//! manifest  = ws 'return' ws table ws eof
//! table     = '{' ws [ field { ',' ws field } [ ',' ws ] ] '}'
//! field     = key ws '=' ws value
//! key       = identifier                       (* [A-Za-z_][A-Za-z0-9_]* *)
//! value     = table | string | number | 'true' | 'false'
//! string    = '"' { escaped | <any UTF-8 char except '"' and newline> } '"'
//!           | "'" { escaped | <any UTF-8 char except '\'' and newline> } "'"
//! escaped   = '\\' ( '\\' | '"' | '\'' | 'n' | 'r' | 't' )
//! number    = [ '-' ] digit { digit } [ '.' digit { digit } ]
//! ws        = { ' ' | '\t' | '\r' | '\n' | line-comment | block-comment }
//! comment   = '--' <rest of line> | '--[[' <any> ']]'
//! ```
//!
//! Deliberate limits: no function calls, no variables, no long strings, no unicode escapes, no
//! hex/exponent numbers, no computed keys. Unknown top-level fields are a **warning**, invalid types
//! are **errors** (spec §2.5).
//!
//! No I/O: the caller reads the file and passes bytes/`&str`; existence of `entry` is checked only when
//! the caller supplies `ManifestContext::existing_entry_files` (tests do; the core will).

use crate::errors::{Diagnostic, ErrorCode};

/// Maximum manifest size (spec §2.5: `<= 64 KiB`).
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;

/// Maximum description length (spec §2.2).
pub const MAX_DESCRIPTION_CHARS: usize = 512;

/// Default entry file (spec §2.2).
pub const DEFAULT_ENTRY: &str = "main.lua";

/// Default priority (spec §2.2).
pub const DEFAULT_PRIORITY: i32 = 100;

/// `"any"` build selector (spec §2.2).
pub const BUILD_ANY: &str = "any";

/// Context the validator needs from the core/catalogue. Owned so tests are trivial; construct once.
#[derive(Clone, Debug)]
pub struct ManifestContext {
    /// Core API version (`CORE_API`, 1 for v0.1).
    pub core_api: u32,
    /// Known build identifiers from the catalogue (e.g. `gog-1.0.0.1-gog22140`); empty = only `"any"`.
    pub known_build_ids: Vec<String>,
    /// When `Some`, `entry` must be one of these relative paths (the mod dir's real file list).
    pub existing_entry_files: Option<Vec<String>>,
}

impl Default for ManifestContext {
    fn default() -> Self {
        ManifestContext {
            core_api: crate::MODEL_API_VERSION,
            known_build_ids: Vec::new(),
            existing_entry_files: None,
        }
    }
}

impl ManifestContext {
    /// Context for the v0.1 core with a full catalogue build list and an entry-file listing.
    pub fn new(core_api: u32, known_build_ids: Vec<String>, entry_files: Vec<String>) -> Self {
        ManifestContext {
            core_api,
            known_build_ids,
            existing_entry_files: Some(entry_files),
        }
    }
}

/// Semantic version triple (`major.minor.patch`, digits only, no prerelease in v0.1 — spec §2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// Major component.
    pub major: u32,
    /// Minor component.
    pub minor: u32,
    /// Patch component.
    pub patch: u32,
}

impl Version {
    /// Construct a version.
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Version {
            major,
            minor,
            patch,
        }
    }

    /// Strict `x.y.z` parse (digits only, no signs/spaces/prerelease).
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.split('.');
        let major = parts.next()?;
        let minor = parts.next()?;
        let patch = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Version::new(
            parse_u32_digits(major)?,
            parse_u32_digits(minor)?,
            parse_u32_digits(patch)?,
        ))
    }
}

impl core::fmt::Display for Version {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Minimum-version requirement. v0.1 accepts only `">=x.y.z"` (spec example, §2.4); other operators are
/// rejected as malformed dependency entries (E009) until the spec defines them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VersionReq {
    /// Inclusive minimum version.
    pub min: Version,
}

impl VersionReq {
    /// Parse `">=x.y.z"` (no spaces inside the operator; surrounding whitespace already trimmed).
    pub fn parse(text: &str) -> Option<VersionReq> {
        let rest = text.strip_prefix(">=")?;
        Version::parse(rest).map(|min| VersionReq { min })
    }

    /// True when `found` satisfies the requirement.
    pub const fn satisfied_by(&self, found: Version) -> bool {
        found.major > self.min.major
            || (found.major == self.min.major
                && (found.minor > self.min.minor
                    || (found.minor == self.min.minor && found.patch >= self.min.patch)))
    }
}

impl core::fmt::Display for VersionReq {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, ">={}", self.min)
    }
}

/// One dependency declaration (string form = name only, any version, required).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    /// Target mod name.
    pub name: String,
    /// Optional minimum version.
    pub version: Option<VersionReq>,
    /// `optional = true` in the table form: a missing dependency is a warning, not a block.
    pub optional: bool,
}

/// Load trigger (spec §2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadMode {
    /// Loaded in the startup order.
    Startup,
    /// Loaded only by `/enable`.
    Manual,
}

impl LoadMode {
    /// Stable token (`startup` / `manual`).
    pub const fn as_str(self) -> &'static str {
        match self {
            LoadMode::Startup => "startup",
            LoadMode::Manual => "manual",
        }
    }
}

/// Setting value type (spec §2.2 `settings`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingType {
    /// Boolean.
    Bool,
    /// Integer.
    Int,
    /// Float.
    Float,
    /// String.
    String,
}

impl SettingType {
    /// Stable token used in manifests.
    pub const fn as_str(self) -> &'static str {
        match self {
            SettingType::Bool => "bool",
            SettingType::Int => "int",
            SettingType::Float => "float",
            SettingType::String => "string",
        }
    }

    /// Parse the manifest token.
    pub fn parse(text: &str) -> Option<SettingType> {
        match text {
            "bool" => Some(SettingType::Bool),
            "int" => Some(SettingType::Int),
            "float" => Some(SettingType::Float),
            "string" => Some(SettingType::String),
            _ => None,
        }
    }
}

/// A typed setting default value.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
    /// Boolean default.
    Bool(bool),
    /// Integer default.
    Int(i64),
    /// Float default.
    Float(f64),
    /// String default.
    String(String),
}

impl SettingValue {
    /// Human-readable form for logs (deterministic; floats use `Display`).
    pub fn display_value(&self) -> String {
        match self {
            SettingValue::Bool(v) => v.to_string(),
            SettingValue::Int(v) => v.to_string(),
            SettingValue::Float(v) => format_float(*v),
            SettingValue::String(v) => v.clone(),
        }
    }
}

/// One `settings` entry from the manifest.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingSpec {
    /// `[a-z][a-z0-9_]{0,31}` (spec §2.2).
    pub key: String,
    /// Declared type.
    pub ty: SettingType,
    /// Default value; its Rust variant must match `ty`.
    pub default: SettingValue,
    /// Optional inclusive minimum (int/float only).
    pub min: Option<f64>,
    /// Optional inclusive maximum (int/float only).
    pub max: Option<f64>,
    /// Optional human description.
    pub description: Option<String>,
}

/// A validated manifest. All fields are post-validation; construct only via
/// [`parse_manifest`] / [`parse_manifest_bytes`].
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    /// Unique lowercase name (`^[a-z0-9][a-z0-9_-]{1,31}$`, not `"sabse"`).
    pub name: String,
    /// Display name (defaults to `name`).
    pub display_name: String,
    /// Semver triple.
    pub version: Version,
    /// Author string.
    pub author: String,
    /// Optional description (`<= 512` chars).
    pub description: String,
    /// Declared API version (must be `<= core_api`, `>= 1`).
    pub api_version: u32,
    /// Build ids this mod supports (empty array in the manifest → `["any"]`).
    pub game_builds: Vec<String>,
    /// Lower loads earlier within dependency constraints (`-1000..=1000`, default 100).
    pub priority: i32,
    /// Dependencies (required + optional).
    pub dependencies: Vec<Dependency>,
    /// Declared conflicts (mod names).
    pub conflicts: Vec<String>,
    /// Entry file (relative, `<= .lua`, path-safe; default `main.lua`).
    pub entry: String,
    /// Startup or manual.
    pub load: LoadMode,
    /// Declared settings.
    pub settings: Vec<SettingSpec>,
    /// Capability tags (reserved for future conflict detection).
    pub provides: Vec<String>,
    /// Free text for `/list` display.
    pub notes: String,
    /// Unknown top-level fields found in the file (warnings, not fatal — spec §2.5).
    pub unknown_fields: Vec<String>,
    /// Non-fatal validation warnings, in file order (unknown fields + anything spec marks WARN).
    pub warnings: Vec<String>,
}

impl Manifest {
    /// Required dependencies only (dependency resolution uses these for blocking).
    pub fn required_dependencies(&self) -> impl Iterator<Item = &Dependency> {
        self.dependencies.iter().filter(|d| !d.optional)
    }

    /// Find one dependency by name.
    pub fn dependency(&self, name: &str) -> Option<&Dependency> {
        self.dependencies.iter().find(|d| d.name == name)
    }

    /// True when the mod supports a given build id (empty list = `"any"`).
    pub fn supports_build(&self, build_id: &str) -> bool {
        self.game_builds
            .iter()
            .any(|b| b == BUILD_ANY || b == build_id)
    }
}

/// Why a manifest was rejected: one or more coded diagnostics plus warnings collected on the way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestRejected {
    /// All errors, in deterministic validation order (spec §2.5 collects all, not just the first).
    pub diagnostics: Vec<Diagnostic>,
    /// Warnings collected before rejection (unknown fields etc.).
    pub warnings: Vec<String>,
}

impl ManifestRejected {
    /// The spec §2.5 rejection lines for every diagnostic.
    pub fn rejection_lines(&self, mod_dir: &str) -> Vec<String> {
        self.diagnostics
            .iter()
            .map(|d| d.rejection(mod_dir))
            .collect()
    }

    /// True if any diagnostic uses `code`.
    pub fn has_code(&self, code: ErrorCode) -> bool {
        self.diagnostics.iter().any(|d| d.code == code)
    }
}

impl core::fmt::Display for ManifestRejected {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.diagnostics.first() {
            Some(d) => write!(f, "{} {}", d.code, d.message),
            None => f.write_str("manifest rejected"),
        }
    }
}

impl std::error::Error for ManifestRejected {}

// ---------------------------------------------------------------- parser internals

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Table(Vec<Field>),
}

#[derive(Clone, Debug, PartialEq)]
struct Field {
    /// `Some(key)` for `key = value`; `None` for a positional array element (`{ "a", "b" }`).
    key: Option<String>,
    value: Value,
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

type PResult<T> = Result<T, Diagnostic>;

fn syntax_error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(ErrorCode::E015, message)
}

impl Parser {
    fn new(source: &str) -> Parser {
        Parser {
            chars: source.chars().collect(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn skip_ws(&mut self) -> PResult<()> {
        loop {
            while matches!(self.peek(), Some(c) if c.is_ascii_whitespace()) {
                self.pos += 1;
            }
            if self.peek() == Some('-') && self.chars.get(self.pos + 1) == Some(&'-') {
                self.pos += 2;
                if self.peek() == Some('[') && self.chars.get(self.pos + 1) == Some(&'[') {
                    self.pos += 2;
                    loop {
                        match self.bump() {
                            Some(']') if self.peek() == Some(']') => {
                                self.pos += 1;
                                break;
                            }
                            Some(_) => {}
                            None => return Err(syntax_error("unterminated block comment")),
                        }
                    }
                } else {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                continue;
            }
            return Ok(());
        }
    }

    fn expect_word(&mut self, word: &str) -> PResult<()> {
        for expected in word.chars() {
            match self.bump() {
                Some(c) if c == expected => {}
                _ => {
                    return Err(syntax_error(format!(
                    "expected '{word}' at start of manifest.lua (the file must return one table)"
                )))
                }
            }
        }
        Ok(())
    }

    fn parse_top(&mut self) -> PResult<Value> {
        self.skip_ws()?;
        self.expect_word("return")?;
        self.skip_ws()?;
        let value = self.parse_value()?;
        self.skip_ws()?;
        if self.peek().is_some() {
            return Err(syntax_error(
                "unexpected trailing content after the returned table",
            ));
        }
        Ok(value)
    }

    fn parse_value(&mut self) -> PResult<Value> {
        self.skip_ws()?;
        match self.peek() {
            Some('{') => self.parse_table(),
            Some('"') | Some('\'') => self.parse_string().map(Value::Str),
            Some(c) if c == '-' || c.is_ascii_digit() => self.parse_number(),
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let word = self.parse_identifier();
                match word.as_str() {
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    _ => Err(syntax_error(format!(
                        "unquoted value '{word}' is not part of the manifest subset (strings must be quoted)"
                    ))),
                }
            }
            Some(c) => Err(syntax_error(format!(
                "unexpected character '{}' while parsing a value",
                sanitize_char(c)
            ))),
            None => Err(syntax_error(
                "unexpected end of manifest.lua while parsing a value",
            )),
        }
    }

    fn parse_table(&mut self) -> PResult<Value> {
        self.bump(); // '{'
        let mut fields: Vec<Field> = Vec::new();
        loop {
            self.skip_ws()?;
            match self.peek() {
                Some('}') => {
                    self.bump();
                    return Ok(Value::Table(fields));
                }
                Some(_) => {
                    match self.try_keyed_field()? {
                        Some((key, value)) => fields.push(Field {
                            key: Some(key),
                            value,
                        }),
                        None => {
                            let value = self.parse_value()?;
                            fields.push(Field { key: None, value });
                        }
                    }
                    self.skip_ws()?;
                    match self.peek() {
                        Some(',') => {
                            self.bump();
                        }
                        Some('}') => {}
                        Some(c) => {
                            return Err(syntax_error(format!(
                                "expected ',' or '}}' after table element, found '{}'",
                                sanitize_char(c)
                            )))
                        }
                        None => return Err(syntax_error("unterminated table")),
                    }
                }
                None => return Err(syntax_error("unterminated table")),
            }
        }
    }

    /// Try to parse `identifier = value`. Returns `Ok(None)` (with the position restored) when the
    /// upcoming element is a positional value instead.
    fn try_keyed_field(&mut self) -> PResult<Option<(String, Value)>> {
        match self.peek() {
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let save = self.pos;
                let key = self.parse_identifier();
                self.skip_ws()?;
                if self.peek() == Some('=') {
                    self.bump();
                    let value = self.parse_value()?;
                    Ok(Some((key, value)))
                } else {
                    self.pos = save;
                    Ok(None)
                }
            }
            _ => Ok(None),
        }
    }

    fn parse_identifier(&mut self) -> String {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == '_' {
                out.push(c);
                self.pos += 1;
            } else {
                break;
            }
        }
        out
    }

    fn parse_string(&mut self) -> PResult<String> {
        let quote = self.bump().expect("caller checked opening quote");
        let mut out = String::new();
        loop {
            match self.bump() {
                Some('\\') => match self.bump() {
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some('\'') => out.push('\''),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(c) => {
                        return Err(syntax_error(format!(
                        "invalid escape '\\{}' in string (subset allows \\\\ \\\" \\' \\n \\r \\t)",
                        sanitize_char(c)
                    )))
                    }
                    None => return Err(syntax_error("unterminated string escape")),
                },
                Some(c) if c == quote => return Ok(out),
                Some('\n') | Some('\r') => {
                    return Err(syntax_error("newline inside a quoted string"))
                }
                Some(c) => out.push(c),
                None => return Err(syntax_error("unterminated string")),
            }
        }
    }

    fn parse_number(&mut self) -> PResult<Value> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        let int_start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == int_start {
            return Err(syntax_error("expected digits in number"));
        }
        let mut is_float = false;
        if self.peek() == Some('.') {
            is_float = true;
            self.pos += 1;
            let frac_start = self.pos;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err(syntax_error("expected digits after '.' in number"));
            }
        }
        if matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == '_') {
            return Err(syntax_error("malformed number"));
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        if is_float {
            text.parse::<f64>()
                .map(Value::Float)
                .map_err(|_| syntax_error(format!("number '{text}' is out of range")))
        } else {
            text.parse::<i64>()
                .map(Value::Int)
                .map_err(|_| syntax_error(format!("integer '{text}' is out of 64-bit range")))
        }
    }
}

fn sanitize_char(c: char) -> String {
    if (c as u32) < 0x20 || c == '\u{7f}' {
        format!("\\u{{{:x}}}", c as u32)
    } else {
        c.to_string()
    }
}

fn parse_u32_digits(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u32>().ok()
}

fn format_float(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

// ---------------------------------------------------------------- source checks

/// Validate raw manifest bytes without reading a file: size, UTF-8, no BOM (spec §2.5 step 1 → E000).
pub fn check_manifest_bytes(bytes: &[u8]) -> Result<&str, Diagnostic> {
    if bytes.is_empty() {
        return Err(Diagnostic::new(
            ErrorCode::E000,
            "manifest.lua is missing or empty",
        ));
    }
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(Diagnostic::new(
            ErrorCode::E000,
            format!(
                "manifest.lua is {} bytes, limit is {} bytes",
                bytes.len(),
                MAX_MANIFEST_BYTES
            ),
        ));
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(Diagnostic::new(
            ErrorCode::E000,
            "manifest.lua starts with a UTF-8 BOM (must be UTF-8 without BOM)",
        ));
    }
    std::str::from_utf8(bytes)
        .map_err(|_| Diagnostic::new(ErrorCode::E000, "manifest.lua is not valid UTF-8"))
}

// ---------------------------------------------------------------- parse + validate

/// Parse and validate a manifest from a string (already decoded; see [`check_manifest_bytes`]).
///
/// All field errors are collected (spec §2.5 step 4); the returned [`ManifestRejected`] carries all of
/// them in deterministic order. A syntactically invalid file yields a single E015 diagnostic.
pub fn parse_manifest(source: &str, ctx: &ManifestContext) -> Result<Manifest, ManifestRejected> {
    let ast = match Parser::new(source).parse_top() {
        Ok(value) => value,
        Err(diag) => {
            return Err(ManifestRejected {
                diagnostics: vec![diag],
                warnings: Vec::new(),
            })
        }
    };
    let table = match ast {
        Value::Table(fields) => fields,
        _ => {
            return Err(ManifestRejected {
                diagnostics: vec![Diagnostic::new(
                    ErrorCode::E015,
                    "manifest.lua must return exactly one table",
                )],
                warnings: Vec::new(),
            })
        }
    };
    convert(table, ctx)
}

/// Parse and validate a manifest from raw bytes, applying the §2.5 step-1 checks first (E000).
pub fn parse_manifest_bytes(
    bytes: &[u8],
    ctx: &ManifestContext,
) -> Result<Manifest, ManifestRejected> {
    match check_manifest_bytes(bytes) {
        Ok(source) => parse_manifest(source, ctx),
        Err(diag) => Err(ManifestRejected {
            diagnostics: vec![diag],
            warnings: Vec::new(),
        }),
    }
}

/// Field names recognised by the v0.1 schema, in product-spec table order.
const KNOWN_FIELDS: [&str; 16] = [
    "name",
    "displayName",
    "version",
    "author",
    "description",
    "apiVersion",
    "gameBuilds",
    "priority",
    "dependencies",
    "conflicts",
    "entry",
    "load",
    "settings",
    "provides",
    "notes",
    // `requires` is accepted as the frozen task wording's alias of `dependencies`
    // (SABSE_PRODUCT_SPEC §2.2 is authoritative: `dependencies`); documented in README.
    "requires",
];

struct Builder {
    name: Option<String>,
    display_name: Option<String>,
    version: Option<Version>,
    author: Option<String>,
    description: Option<String>,
    api_version: Option<u32>,
    game_builds: Option<Vec<String>>,
    priority: Option<i32>,
    dependencies: Option<Vec<Dependency>>,
    conflicts: Option<Vec<String>>,
    entry: Option<String>,
    load: Option<LoadMode>,
    settings: Option<Vec<SettingSpec>>,
    provides: Option<Vec<String>>,
    notes: Option<String>,
    unknown_fields: Vec<String>,
    warnings: Vec<String>,
}

fn convert(fields: Vec<Field>, ctx: &ManifestContext) -> Result<Manifest, ManifestRejected> {
    let mut b = Builder {
        name: None,
        display_name: None,
        version: None,
        author: None,
        description: None,
        api_version: None,
        game_builds: None,
        priority: None,
        dependencies: None,
        conflicts: None,
        entry: None,
        load: None,
        settings: None,
        provides: None,
        notes: None,
        unknown_fields: Vec::new(),
        warnings: Vec::new(),
    };
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut seen: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();

    for field in &fields {
        let Some(key) = field.key.as_deref() else {
            diagnostics.push(Diagnostic::new(
                ErrorCode::E015,
                "unexpected array entry at the top level of the manifest table",
            ));
            continue;
        };
        if !seen.insert(key) {
            diagnostics.push(Diagnostic::new(
                ErrorCode::E015,
                format!("duplicate manifest field '{key}'"),
            ));
            continue;
        }
        if !KNOWN_FIELDS.contains(&key) {
            b.unknown_fields.push(key.to_string());
            b.warnings.push(format!(
                "unknown manifest field '{key}' (ignored; see MODDING.md for typos)"
            ));
            continue;
        }
        match key {
            "name" => match as_str(&field.value) {
                Some(s) => match validate_mod_name(s) {
                    Ok(()) => b.name = Some(s.to_string()),
                    Err(msg) => diagnostics.push(Diagnostic::new(ErrorCode::E001, msg)),
                },
                None => diagnostics.push(Diagnostic::new(ErrorCode::E001, "name must be a string")),
            },
            "displayName" => match as_str(&field.value) {
                Some(s) => {
                    let n = s.chars().count();
                    if (1..=64).contains(&n) {
                        b.display_name = Some(s.to_string());
                    } else {
                        diagnostics.push(Diagnostic::new(
                            ErrorCode::E002,
                            format!("displayName must be 1..64 characters, got {n}"),
                        ));
                    }
                }
                None => diagnostics.push(Diagnostic::new(
                    ErrorCode::E002,
                    "displayName must be a string",
                )),
            },
            "version" => match as_str(&field.value) {
                Some(s) => match Version::parse(s) {
                    Some(v) => b.version = Some(v),
                    None => diagnostics.push(Diagnostic::new(
                        ErrorCode::E003,
                        format!("version '{s}' is not a semver triple x.y.z"),
                    )),
                },
                None => {
                    diagnostics.push(Diagnostic::new(ErrorCode::E003, "version must be a string"))
                }
            },
            "author" => match as_str(&field.value) {
                Some(s) => {
                    let n = s.chars().count();
                    if (1..=64).contains(&n) {
                        b.author = Some(s.to_string());
                    } else {
                        diagnostics.push(Diagnostic::new(
                            ErrorCode::E004,
                            format!("author must be 1..64 characters, got {n}"),
                        ));
                    }
                }
                None => {
                    diagnostics.push(Diagnostic::new(ErrorCode::E004, "author must be a string"))
                }
            },
            "description" => match as_str(&field.value) {
                Some(s) => {
                    let n = s.chars().count();
                    if n > MAX_DESCRIPTION_CHARS {
                        diagnostics.push(Diagnostic::new(
                            ErrorCode::E015,
                            format!(
                                "description must be at most {MAX_DESCRIPTION_CHARS} characters, got {n}"
                            ),
                        ));
                    } else {
                        b.description = Some(s.to_string());
                    }
                }
                None => diagnostics.push(Diagnostic::new(
                    ErrorCode::E015,
                    "description must be a string",
                )),
            },
            "apiVersion" => match &field.value {
                Value::Int(v) if *v >= 0 && *v <= i64::from(u32::MAX) => {
                    let api = *v as u32;
                    if api > ctx.core_api {
                        diagnostics.push(Diagnostic::new(
                            ErrorCode::E005,
                            format!(
                                "apiVersion {api} is newer than this core supports ({})",
                                ctx.core_api
                            ),
                        ));
                    } else if api < crate::MODEL_API_VERSION {
                        diagnostics.push(Diagnostic::new(
                            ErrorCode::E006,
                            format!(
                                "apiVersion {api} is too old for this core (minimum {})",
                                crate::MODEL_API_VERSION
                            ),
                        ));
                    } else {
                        b.api_version = Some(api);
                    }
                }
                Value::Int(_) => diagnostics.push(Diagnostic::new(
                    ErrorCode::E005,
                    "apiVersion is out of range",
                )),
                _ => diagnostics.push(Diagnostic::new(
                    ErrorCode::E005,
                    "apiVersion must be an integer",
                )),
            },
            "gameBuilds" => match validate_string_array(&field.value) {
                Ok(list) => match validate_game_builds(&list, ctx) {
                    Ok(()) => b.game_builds = Some(list),
                    Err(diag) => diagnostics.push(diag),
                },
                Err(msg) => diagnostics.push(Diagnostic::new(ErrorCode::E007, msg)),
            },
            "priority" => match &field.value {
                Value::Int(v) if (-1000..=1000).contains(v) => b.priority = Some(*v as i32),
                Value::Int(v) => diagnostics.push(Diagnostic::new(
                    ErrorCode::E008,
                    format!("priority {v} is outside -1000..=1000"),
                )),
                _ => diagnostics.push(Diagnostic::new(
                    ErrorCode::E008,
                    "priority must be an integer",
                )),
            },
            "dependencies" | "requires" => match parse_dependencies(&field.value) {
                Ok(deps) => b.dependencies = Some(deps),
                Err(errs) => diagnostics.extend(errs),
            },
            "conflicts" => match validate_string_array(&field.value) {
                Ok(list) => {
                    let mut ok = true;
                    for name in &list {
                        if !is_valid_ident(name) {
                            ok = false;
                            diagnostics.push(Diagnostic::new(
                                ErrorCode::E009,
                                format!("conflicts entry '{name}' is not a valid mod name"),
                            ));
                        }
                    }
                    if ok {
                        b.conflicts = Some(list);
                    }
                }
                Err(msg) => diagnostics.push(Diagnostic::new(ErrorCode::E009, msg)),
            },
            "entry" => {
                let value = as_str(&field.value);
                match value {
                    Some(s) => match validate_entry(s, ctx) {
                        Ok(()) => b.entry = Some(s.to_string()),
                        Err(diag) => diagnostics.push(diag),
                    },
                    None => {
                        diagnostics.push(Diagnostic::new(ErrorCode::E012, "entry must be a string"))
                    }
                }
            }
            "load" => match as_str(&field.value) {
                Some("startup") => b.load = Some(LoadMode::Startup),
                Some("manual") => b.load = Some(LoadMode::Manual),
                Some(other) => diagnostics.push(Diagnostic::new(
                    ErrorCode::E013,
                    format!("load '{other}' is not one of \"startup\" | \"manual\""),
                )),
                None => diagnostics.push(Diagnostic::new(ErrorCode::E013, "load must be a string")),
            },
            "settings" => match parse_settings(&field.value) {
                Ok((settings, mut warns)) => {
                    b.settings = Some(settings);
                    b.warnings.append(&mut warns);
                }
                Err(errs) => diagnostics.extend(errs),
            },
            "provides" => match validate_string_array(&field.value) {
                Ok(list) => {
                    let mut ok = true;
                    for tag in &list {
                        if tag.is_empty() || !tag.chars().all(|c| is_ident_char(c) || c == '.') {
                            ok = false;
                            diagnostics.push(Diagnostic::new(
                                ErrorCode::E015,
                                format!("provides entry '{tag}' is not a capability tag"),
                            ));
                        }
                    }
                    if ok {
                        b.provides = Some(list);
                    }
                }
                Err(msg) => diagnostics.push(Diagnostic::new(ErrorCode::E015, msg)),
            },
            "notes" => match as_str(&field.value) {
                Some(s) => b.notes = Some(s.to_string()),
                None => {
                    diagnostics.push(Diagnostic::new(ErrorCode::E015, "notes must be a string"))
                }
            },
            _ => unreachable!("known-field match is exhaustive"),
        }
    }

    // Required fields, deterministic order (schema order). Missing type-specific codes follow the
    // field's documented error code; API has no "missing" code so it is reported as E005 (spec
    // ambiguity, documented in README).
    if b.name.is_none() && !diagnostics.iter().any(|d| d.code == ErrorCode::E001) {
        diagnostics.push(Diagnostic::new(ErrorCode::E001, "name is required"));
    }
    if b.version.is_none() && !diagnostics.iter().any(|d| d.code == ErrorCode::E003) {
        diagnostics.push(Diagnostic::new(ErrorCode::E003, "version is required"));
    }
    if b.author.is_none() && !diagnostics.iter().any(|d| d.code == ErrorCode::E004) {
        diagnostics.push(Diagnostic::new(ErrorCode::E004, "author is required"));
    }
    if b.api_version.is_none()
        && !diagnostics
            .iter()
            .any(|d| d.code == ErrorCode::E005 || d.code == ErrorCode::E006)
    {
        diagnostics.push(Diagnostic::new(
            ErrorCode::E005,
            "apiVersion is required (v0.1 requires 1)",
        ));
    }

    let dependencies = b.dependencies.unwrap_or_default();
    let name = b.name.clone().unwrap_or_default();
    for dep in &dependencies {
        if !name.is_empty() && dep.name == name {
            diagnostics.push(Diagnostic::new(
                ErrorCode::E016,
                format!("dependency on self ('{name}')"),
            ));
        }
    }

    let warnings = b.warnings.clone();
    if !diagnostics.is_empty() {
        return Err(ManifestRejected {
            diagnostics,
            warnings,
        });
    }

    let name = b.name.expect("validated required");
    Ok(Manifest {
        display_name: b.display_name.unwrap_or_else(|| name.clone()),
        name,
        version: b.version.expect("validated required"),
        author: b.author.expect("validated required"),
        description: b.description.unwrap_or_default(),
        api_version: b.api_version.expect("validated required"),
        game_builds: b.game_builds.unwrap_or_else(|| vec![BUILD_ANY.to_string()]),
        priority: b.priority.unwrap_or(DEFAULT_PRIORITY),
        dependencies,
        conflicts: b.conflicts.unwrap_or_default(),
        entry: b.entry.unwrap_or_else(|| DEFAULT_ENTRY.to_string()),
        load: b.load.unwrap_or(LoadMode::Startup),
        settings: b.settings.unwrap_or_default(),
        provides: b.provides.unwrap_or_default(),
        notes: b.notes.unwrap_or_default(),
        unknown_fields: b.unknown_fields,
        warnings,
    })
}

// ---------------------------------------------------------------- field validators

fn as_str(value: &Value) -> Option<&str> {
    match value {
        Value::Str(s) => Some(s),
        _ => None,
    }
}

fn validate_string_array(value: &Value) -> Result<Vec<String>, String> {
    match value {
        Value::Table(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match (&item.key, &item.value) {
                    (None, Value::Str(s)) => out.push(s.clone()),
                    _ => return Err("array entries must be positional strings".to_string()),
                }
            }
            Ok(out)
        }
        _ => Err("value must be an array of strings".to_string()),
    }
}

/// True when `name` matches the mod-name regex `^[a-z0-9][a-z0-9_-]{1,31}$` and is not reserved.
pub fn validate_mod_name(name: &str) -> Result<(), String> {
    let bytes = name.as_bytes();
    if !(2..=32).contains(&bytes.len()) {
        return Err(format!(
            "name '{name}' must be 2..32 characters ([a-z0-9][a-z0-9_-]{{1,31}})"
        ));
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err(format!(
            "name '{name}' must start with a lowercase letter or digit"
        ));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
    {
        return Err(format!(
            "name '{name}' may only contain a-z, 0-9, '_' and '-'"
        ));
    }
    if name == "sabse" {
        return Err("name 'sabse' is reserved for the core".to_string());
    }
    Ok(())
}

/// Identifier class from spec §2.1: `[A-Za-z0-9_.-]`, non-empty (dependency/command names).
pub fn is_valid_ident(name: &str) -> bool {
    !name.is_empty() && name.chars().all(is_ident_char)
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'
}

fn validate_game_builds(builds: &[String], ctx: &ManifestContext) -> Result<(), Diagnostic> {
    if builds.is_empty() {
        return Err(Diagnostic::new(
            ErrorCode::E007,
            "gameBuilds must not be empty (omit the field for \"any\")",
        ));
    }
    if builds.iter().any(|b| b == BUILD_ANY) {
        if builds.len() != 1 {
            return Err(Diagnostic::new(
                ErrorCode::E007,
                "gameBuilds: \"any\" must be used alone",
            ));
        }
        return Ok(());
    }
    for build in builds {
        let known = ctx.known_build_ids.iter().any(|k| k == build);
        if !known {
            return Err(Diagnostic::new(
                ErrorCode::E007,
                format!("gameBuilds contains unknown build id '{build}'"),
            ));
        }
    }
    Ok(())
}

fn parse_dependencies(value: &Value) -> Result<Vec<Dependency>, Vec<Diagnostic>> {
    let items = match value {
        Value::Table(items) => items,
        _ => {
            return Err(vec![Diagnostic::new(
                ErrorCode::E009,
                "dependencies must be an array",
            )])
        }
    };
    let mut out = Vec::with_capacity(items.len());
    let mut errors = Vec::new();
    for item in items {
        match &item.value {
            Value::Str(name) => {
                if !is_valid_ident(name) {
                    errors.push(Diagnostic::new(
                        ErrorCode::E009,
                        format!("dependency name '{name}' is not a valid identifier"),
                    ));
                    continue;
                }
                out.push(Dependency {
                    name: name.clone(),
                    version: None,
                    optional: false,
                });
            }
            Value::Table(fields) => match parse_dependency_table(fields) {
                Ok(dep) => out.push(dep),
                Err(diag) => errors.push(diag),
            },
            _ => errors.push(Diagnostic::new(
                ErrorCode::E009,
                "dependency entry must be a string or a { name = ... } table",
            )),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

fn parse_dependency_table(fields: &[Field]) -> Result<Dependency, Diagnostic> {
    let mut name: Option<String> = None;
    let mut version: Option<VersionReq> = None;
    let mut optional = false;
    for field in fields {
        let Some(key) = field.key.as_deref() else {
            return Err(Diagnostic::new(
                ErrorCode::E009,
                "dependency table entries must be keyed (name/version/optional)",
            ));
        };
        match key {
            "name" => match &field.value {
                Value::Str(s) if is_valid_ident(s) => name = Some(s.clone()),
                Value::Str(s) => {
                    return Err(Diagnostic::new(
                        ErrorCode::E009,
                        format!("dependency name '{s}' is not a valid identifier"),
                    ))
                }
                _ => {
                    return Err(Diagnostic::new(
                        ErrorCode::E009,
                        "dependency.name must be a string",
                    ))
                }
            },
            "version" => match &field.value {
                Value::Str(s) => match VersionReq::parse(s) {
                    Some(req) => version = Some(req),
                    None => {
                        return Err(Diagnostic::new(
                            ErrorCode::E009,
                            format!(
                            "dependency version '{s}' must be \">=x.y.z\" (only >= is supported)"
                        ),
                        ))
                    }
                },
                _ => {
                    return Err(Diagnostic::new(
                        ErrorCode::E009,
                        "dependency.version must be a string",
                    ))
                }
            },
            "optional" => match &field.value {
                Value::Bool(v) => optional = *v,
                _ => {
                    return Err(Diagnostic::new(
                        ErrorCode::E009,
                        "dependency.optional must be a boolean",
                    ))
                }
            },
            other => {
                return Err(Diagnostic::new(
                    ErrorCode::E009,
                    format!("unknown dependency field '{other}'"),
                ))
            }
        }
    }
    let name =
        name.ok_or_else(|| Diagnostic::new(ErrorCode::E009, "dependency.name is required"))?;
    Ok(Dependency {
        name,
        version,
        optional,
    })
}

/// Validate a path that will be resolved against the mod directory (spec §2.6).
///
/// Returns a bare message; callers wrap it in E012 (manifest `entry`) or E018 (runtime paths).
pub fn validate_relative_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("path is empty".to_string());
    }
    if path.len() > 260 {
        return Err(format!("path is {} bytes, limit is 260", path.len()));
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(format!("path '{path}' is absolute"));
    }
    if path.len() >= 2 && path.as_bytes()[1] == b':' {
        return Err(format!("path '{path}' contains a drive letter"));
    }
    if path.starts_with("\\\\") {
        return Err(format!("path '{path}' is a UNC path"));
    }
    for ch in path.chars() {
        if (ch as u32) < 0x20 || ch == '\u{7f}' {
            return Err("path contains a control character".to_string());
        }
        if ch == '\\'
            || ch == ':'
            || ch == '"'
            || ch == '|'
            || ch == '?'
            || ch == '*'
            || ch == '<'
            || ch == '>'
        {
            return Err(format!(
                "path '{path}' contains a forbidden character '{ch}'"
            ));
        }
    }
    for segment in path.split('/') {
        if segment.is_empty() {
            return Err(format!("path '{path}' contains an empty segment"));
        }
        if segment == "." || segment == ".." {
            return Err(format!("path '{path}' contains a '{segment}' segment"));
        }
    }
    Ok(())
}

fn validate_entry(entry: &str, ctx: &ManifestContext) -> Result<(), Diagnostic> {
    if let Err(msg) = validate_relative_path(entry) {
        return Err(Diagnostic::new(ErrorCode::E012, msg));
    }
    if !entry.ends_with(".lua") {
        return Err(Diagnostic::new(
            ErrorCode::E012,
            format!("entry '{entry}' must end with '.lua'"),
        ));
    }
    if let Some(existing) = &ctx.existing_entry_files {
        if !existing.iter().any(|e| e == entry) {
            return Err(Diagnostic::new(
                ErrorCode::E012,
                format!("entry '{entry}' does not exist in the mod directory"),
            ));
        }
    }
    Ok(())
}

fn parse_settings(value: &Value) -> Result<(Vec<SettingSpec>, Vec<String>), Vec<Diagnostic>> {
    let items = match value {
        Value::Table(items) => items,
        _ => {
            return Err(vec![Diagnostic::new(
                ErrorCode::E014,
                "settings must be an array of tables",
            )])
        }
    };
    let mut settings: Vec<SettingSpec> = Vec::new();
    let mut errors: Vec<Diagnostic> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for item in items {
        let fields = match &item.value {
            Value::Table(fields) => fields,
            _ => {
                errors.push(Diagnostic::new(
                    ErrorCode::E014,
                    "settings entry must be a table",
                ));
                continue;
            }
        };
        match parse_setting(fields, &mut warnings) {
            Ok(spec) => {
                if settings.iter().any(|s| s.key == spec.key) {
                    errors.push(Diagnostic::new(
                        ErrorCode::E014,
                        format!("duplicate setting key '{}'", spec.key),
                    ));
                } else {
                    settings.push(spec);
                }
            }
            Err(diag) => errors.push(diag),
        }
    }
    if errors.is_empty() {
        Ok((settings, warnings))
    } else {
        Err(errors)
    }
}

fn parse_setting(fields: &[Field], warnings: &mut Vec<String>) -> Result<SettingSpec, Diagnostic> {
    let mut key: Option<String> = None;
    let mut ty: Option<SettingType> = None;
    let mut default: Option<SettingValue> = None;
    let mut min: Option<f64> = None;
    let mut max: Option<f64> = None;
    let mut description: Option<String> = None;
    for field in fields {
        let Some(field_name) = field.key.as_deref() else {
            return Err(Diagnostic::new(
                ErrorCode::E014,
                "setting table entries must be keyed",
            ));
        };
        match field_name {
            "key" => match &field.value {
                Value::Str(s) if is_valid_setting_key(s) => key = Some(s.clone()),
                Value::Str(s) => {
                    return Err(Diagnostic::new(
                        ErrorCode::E014,
                        format!("setting key '{s}' must match ^[a-z][a-z0-9_]{{0,31}}$"),
                    ))
                }
                _ => {
                    return Err(Diagnostic::new(
                        ErrorCode::E014,
                        "setting.key must be a string",
                    ))
                }
            },
            "type" => match &field.value {
                Value::Str(s) => match SettingType::parse(s) {
                    Some(t) => ty = Some(t),
                    None => {
                        return Err(Diagnostic::new(
                            ErrorCode::E014,
                            format!("setting type '{s}' must be bool|int|float|string"),
                        ))
                    }
                },
                _ => {
                    return Err(Diagnostic::new(
                        ErrorCode::E014,
                        "setting.type must be a string",
                    ))
                }
            },
            "default" => default = Some(setting_value(&field.value)?),
            "min" => match numeric(&field.value) {
                Some(v) => min = Some(v),
                None => {
                    return Err(Diagnostic::new(
                        ErrorCode::E014,
                        "setting.min must be a number",
                    ))
                }
            },
            "max" => match numeric(&field.value) {
                Some(v) => max = Some(v),
                None => {
                    return Err(Diagnostic::new(
                        ErrorCode::E014,
                        "setting.max must be a number",
                    ))
                }
            },
            "description" => match as_str(&field.value) {
                Some(s) => description = Some(s.to_string()),
                None => {
                    return Err(Diagnostic::new(
                        ErrorCode::E014,
                        "setting.description must be a string",
                    ))
                }
            },
            other => warnings.push(format!(
                "unknown setting field '{other}' (ignored; see MODDING.md)"
            )),
        }
    }
    let key = key.ok_or_else(|| Diagnostic::new(ErrorCode::E014, "setting.key is required"))?;
    let ty = ty.ok_or_else(|| Diagnostic::new(ErrorCode::E014, "setting.type is required"))?;
    let default =
        default.ok_or_else(|| Diagnostic::new(ErrorCode::E014, "setting.default is required"))?;
    match (&ty, &default) {
        (SettingType::Bool, SettingValue::Bool(_))
        | (SettingType::Int, SettingValue::Int(_))
        | (SettingType::Float, SettingValue::Float(_))
        | (SettingType::String, SettingValue::String(_)) => {}
        _ => {
            return Err(Diagnostic::new(
                ErrorCode::E014,
                format!(
                    "setting '{key}' default does not match type '{}'",
                    ty.as_str()
                ),
            ))
        }
    }
    if (min.is_some() || max.is_some()) && !matches!(ty, SettingType::Int | SettingType::Float) {
        return Err(Diagnostic::new(
            ErrorCode::E014,
            format!("setting '{key}' min/max are only valid for int/float"),
        ));
    }
    if let (Some(lo), Some(hi)) = (min, max) {
        if lo > hi {
            return Err(Diagnostic::new(
                ErrorCode::E014,
                format!("setting '{key}' min {lo} is greater than max {hi}"),
            ));
        }
    }
    if let Some(value) = setting_numeric(&default) {
        if let Some(lo) = min {
            if value < lo {
                return Err(Diagnostic::new(
                    ErrorCode::E014,
                    format!("setting '{key}' default {value} is below min {lo}"),
                ));
            }
        }
        if let Some(hi) = max {
            if value > hi {
                return Err(Diagnostic::new(
                    ErrorCode::E014,
                    format!("setting '{key}' default {value} is above max {hi}"),
                ));
            }
        }
    }
    Ok(SettingSpec {
        key,
        ty,
        default,
        min,
        max,
        description,
    })
}

fn setting_value(value: &Value) -> Result<SettingValue, Diagnostic> {
    match value {
        Value::Bool(v) => Ok(SettingValue::Bool(*v)),
        Value::Int(v) => Ok(SettingValue::Int(*v)),
        Value::Float(v) => Ok(SettingValue::Float(*v)),
        Value::Str(v) => Ok(SettingValue::String(v.clone())),
        Value::Table(_) => Err(Diagnostic::new(
            ErrorCode::E014,
            "setting.default must be a scalar (bool/int/float/string)",
        )),
    }
}

fn numeric(value: &Value) -> Option<f64> {
    match value {
        Value::Int(v) => Some(*v as f64),
        Value::Float(v) => Some(*v),
        _ => None,
    }
}

fn setting_numeric(value: &SettingValue) -> Option<f64> {
    match value {
        SettingValue::Int(v) => Some(*v as f64),
        SettingValue::Float(v) => Some(*v),
        _ => None,
    }
}

fn is_valid_setting_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    if !(1..=32).contains(&bytes.len()) {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> ManifestContext {
        ManifestContext {
            core_api: 1,
            known_build_ids: vec!["gog-family-reference".to_string()],
            existing_entry_files: Some(vec!["main.lua".to_string(), "start.lua".to_string()]),
        }
    }

    #[test]
    fn parser_handles_comments_strings_and_tables() {
        let src = r#"
            -- comment
            return {
                name = "demo_mod", -- trailing comment
                version = '1.2.3',
                author = "a\tb",
                apiVersion = 1,
                dependencies = { "other", { name = "x", version = ">=1.0.0", optional = true } },
                settings = { { key = "alpha", type = "float", default = 0.8, min = 0.0, max = 1.0 } },
            }
        "#;
        let manifest = parse_manifest(src, &ctx()).expect("parses");
        assert_eq!(manifest.name, "demo_mod");
        assert_eq!(manifest.version, Version::new(1, 2, 3));
        assert_eq!(manifest.author, "a\tb");
        assert_eq!(manifest.dependencies.len(), 2);
        assert_eq!(manifest.settings[0].default, SettingValue::Float(0.8));
    }

    #[test]
    fn parser_rejects_non_table_and_syntax_errors_with_e015() {
        for src in ["return 1", "name = {}", "return { name = }"] {
            let err = parse_manifest(src, &ctx()).expect_err(src);
            assert_eq!(err.diagnostics[0].code, ErrorCode::E015);
        }
        // `return {}` is a table but fails field validation (missing required fields), not shape.
        let err = parse_manifest("return {}", &ctx()).expect_err("missing fields");
        assert!(err.diagnostics.iter().any(|d| d.code == ErrorCode::E001));
    }

    #[test]
    fn version_ordering_and_req_satisfaction() {
        assert!(Version::parse("1.2.3") < Version::parse("1.2.4"));
        assert!(Version::parse("1.9.0") < Version::parse("2.0.0"));
        // The frozen spec regex is `%d+.%d+.%d+`, so leading zeros parse (documented in README).
        assert_eq!(Version::parse("01.2.3"), Some(Version::new(1, 2, 3)));
        assert_eq!(Version::parse("1.2"), None);
        let req = VersionReq::parse(">=1.2.0").expect("valid");
        assert!(req.satisfied_by(Version::new(1, 2, 0)));
        assert!(req.satisfied_by(Version::new(2, 0, 0)));
        assert!(!req.satisfied_by(Version::new(1, 1, 9)));
        assert_eq!(VersionReq::parse("=1.2.0"), None);
    }

    #[test]
    fn path_rules() {
        assert!(validate_relative_path("main.lua").is_ok());
        assert!(validate_relative_path("sub/dir/main.lua").is_ok());
        for bad in [
            "",
            "/abs.lua",
            "C:/x.lua",
            "..\\x.lua",
            "a/../b.lua",
            "a//b.lua",
            "a:b.lua",
            "a?\u{0}",
        ] {
            assert!(
                validate_relative_path(bad).is_err(),
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn mod_name_rules() {
        assert!(validate_mod_name("hello_console").is_ok());
        assert!(validate_mod_name("a1").is_ok());
        assert!(validate_mod_name("sabse").is_err());
        assert!(validate_mod_name("SABSE").is_err());
        assert!(validate_mod_name("a").is_err());
        assert!(validate_mod_name("-ab").is_err());
        assert!(validate_mod_name("a b").is_err());
    }
}
