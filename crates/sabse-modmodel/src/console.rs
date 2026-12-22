//! Console grammar, command registry, help rendering and headless command files
//! (product spec §4.1–§4.5).
//!
//! Normative grammar modelled here (spec §4.2):
//! 1. trim ASCII whitespace; an empty line is ignored;
//! 2. a line that is exactly `--[[` starts multiline mode until a line that is exactly `]]--`;
//! 3. a first non-space `=` means expression mode (`return <rest>`);
//! 4. a first non-space `/` means a shortcut command; tokens separated by spaces, each token may be
//!    wrapped in `"` or `'`, with `\"` / `\'` / `\\` escapes inside; no shell expansion;
//! 5. anything else is a Lua statement chunk (the core executes it in the console environment).
//!
//! This module does not execute Lua and does not own the console window: it classifies/parses input,
//! keeps the command registry (core + mod commands), renders help, and parses headless command files.
//! Execution and output routing stay in `sabse-core`.

use std::collections::BTreeMap;
use std::fmt;

use crate::errors::{sanitize_for_line, Diagnostic, ErrorCode};
use crate::logfmt::LogLevel;
use crate::ModState;

/// Interactive prompt (spec §4.1).
pub const PROMPT: &str = "SABSE> ";
/// Continuation prompt for multiline chunks.
pub const CONTINUATION_PROMPT: &str = "  ... ";
/// Multiline chunk start marker, exact line after trimming (spec §4.2 rule 2).
pub const MULTILINE_START: &str = "--[[";
/// Multiline chunk end marker, exact line after trimming.
pub const MULTILINE_END: &str = "]]--";

/// A parsing/grammar error with the exact console-facing text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleParseError {
    /// Message without the `E: ` prefix.
    pub message: String,
    /// 1-based line number when the input came from a file.
    pub line: Option<usize>,
}

impl ConsoleParseError {
    /// Construct a console parse error.
    pub fn new(message: impl Into<String>) -> Self {
        ConsoleParseError {
            message: message.into(),
            line: None,
        }
    }

    /// Attach a 1-based line number.
    pub fn at_line(mut self, line: usize) -> Self {
        self.line = Some(line);
        self
    }

    /// The console-facing line: `E: <message>` (spec §4.2 errors print `E: <msg>`).
    pub fn console_line(&self) -> String {
        format!("E: {}", self.message)
    }
}

impl fmt::Display for ConsoleParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "line {line}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ConsoleParseError {}

/// The tokenizer output for a shortcut command (`/name arg1 "arg two"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutCommand {
    /// Command name without the leading `/`.
    pub name: String,
    /// Unquoted/unescaped arguments in order.
    pub args: Vec<String>,
    /// The trimmed original line (for `[console] > <line>` logging).
    pub raw: String,
}

/// A classified console input line (before execution).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsoleInput {
    /// Empty/whitespace-only line: ignore.
    Empty,
    /// Exact `--[[` line: enter multiline mode.
    MultilineStart,
    /// Exact `]]--` line while in multiline mode: end multiline mode.
    MultilineEnd,
    /// `= expr`: evaluate `return <expr>`.
    Expression {
        /// The expression source after `=`.
        expr: String,
    },
    /// `/command args...`.
    Command(ShortcutCommand),
    /// Anything else: a Lua statement chunk, returned trimmed.
    Lua {
        /// The chunk source (trimmed).
        source: String,
    },
}

/// Classify one console input line per spec §4.2 rules 1–5.
pub fn classify_line(line: &str) -> Result<ConsoleInput, ConsoleParseError> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(ConsoleInput::Empty);
    }
    if trimmed == MULTILINE_START {
        return Ok(ConsoleInput::MultilineStart);
    }
    let Some(first) = trimmed.chars().next() else {
        return Ok(ConsoleInput::Empty);
    };
    if first == '=' {
        let expr = trimmed[first.len_utf8()..].trim_start().to_string();
        if expr.is_empty() {
            return Err(ConsoleParseError::new(
                "expression mode needs an expression after '='",
            ));
        }
        return Ok(ConsoleInput::Expression { expr });
    }
    if first == '/' {
        return Ok(ConsoleInput::Command(parse_shortcut(trimmed)?));
    }
    Ok(ConsoleInput::Lua {
        source: trimmed.to_string(),
    })
}

