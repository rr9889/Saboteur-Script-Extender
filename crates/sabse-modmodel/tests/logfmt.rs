//! Log-format, safe-mode, about-report and error-register integration tests (`SABSE_PRODUCT_SPEC.md` §5,
//! Appendix A).

use sabse_modmodel::errors::{rejection_message, Diagnostic, ErrorCode};
use sabse_modmodel::logfmt::{
    crash_count_after_clean_detach, evaluate_start, mod_line, mod_message_prefix,
    session_mods_line, verify_mismatch, AboutReport, BuildTier, CrashBreadcrumb, LogComponent,
    LogLevel, LogLine, LogTimestamp, SafeModeConfig, SafeModeReason, MAX_LOG_LINE_BYTES,
    SABSE_PREFIX, SESSION_HEADER, TRUNCATION_MARKER,
};

fn ts() -> LogTimestamp {
    LogTimestamp::new(2026, 11, 10, 2, 41, 28, 123)
}

#[test]
fn golden_line_formats_for_every_level() {
    let cases = [
        (LogLevel::Trace, "TRACE"),
        (LogLevel::Debug, "DEBUG"),
        (LogLevel::Info, "INFO "),
        (LogLevel::Warn, "WARN "),
        (LogLevel::Error, "ERROR"),
        (LogLevel::Fatal, "FATAL"),
    ];
    for (level, padded) in cases {
        let line = LogLine::new(ts(), level, LogComponent::Core, "message");
        assert_eq!(
            line.format(),
            format!("2026-11-10 02:41:28.123 [{padded}] [core] message")
        );
    }
    let fatal = LogLine::new(ts(), LogLevel::Fatal, LogComponent::Safety, "boom");
    assert_eq!(
        fatal.format(),
        "2026-11-10 02:41:28.123 [FATAL] [safety] boom"
    );
}

#[test]
fn timestamp_pads_all_fields() {
    let ts = LogTimestamp::new(2026, 1, 2, 3, 4, 5, 6);
    assert_eq!(ts.format(), "2026-01-02 03:04:05.006");
    assert_eq!(
        LogLine::new(ts, LogLevel::Info, LogComponent::Core, "").format(),
        "2026-01-02 03:04:05.006 [INFO ] [core] "
    );
}

#[test]
fn all_components_render_lowercase_tokens() {
    for component in LogComponent::ALL {
        let line = LogLine::new(ts(), LogLevel::Info, component, "x");
        let text = line.format();
        assert!(
            text.contains(&format!("[{}]", component.as_str())),
            "{text}"
        );
        assert_eq!(LogComponent::parse(component.as_str()), Some(component));
    }
    assert_eq!(LogComponent::parse("nope"), None);
}

#[test]
fn newlines_and_control_chars_are_escaped_to_single_line() {
    let line = LogLine::new(ts(), LogLevel::Warn, LogComponent::Mods, "a\nb\r\tc\u{1}");
    let text = line.format();
    assert!(!text.contains('\n'));
    assert!(!text.contains('\r'));
    assert!(text.ends_with("a\\nb\\r\\tc"));
}

#[test]
fn overlong_lines_are_capped_and_marked() {
    let long = "y".repeat(MAX_LOG_LINE_BYTES * 3);
    let text = LogLine::new(ts(), LogLevel::Info, LogComponent::Vm, &long).format();
    assert!(text.len() <= MAX_LOG_LINE_BYTES, "len {}", text.len());
    assert!(text.ends_with(TRUNCATION_MARKER));
    // A message exactly at the boundary is not truncated.
    let prefix = format!("{} [INFO ] [core] ", ts().format());
    let exact = "z".repeat(MAX_LOG_LINE_BYTES - prefix.len());
    let text = LogLine::new(ts(), LogLevel::Info, LogComponent::Core, &exact).format();
    assert_eq!(text.len(), MAX_LOG_LINE_BYTES);
    assert!(!text.contains(TRUNCATION_MARKER));
}

