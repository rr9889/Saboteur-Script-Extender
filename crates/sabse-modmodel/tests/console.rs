//! Console grammar/registry/headless-file integration tests (`SABSE_PRODUCT_SPEC.md` §4).

use sabse_modmodel::console::{
    classify_line, core_commands, parse_headless_file, parse_log_level, parse_shortcut,
    tokenize_args, CommandRegistry, CommandSource, CommandSpec, ConsoleInput, ConsoleParseError,
    HandlerId, HeadlessKind, ModView, MultilineBuffer, MultilineStep, CONTINUATION_PROMPT,
    MULTILINE_END, MULTILINE_START, PROMPT,
};
use sabse_modmodel::errors::ErrorCode;
use sabse_modmodel::logfmt::LogLevel;
use sabse_modmodel::ModState;

#[test]
fn constants_match_spec() {
    assert_eq!(PROMPT, "SABSE> ");
    assert_eq!(CONTINUATION_PROMPT, "  ... ");
    assert_eq!(MULTILINE_START, "--[[");
    assert_eq!(MULTILINE_END, "]]--");
}

#[test]
fn classifies_every_console_input_form() {
    assert_eq!(classify_line("").unwrap(), ConsoleInput::Empty);
    assert_eq!(classify_line("   \t ").unwrap(), ConsoleInput::Empty);
    assert_eq!(
        classify_line("  --[[ ").unwrap(),
        ConsoleInput::MultilineStart
    );
    match classify_line("= 1 + 2").unwrap() {
        ConsoleInput::Expression { expr } => assert_eq!(expr, "1 + 2"),
        other => panic!("unexpected {other:?}"),
    }
    assert!(classify_line("=").is_err());
    match classify_line("/list blocked").unwrap() {
        ConsoleInput::Command(command) => {
            assert_eq!(command.name, "list");
            assert_eq!(command.args, vec!["blocked"]);
            assert_eq!(command.raw, "/list blocked");
        }
        other => panic!("unexpected {other:?}"),
    }
    match classify_line("  sabse.list()  ").unwrap() {
        ConsoleInput::Lua { source } => assert_eq!(source, "sabse.list()"),
        other => panic!("unexpected {other:?}"),
    }
    // `]]--` alone is Lua-ish (only meaningful inside multi-line mode); classified as Lua here.
    assert!(matches!(
        classify_line("]]--").unwrap(),
        ConsoleInput::Lua { .. }
    ));
}

#[test]
fn plain_shortcut_lines_require_slash() {
    assert!(parse_shortcut("help").is_err());
    assert!(parse_shortcut("/").is_err());
    let command = parse_shortcut("/help").unwrap();
    assert_eq!(command.name, "help");
    assert!(command.args.is_empty());
}