/// Parse a `/` shortcut line into a [`ShortcutCommand`] (spec §4.2 rule 4).
pub fn parse_shortcut(line: &str) -> Result<ShortcutCommand, ConsoleParseError> {
    let trimmed = line.trim();
    let Some(rest) = trimmed.strip_prefix('/') else {
        return Err(ConsoleParseError::new("command lines must start with '/'"));
    };
    let raw = trimmed.to_string();
    let mut tokens = tokenize_args(rest)?;
    if tokens.is_empty() {
        return Err(ConsoleParseError::new(
            "empty command: type /help for a list",
        ));
    }
    let name = tokens.remove(0);
    if name.is_empty() {
        return Err(ConsoleParseError::new("empty command name"));
    }
    Ok(ShortcutCommand {
        name,
        args: tokens,
        raw,
    })
}

/// Tokenize shortcut-command arguments: whitespace-separated, `"…"`/`'…'` quoting with
/// `\"`, `\'` and `\\` escapes. No shell expansion, no environment substitution.
pub fn tokenize_args(input: &str) -> Result<Vec<String>, ConsoleParseError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            ' ' | '\t' | '\r' | '\n' => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            '"' | '\'' => {
                in_token = true;
                let quote = ch;
                let mut closed = false;
                while let Some(next) = chars.next() {
                    if next == quote {
                        closed = true;
                        break;
                    }
                    if next == '\\' {
                        match chars.peek().copied() {
                            Some(escaped) if escaped == quote || escaped == '\\' => {
                                chars.next();
                                current.push(escaped);
                            }
                            _ => current.push('\\'),
                        }
                    } else {
                        current.push(next);
                    }
                }
                if !closed {
                    return Err(ConsoleParseError::new("unterminated quote in command"));
                }
            }
            _ => {
                in_token = true;
                current.push(ch);
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

/// Multiline chunk accumulator (`--[[` … `]]--`, spec §4.2 rule 2). Esc aborts.
#[derive(Clone, Debug, Default)]
pub struct MultilineBuffer {
    active: bool,
    lines: Vec<String>,
    started_line: Option<usize>,
}

/// Result of feeding one line to a [`MultilineBuffer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MultilineStep {
    /// Started multiline mode from this line.
    Started,
    /// Line appended; still accumulating.
    Appended,
    /// End marker seen: the returned chunk is complete (lines joined with `\n`).
    Complete(String),
    /// Line ignored (buffer inactive and line was not a start marker).
    Inactive,
}

impl MultilineBuffer {
    /// Fresh inactive buffer.
    pub fn new() -> Self {
        Self::default()
    }

    /// True while accumulating.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// 1-based line number where the chunk started (for command files/logs).
    pub fn started_line(&self) -> Option<usize> {
        self.started_line
    }

    /// Feed one raw line.
    pub fn feed(&mut self, line: &str) -> MultilineStep {
        let trimmed = line.trim();
        if !self.active {
            if trimmed == MULTILINE_START {
                self.active = true;
                self.lines.clear();
                return MultilineStep::Started;
            }
            return MultilineStep::Inactive;
        }
        if trimmed == MULTILINE_END {
            self.active = false;
            let chunk = self.lines.join("\n");
            self.lines.clear();
            return MultilineStep::Complete(chunk);
        }
        self.lines.push(line.to_string());
        MultilineStep::Appended
    }

    /// Abort the current chunk (Esc).
    pub fn abort(&mut self) {
        self.active = false;
        self.lines.clear();
    }
}

/// Stable identifier of a command handler in the core (opaque to the model).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HandlerId(pub u32);

/// Who registered a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandSource {
    /// SABSE core command.
    Core,
    /// Command contributed by a mod (name of the mod).
    Mod(String),
}

impl CommandSource {
    /// Stable token for logs (`core` / `mod:<name>`).
    pub fn as_str(&self) -> String {
        match self {
            CommandSource::Core => "core".to_string(),
            CommandSource::Mod(name) => format!("mod:{}", sanitize_for_line(name)),
        }
    }
}