#[test]
fn mod_prefixes_and_session_header() {
    assert_eq!(mod_message_prefix("hello"), "[mod:hello]");
    assert_eq!(mod_line("hello", "ready"), "[mod:hello] ready");
    assert_eq!(SABSE_PREFIX, "[sabse]");
    assert_eq!(SESSION_HEADER, "=== SABSE session ===");
    assert_eq!(
        session_mods_line(5, 4, 1, 0, &["a", "b", "c"]),
        "mods: 5 validated, 4 active, 1 blocked, 0 rejected; order a,b,c"
    );
    assert_eq!(
        session_mods_line(0, 0, 0, 0, &[]),
        "mods: 0 validated, 0 active, 0 blocked, 0 rejected; order (none)"
    );
}

#[test]
fn safe_mode_state_machine_boundaries() {
    let config = SafeModeConfig::default();
    assert_eq!(config.auto_safe_after, 2);

    // clean previous session: normal, counter reset
    let clean = evaluate_start(false, 9, None, config);
    assert!(!clean.safe_mode);
    assert_eq!(clean.reason, None);
    assert_eq!(clean.crash_count, 0);
    assert_eq!(clean.warning, None);

    // first unclean session: crash detected, warning, no safe mode
    let first = evaluate_start(true, 0, None, config);
    assert!(!first.safe_mode);
    assert_eq!(first.crash_count, 1);
    assert!(first
        .warning
        .as_deref()
        .unwrap()
        .contains("unclean session #1"));

    // second unclean session: safe mode, counter 2
    let second = evaluate_start(true, 1, None, config);
    assert!(second.safe_mode);
    assert_eq!(
        second.reason,
        Some(SafeModeReason::UncleanSession { crash_count: 2 })
    );
    assert_eq!(second.reason.as_ref().unwrap().text(), "unclean session #2");

    // threshold 3 is honoured for a custom config
    let config3 = SafeModeConfig::new(3);
    let second_of_three = evaluate_start(true, 1, None, config3);
    assert!(!second_of_three.safe_mode);
    let third_of_three = evaluate_start(true, 2, None, config3);
    assert!(third_of_three.safe_mode);

    // external requests win regardless of clean state
    for reason in [
        SafeModeReason::FlagFile,
        SafeModeReason::Config,
        SafeModeReason::CommandLine,
    ] {
        let decision = evaluate_start(false, 0, Some(reason.clone()), config);
        assert!(decision.safe_mode);
        assert_eq!(decision.reason, Some(reason));
    }
    assert_eq!(crash_count_after_clean_detach(), 0);
    assert_eq!(SafeModeConfig::new(0).auto_safe_after, 1);
}

#[test]
fn about_report_renders_stable_seven_lines() {
    let report = AboutReport {
        core_version: "0.1.0-m0".into(),
        api_version: 1,
        build_id: "7c722494".into(),
        tier: BuildTier::Degraded,
        catalog_version: 1,
        exe_path: "C:/Saboteur/The Saboteur/Saboteur.exe".into(),
        exe_file_version: "1.0.0.1".into(),
        exe_sha256: "abc123".into(),
        pe_timestamp: "0x4b22c67e".into(),
        pe_size_of_image: "0x123ca40".into(),
        pe_entry: "0x6f96e7".into(),
        laa: false,
        secu: true,
        loader: "Ultimate ASI Loader 9.7.4".into(),
        asi_plugins: 2,
        sab_asi_present: false,
        lua_pointer: "0x0a6b16e0".into(),
        lua_state: "ok".into(),
        lua_functions_resolved: 8,
        lua_functions_needed: 9,
        mods_active: 1,
        mods_total: 2,
        mods_blocked: 1,
        mods_rejected: 0,
        mods_disabled: 0,
        config_path: "SABSE/sabse.ini".into(),
        log_path: "SABSE/logs/sabse.log".into(),
        safe_mode: true,
        crash_count: 2,
        pid: 4242,
        uptime_s: 60,
        frame: 9001,
        budget_on: false,
    };
    let text = report.render();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 7);
    assert_eq!(
        lines[0],
        "SABSE 0.1.0-m0 (api 1) — build 7c722494 [DEGRADED] catalog 1"
    );
    assert_eq!(
        lines[1],
        "exe      C:/Saboteur/The Saboteur/Saboteur.exe | 1.0.0.1 | sha256 abc123 | pe 0x4b22c67e 0x123ca40 0x6f96e7 laa=0 secu=1"
    );
    assert_eq!(
        lines[2],
        "loader   Ultimate ASI Loader 9.7.4 | asi 2 | known: sab_asi.asi=absent"
    );
    assert_eq!(
        lines[3],
        "lua      L=0x0a6b16e0 | state=ok | fns 8/9 resolved"
    );
    assert_eq!(
        lines[4],
        "mods     1/2 active | blocked 1 | rejected 0 | disabled 0"
    );
    assert_eq!(
        lines[5],
        "config   SABSE/sabse.ini | log SABSE/logs/sabse.log | safe-mode 1 | crash-count 2"
    );
    assert_eq!(
        lines[6],
        "runtime  pid 4242 | x86 | uptime 60 | frame 9001 | budget off"
    );
    assert_eq!(BuildTier::Supported.as_str(), "SUPPORTED");
    assert_eq!(BuildTier::Refused.as_str(), "REFUSED");
}