#[test]
fn tokenizer_quoting_and_escaping_rules() {
    assert_eq!(
        tokenize_args(r#"one "two three" 'four five'"#).unwrap(),
        vec!["one", "two three", "four five"]
    );
    assert_eq!(
        tokenize_args(r#""a \"quoted\" value""#).unwrap(),
        vec!["a \"quoted\" value"]
    );
    assert_eq!(tokenize_args(r#"'it\'s fine'"#).unwrap(), vec!["it's fine"]);
    assert_eq!(
        tokenize_args(r#""back\\slash""#).unwrap(),
        vec!["back\\slash"]
    );
    // Unknown escapes stay literal (documented; spec only defines quote/backslash escapes).
    assert_eq!(tokenize_args(r#""a\nb""#).unwrap(), vec!["a\\nb"]);
    assert!(tokenize_args("\"unterminated").is_err());
    assert!(tokenize_args("'also unterminated").is_err());
    let err = tokenize_args("\"unterminated").unwrap_err();
    assert_eq!(err.console_line(), "E: unterminated quote in command");
}

#[test]
fn multiline_buffer_lifecycle_and_abort() {
    let mut buffer = MultilineBuffer::new();
    assert!(!buffer.is_active());
    assert_eq!(buffer.feed("print(1)"), MultilineStep::Inactive);
    assert_eq!(buffer.feed("  --[[  "), MultilineStep::Started);
    assert!(buffer.is_active());
    assert_eq!(buffer.feed("local x = 1"), MultilineStep::Appended);
    assert_eq!(buffer.feed("print(x)"), MultilineStep::Appended);
    assert_eq!(
        buffer.feed("  ]]-- "),
        MultilineStep::Complete("local x = 1\nprint(x)".to_string())
    );
    assert!(!buffer.is_active());

    let mut buffer = MultilineBuffer::new();
    buffer.feed("--[[");
    buffer.feed("discard me");
    buffer.abort();
    assert!(!buffer.is_active());
    assert_eq!(buffer.feed("discard me"), MultilineStep::Inactive);
}

#[test]
fn core_command_table_is_complete_and_aliases_resolve() {
    let registry = CommandRegistry::with_core_commands();
    let expected = [
        "help", "about", "list", "enable", "disable", "reload", "reset", "bindings", "build",
        "cfg", "log", "run", "errors", "safe", "verify", "version", "quit",
    ];
    assert_eq!(registry.len(), expected.len());
    for name in expected {
        assert!(registry.lookup(name).is_some(), "missing {name}");
    }
    assert_eq!(registry.lookup("mods").unwrap().name, "list");
    assert_eq!(registry.lookup("close").unwrap().name, "quit");
    for spec in core_commands() {
        assert_eq!(spec.source, CommandSource::Core);
        assert!(spec.usage.starts_with('/'));
        assert!(!spec.help.is_empty());
    }
}

#[test]
fn registry_registration_rules_and_e021() {
    let mut registry = CommandRegistry::new();
    registry
        .register(CommandSpec::new(
            "hello",
            vec!["hi".to_string()],
            "/hello",
            "say hello",
            CommandSource::Mod("demo".into()),
            HandlerId(1),
        ))
        .unwrap();
    assert_eq!(registry.lookup("hi").unwrap().name, "hello");
    // duplicate canonical
    let err = registry
        .register(CommandSpec::new(
            "hello",
            vec![],
            "/hello",
            "x",
            CommandSource::Core,
            HandlerId(2),
        ))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::E021);
    // duplicate alias
    let err = registry
        .register(CommandSpec::new(
            "other",
            vec!["hi".to_string()],
            "/other",
            "x",
            CommandSource::Core,
            HandlerId(3),
        ))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::E021);
    // invalid names
    for bad in ["UPPER", "with space", "1ok", ""] {
        let err = registry
            .register(CommandSpec::new(
                bad,
                vec![],
                "/x",
                "x",
                CommandSource::Core,
                HandlerId(4),
            ))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::E021);
    }
    // alias colliding with a canonical name
    let mut registry = CommandRegistry::new();
    registry
        .register(CommandSpec::new(
            "a",
            vec![],
            "/a",
            "a",
            CommandSource::Core,
            HandlerId(1),
        ))
        .unwrap();
    let err = registry
        .register(CommandSpec::new(
            "b",
            vec!["a".to_string()],
            "/b",
            "b",
            CommandSource::Core,
            HandlerId(2),
        ))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::E021);
}

#[test]
fn help_rendering_is_deterministic_and_lists_every_command() {
    let registry = CommandRegistry::with_core_commands();
    let first = registry.render_help();
    let second = registry.render_help();
    assert_eq!(first, second);
    assert!(first.starts_with("SABSE console commands:"));
    for name in registry.names() {
        assert!(first.contains(&format!("/{name}")), "help missing {name}");
    }
    let line_count = first.lines().count();
    assert_eq!(line_count, registry.len() + 1);
    let help = registry.render_command_help("help").expect("help exists");
    assert!(help.starts_with("/help [command]"));
    let mod_help = registry.render_command_help("mods").expect("alias works");
    assert!(mod_help.starts_with("/list [state]"));
}

#[test]
fn nested_help_for_mod_command_mentions_owner() {
    let mut registry = CommandRegistry::with_core_commands();
    registry
        .register(CommandSpec::new(
            "demo.tick",
            vec![],
            "/demo.tick",
            "demo command",
            CommandSource::Mod("demo".into()),
            HandlerId(42),
        ))
        .unwrap();
    let help = registry.render_command_help("demo.tick").unwrap();
    assert!(help.contains("[provided by mod:demo]"));
}

#[test]
fn unknown_command_message_is_exact() {
    assert_eq!(
        CommandRegistry::unknown_command_message("nope"),
        "E: unknown command '/nope' (try /help)"
    );
    assert_eq!(
        CommandRegistry::unknown_command_message("bad\nname"),
        "E: unknown command '/bad\\nname' (try /help)"
    );
}

#[test]
fn headless_files_are_line_based_with_comments() {
    let text = "\
# headless command file
/help

/version
-- a comment line
=1+1
print(\"hi\")
";
    let entries = parse_headless_file(text).unwrap();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].line, 2);
    assert_eq!(entries[0].kind, HeadlessKind::Command);
    assert_eq!(entries[0].command.as_ref().unwrap().name, "help");
    assert_eq!(entries[1].line, 4);
    assert_eq!(entries[1].kind, HeadlessKind::Command);
    assert_eq!(entries[2].line, 6);
    assert_eq!(entries[2].kind, HeadlessKind::Expression);
    assert_eq!(entries[2].raw, "1+1");
    assert_eq!(entries[3].line, 7);
    assert_eq!(entries[3].kind, HeadlessKind::Lua);
}

#[test]
fn headless_rejects_multiline_and_reports_line_numbers() {
    let err = parse_headless_file("--[[\nprint(1)\n]]--\n").unwrap_err();
    assert_eq!(err.line, Some(1));
    assert!(err.message.contains("multiline"));
    let err = parse_headless_file("/help\n/unterminated \"quote\n").unwrap_err();
    assert_eq!(err.line, Some(2));
    assert!(err.console_line().starts_with("E: "));
    let raw_error = ConsoleParseError::new("bad").at_line(7);
    assert_eq!(raw_error.console_line(), "E: bad");
    assert_eq!(raw_error.to_string(), "line 7: bad");
}

#[test]
fn command_prechecks_map_to_spec_error_codes() {
    let active = ModView {
        name: "ok".into(),
        state: ModState::Active,
        locked: false,
    };
    assert!(sabse_modmodel::console::enable_precheck(&active).is_ok());
    assert!(sabse_modmodel::console::reload_precheck(&active).is_ok());
    let blocked = ModView {
        name: "blocked".into(),
        state: ModState::Blocked,
        locked: false,
    };
    assert_eq!(
        sabse_modmodel::console::enable_precheck(&blocked)
            .unwrap_err()
            .code,
        ErrorCode::E031
    );
    assert_eq!(
        sabse_modmodel::console::reload_precheck(&blocked)
            .unwrap_err()
            .code,
        ErrorCode::E033
    );
    let locked = ModView {
        name: "locked".into(),
        state: ModState::DisabledSession,
        locked: true,
    };
    assert_eq!(
        sabse_modmodel::console::enable_precheck(&locked)
            .unwrap_err()
            .code,
        ErrorCode::E032
    );
    let mods = vec![active];
    assert!(sabse_modmodel::console::require_mod("ok", &mods).is_ok());
    assert_eq!(
        sabse_modmodel::console::require_mod("missing", &mods)
            .unwrap_err()
            .code,
        ErrorCode::E030
    );
}

#[test]
fn log_level_argument_parsing_is_e036() {
    for (input, level) in [
        ("trace", LogLevel::Trace),
        ("DEBUG", LogLevel::Debug),
        ("info", LogLevel::Info),
        ("warn", LogLevel::Warn),
        ("error", LogLevel::Error),
        ("fatal", LogLevel::Fatal),
    ] {
        assert_eq!(parse_log_level(input).unwrap(), level);
    }
    let err = parse_log_level("verbose").unwrap_err();
    assert_eq!(err.code, ErrorCode::E036);
    assert!(err.message.contains("trace|debug|info|warn|error|fatal"));
}