/// One registered console command (core or mod).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    /// Canonical name (without `/`).
    pub name: String,
    /// Extra names that resolve to this command.
    pub aliases: Vec<String>,
    /// Usage string, e.g. `/enable <mod>`.
    pub usage: String,
    /// One-line help.
    pub help: String,
    /// Who owns it.
    pub source: CommandSource,
    /// Core handler id (opaque).
    pub handler: HandlerId,
}

impl CommandSpec {
    /// Construct a command spec.
    pub fn new(
        name: impl Into<String>,
        aliases: Vec<String>,
        usage: impl Into<String>,
        help: impl Into<String>,
        source: CommandSource,
        handler: HandlerId,
    ) -> Self {
        CommandSpec {
            name: name.into(),
            aliases,
            usage: usage.into(),
            help: help.into(),
            source,
            handler,
        }
    }
}

/// Command-name character rules: a lowercase letter first, then `[a-z0-9_.-]` (keeps `/` commands and
/// mod-namespaced commands unambiguous and shell-like).
pub fn is_valid_command_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' || c == '.')
}

/// The command registry (canonical names + aliases, deterministic).
#[derive(Clone, Debug, Default)]
pub struct CommandRegistry {
    commands: BTreeMap<String, CommandSpec>,
    aliases: BTreeMap<String, String>,
}

impl CommandRegistry {
    /// Empty registry (no core commands).
    pub fn new() -> Self {
        Self::default()
    }

    /// Registry pre-populated with the complete v0.1 `sabse.*` command set (spec §4.3).
    pub fn with_core_commands() -> Self {
        let mut registry = Self::new();
        for spec in core_commands() {
            registry
                .register(spec)
                .expect("core command table is internally consistent");
        }
        registry
    }

    /// Register a command. Fails with E021 when the canonical name or an alias is already taken.
    pub fn register(&mut self, spec: CommandSpec) -> Result<(), Diagnostic> {
        if !is_valid_command_name(&spec.name) {
            return Err(Diagnostic::new(
                ErrorCode::E021,
                format!("invalid command name '{}'", spec.name),
            ));
        }
        if self.commands.contains_key(&spec.name) || self.aliases.contains_key(&spec.name) {
            return Err(Diagnostic::new(
                ErrorCode::E021,
                format!(
                    "command '{}' is already registered",
                    sanitize_for_line(&spec.name)
                ),
            ));
        }
        for alias in &spec.aliases {
            if !is_valid_command_name(alias) {
                return Err(Diagnostic::new(
                    ErrorCode::E021,
                    format!("invalid command alias '{}'", alias),
                ));
            }
            if self.commands.contains_key(alias) || self.aliases.contains_key(alias) {
                return Err(Diagnostic::new(
                    ErrorCode::E021,
                    format!("command alias '{}' is already registered", alias),
                ));
            }
        }
        for alias in &spec.aliases {
            self.aliases.insert(alias.clone(), spec.name.clone());
        }
        self.commands.insert(spec.name.clone(), spec);
        Ok(())
    }

    /// Look up a command by canonical name or alias.
    pub fn lookup(&self, name: &str) -> Option<&CommandSpec> {
        if let Some(spec) = self.commands.get(name) {
            return Some(spec);
        }
        self.aliases
            .get(name)
            .and_then(|canonical| self.commands.get(canonical))
    }

    /// Canonical command names in byte order.
    pub fn names(&self) -> Vec<&str> {
        self.commands.keys().map(String::as_str).collect()
    }

    /// Number of registered commands (aliases excluded).
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// True when no command is registered.
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// The exact unknown-command console line (spec §4.2 rule 4):
    /// `E: unknown command '/x' (try /help)`.
    pub fn unknown_command_message(name: &str) -> String {
        format!(
            "E: unknown command '/{}' (try /help)",
            sanitize_for_line(name)
        )
    }