#[test]
fn breadcrumb_json_schema() {
    let crumb = CrashBreadcrumb {
        timestamp: "2026-11-10T02:41:28.123-05:00".into(),
        session: "session-uuid".into(),
        module: Some("mission_timer".into()),
        phase: "event:tick".into(),
        event: Some("tick".into()),
        last_command: Some("sabse.list()".into()),
        order_index: Some(7),
        frame: 12_345,
        lua_top_before: 3,
        budget_left: 19_980_000,
    };
    let expected = "{\"ts\":\"2026-11-10T02:41:28.123-05:00\",\"session\":\"session-uuid\",\"mod\":\"mission_timer\",\"phase\":\"event:tick\",\"event\":\"tick\",\"last_command\":\"sabse.list()\",\"order_index\":7,\"frame\":12345,\"lua_top_before\":3,\"budget_left\":19980000}";
    assert_eq!(crumb.to_json(), expected);
    let empty = CrashBreadcrumb {
        module: None,
        event: None,
        last_command: None,
        order_index: None,
        ..crumb
    };
    let json = empty.to_json();
    assert!(json.contains("\"mod\":null"));
    assert!(json.contains("\"event\":null"));
    assert!(json.contains("\"last_command\":null"));
    assert!(json.contains("\"order_index\":null"));
    // Quotes/newlines in strings must be escaped (no invalid JSON injection).
    let injected = CrashBreadcrumb {
        last_command: Some("say \"hi\"\nrm -rf".into()),
        ..empty
    };
    let json = injected.to_json();
    assert!(json.contains("say \\\"hi\\\"\\nrm -rf"));
    assert!(!json.contains('\n'));
}

#[test]
fn verify_mismatch_is_e040() {
    let diagnostic = verify_mismatch("SABSE/core/SABSE.asi");
    assert_eq!(diagnostic.code, ErrorCode::E040);
    assert!(diagnostic.message.contains("install-manifest mismatch"));
}

#[test]
fn error_register_is_complete_and_stable() {
    assert_eq!(ErrorCode::ALL.len(), 30);
    let mut seen = std::collections::BTreeSet::new();
    for code in ErrorCode::ALL {
        assert!(seen.insert(code.code()), "duplicate {}", code.code());
        assert!(!code.summary().is_empty());
        assert_eq!(ErrorCode::from_code(code.code()), Some(code));
    }
    assert_eq!(ErrorCode::E000.code(), "E000");
    assert_eq!(ErrorCode::E040.code(), "E040");
    assert_eq!(
        ErrorCode::E010.summary(),
        "dependency missing / version unsatisfied"
    );
    assert_eq!(
        rejection_message("hello", ErrorCode::E001, "bad name"),
        "SABSE mod 'hello' rejected: E001 bad name"
    );
    let diagnostic = Diagnostic::new(ErrorCode::E030, "unknown mod 'x'");
    assert_eq!(
        diagnostic.rejection("x"),
        "SABSE mod 'x' rejected: E030 unknown mod 'x'"
    );
}