    /// Render one command's help (usage + description + source).
    pub fn render_command_help(&self, name: &str) -> Option<String> {
        let spec = self.lookup(name)?;
        let mut out = format!("{} — {}", spec.usage, spec.help);
        if !spec.aliases.is_empty() {
            out.push_str(&format!(
                " (aliases: {})",
                spec.aliases
                    .iter()
                    .map(|a| format!("/{a}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if let CommandSource::Mod(owner) = &spec.source {
            out.push_str(&format!(" [provided by mod:{}]", sanitize_for_line(owner)));
        }
        Some(out)
    }

    /// Render the full `/help` listing: deterministic sorted table, one line per command.
    pub fn render_help(&self) -> String {
        let mut lines: Vec<(String, String)> = self
            .commands
            .values()
            .map(|spec| (spec.usage.clone(), spec.help.clone()))
            .collect();
        lines.sort();
        let width = lines
            .iter()
            .map(|(usage, _)| usage.len())
            .max()
            .unwrap_or(0);
        let mut out = String::from("SABSE console commands:");
        for (usage, help) in lines {
            out.push('\n');
            out.push_str("  ");
            out.push_str(&usage);
            for _ in usage.len()..width {
                out.push(' ');
            }
            out.push_str("  ");
            out.push_str(&help);
        }
        out
    }
}

/// The complete v0.1 `sabse.*`/`/` command table (spec §4.3; canonical names, aliases as specified).
pub fn core_commands() -> Vec<CommandSpec> {
    fn core(handler: u32, name: &str, aliases: &[&str], usage: &str, help: &str) -> CommandSpec {
        CommandSpec::new(
            name,
            aliases.iter().map(|a| (*a).to_string()).collect(),
            usage,
            help,
            CommandSource::Core,
            HandlerId(handler),
        )
    }
    vec![
        core(
            1,
            "help",
            &[],
            "/help [command]",
            "list commands or one command's help",
        ),
        core(
            2,
            "about",
            &[],
            "/about",
            "print SABSE build, loader, Lua and mod state",
        ),
        core(
            3,
            "list",
            &["mods"],
            "/list [state]",
            "list mods with state, order, priority, deps",
        ),
        core(
            4,
            "enable",
            &[],
            "/enable [--force] <mod>",
            "enable a manual/disabled mod (once; --force clears the lock)",
        ),
        core(
            5,
            "disable",
            &[],
            "/disable <mod>",
            "disable a mod for this session (not unloaded)",
        ),
        core(
            6,
            "reload",
            &[],
            "/reload <mod>",
            "re-run the mod entry in a fresh environment",
        ),
        core(
            7,
            "reset",
            &[],
            "/reset",
            "reset console state only (never the engine VM)",
        ),
        core(
            8,
            "bindings",
            &[],
            "/bindings [pattern]",
            "list engine bindings from SABSE's generated map",
        ),
        core(
            9,
            "build",
            &[],
            "/build",
            "print the build key, tier and signature-probe summary",
        ),
        core(
            10,
            "cfg",
            &[],
            "/cfg <mod> [key [value]]",
            "get/set a per-mod config value",
        ),
        core(11, "log", &[], "/log <level>", "set the runtime log level"),
        core(
            12,
            "run",
            &[],
            "/run <file>",
            "execute a Lua file from SABSE/run/ in the console env",
        ),
        core(
            13,
            "errors",
            &[],
            "/errors [count]",
            "show the most recent error records",
        ),
        core(
            14,
            "safe",
            &[],
            "/safe [on|off]",
            "set the safe-mode flag for the next launch",
        ),
        core(
            15,
            "verify",
            &[],
            "/verify",
            "verify SABSE's own files against the install manifest",
        ),
        core(16, "version", &[], "/version", "print core and API version"),
        core(
            17,
            "quit",
            &["close"],
            "/quit",
            "close the console window (does not quit the game)",
        ),
    ]
}

/// One classified line from a headless command file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessEntry {
    /// 1-based source line.
    pub line: usize,
    /// Classified kind (`Command`/`Expression`/`Lua`; never `Empty`/multiline).
    pub kind: HeadlessKind,
    /// Trimmed raw line.
    pub raw: String,
    /// Parsed command for `kind == Command`.
    pub command: Option<ShortcutCommand>,
}

/// Kind of a headless entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadlessKind {
    /// `/command args`.
    Command,
    /// `= expr`.
    Expression,
    /// Lua statement chunk.
    Lua,
}

/// Parse a headless command file (spec §4.5): line-based, one command per line, `#`/`--` comment lines,
/// no multiline chunks. Blank lines and comment lines are skipped.
pub fn parse_headless_file(text: &str) -> Result<Vec<HeadlessEntry>, ConsoleParseError> {
    let mut entries = Vec::new();
    for (index, raw_line) in text.lines().enumerate() {
        let line_number = index + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == MULTILINE_START || trimmed == MULTILINE_END {
            return Err(ConsoleParseError::new(
                "multiline chunks are not supported in command files (one command per line)",
            )
            .at_line(line_number));
        }
        if trimmed.starts_with('#') || trimmed.starts_with("--") {
            continue;
        }
        let input = classify_line(trimmed).map_err(|e| e.at_line(line_number))?;
        match input {
            ConsoleInput::Empty => continue,
            ConsoleInput::MultilineStart | ConsoleInput::MultilineEnd => {
                unreachable!("handled above")
            }
            ConsoleInput::Command(command) => entries.push(HeadlessEntry {
                line: line_number,
                kind: HeadlessKind::Command,
                raw: trimmed.to_string(),
                command: Some(command),
            }),
            ConsoleInput::Expression { expr } => entries.push(HeadlessEntry {
                line: line_number,
                kind: HeadlessKind::Expression,
                raw: expr,
                command: None,
            }),
            ConsoleInput::Lua { source } => entries.push(HeadlessEntry {
                line: line_number,
                kind: HeadlessKind::Lua,
                raw: source,
                command: None,
            }),
        }
    }
    Ok(entries)
}

/// A mod as the console sees it (state + lock), for command pre-checks without the mod manager.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModView {
    /// Mod name.
    pub name: String,
    /// Lifecycle state.
    pub state: ModState,
    /// True when the error budget locked re-enabling.
    pub locked: bool,
}

/// Look up a mod by name for `/enable` `/disable` `/reload` `/cfg` (E030 unknown mod).
pub fn require_mod<'a>(name: &str, mods: &'a [ModView]) -> Result<&'a ModView, Diagnostic> {
    mods.iter().find(|m| m.name == name).ok_or_else(|| {
        Diagnostic::new(
            ErrorCode::E030,
            format!("unknown mod '{}'", sanitize_for_line(name)),
        )
    })
}

/// Pre-check `/enable`: locked → E032, blocked-ish states → E031; otherwise OK.
pub fn enable_precheck(view: &ModView) -> Result<(), Diagnostic> {
    if view.locked {
        return Err(Diagnostic::new(
            ErrorCode::E032,
            format!(
                "mod '{}' is locked (re-enable limit reached; use /enable --force or restart)",
                sanitize_for_line(&view.name)
            ),
        ));
    }
    match view.state {
        ModState::Blocked | ModState::Rejected | ModState::Error => Err(Diagnostic::new(
            ErrorCode::E031,
            format!(
                "mod '{}' is {} and cannot be enabled",
                sanitize_for_line(&view.name),
                view.state.as_str()
            ),
        )),
        _ => Ok(()),
    }
}

/// Pre-check `/reload`: only an active mod can be reloaded (E033 otherwise).
pub fn reload_precheck(view: &ModView) -> Result<(), Diagnostic> {
    if view.state == ModState::Active {
        Ok(())
    } else {
        Err(Diagnostic::new(
            ErrorCode::E033,
            format!(
                "mod '{}' is not active (state: {})",
                sanitize_for_line(&view.name),
                view.state.as_str()
            ),
        ))
    }
}

/// Parse a `/log` level argument (E036 bad log level).
pub fn parse_log_level(argument: &str) -> Result<LogLevel, Diagnostic> {
    LogLevel::parse(argument).ok_or_else(|| {
        Diagnostic::new(
            ErrorCode::E036,
            format!(
                "unknown log level '{}' (expected trace|debug|info|warn|error|fatal)",
                sanitize_for_line(argument)
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_input_forms() {
        assert_eq!(classify_line("   ").unwrap(), ConsoleInput::Empty);
        assert_eq!(
            classify_line(" --[[").unwrap(),
            ConsoleInput::MultilineStart
        );
        match classify_line("=1+1").unwrap() {
            ConsoleInput::Expression { expr } => assert_eq!(expr, "1+1"),
            other => panic!("unexpected {other:?}"),
        }
        match classify_line("/help me").unwrap() {
            ConsoleInput::Command(cmd) => {
                assert_eq!(cmd.name, "help");
                assert_eq!(cmd.args, vec!["me"]);
            }
            other => panic!("unexpected {other:?}"),
        }
        match classify_line("print(1)").unwrap() {
            ConsoleInput::Lua { source } => assert_eq!(source, "print(1)"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn tokenizer_quotes_and_escapes() {
        assert_eq!(
            tokenize_args(r#"a "b c" 'd e' f"#).unwrap(),
            vec!["a", "b c", "d e", "f"]
        );
        assert_eq!(
            tokenize_args(r#""a \"quoted\" word" x"#).unwrap(),
            vec!["a \"quoted\" word", "x"]
        );
        assert_eq!(tokenize_args(r#"'it\'s'"#).unwrap(), vec!["it's"]);
        assert!(tokenize_args("\"unterminated").is_err());
        assert_eq!(tokenize_args("").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn multiline_buffer_assembles_chunks() {
        let mut buffer = MultilineBuffer::new();
        assert_eq!(buffer.feed("--[["), MultilineStep::Started);
        assert_eq!(buffer.feed("print(1)"), MultilineStep::Appended);
        assert_eq!(buffer.feed("print(2)"), MultilineStep::Appended);
        assert_eq!(
            buffer.feed("  ]]--  "),
            MultilineStep::Complete("print(1)\nprint(2)".to_string())
        );
        assert!(!buffer.is_active());
    }

    #[test]
    fn core_registry_has_all_spec_commands_and_aliases() {
        let registry = CommandRegistry::with_core_commands();
        for name in [
            "help", "about", "list", "enable", "disable", "reload", "reset", "bindings", "build",
            "cfg", "log", "run", "errors", "safe", "verify", "version", "quit",
        ] {
            assert!(
                registry.lookup(name).is_some(),
                "missing core command {name}"
            );
        }
        assert_eq!(registry.lookup("mods").unwrap().name, "list");
        assert_eq!(registry.lookup("close").unwrap().name, "quit");
        assert_eq!(registry.len(), 17);
    }

    #[test]
    fn duplicate_registration_is_e021() {
        let mut registry = CommandRegistry::new();
        registry
            .register(CommandSpec::new(
                "hello",
                vec![],
                "/hello",
                "hi",
                CommandSource::Mod("m".into()),
                HandlerId(1),
            ))
            .unwrap();
        let err = registry
            .register(CommandSpec::new(
                "hello",
                vec![],
                "/hello",
                "again",
                CommandSource::Mod("n".into()),
                HandlerId(2),
            ))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::E021);
    }

    #[test]
    fn headless_file_parser() {
        let text = "# comment\n/help\n\n-- also comment\n=1+1\nprint(1)\n";
        let entries = parse_headless_file(text).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].line, 2);
        assert_eq!(entries[0].kind, HeadlessKind::Command);
        assert_eq!(entries[1].kind, HeadlessKind::Expression);
        assert_eq!(entries[2].kind, HeadlessKind::Lua);
        assert!(parse_headless_file("--[[").is_err());
    }

    #[test]
    fn command_prechecks_use_coded_errors() {
        let view = ModView {
            name: "x".into(),
            state: ModState::Blocked,
            locked: false,
        };
        assert_eq!(enable_precheck(&view).unwrap_err().code, ErrorCode::E031);
        let locked = ModView {
            name: "x".into(),
            state: ModState::DisabledSession,
            locked: true,
        };
        assert_eq!(enable_precheck(&locked).unwrap_err().code, ErrorCode::E032);
        assert!(reload_precheck(&view).is_err());
        assert_eq!(require_mod("nope", &[]).unwrap_err().code, ErrorCode::E030);
        assert_eq!(parse_log_level("warn").unwrap(), LogLevel::Warn);
        assert_eq!(
            parse_log_level("verbose").unwrap_err().code,
            ErrorCode::E036
        );
    }
}
