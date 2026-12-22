//! Manifest subset parser + validator integration tests: complete examples and every manifest-relevant
//! error code (E000–E016, E018 helper) per `SABSE_PRODUCT_SPEC.md` §2.

use sabse_modmodel::errors::ErrorCode;
use sabse_modmodel::manifest::{
    check_manifest_bytes, parse_manifest, parse_manifest_bytes, validate_relative_path, LoadMode,
    Manifest, ManifestContext, ManifestRejected, SettingType, SettingValue, Version, DEFAULT_ENTRY,
    DEFAULT_PRIORITY,
};

fn ctx() -> ManifestContext {
    ManifestContext::new(
        1,
        vec![
            "gog-family-reference".to_string(),
            "gog-installed".to_string(),
        ],
        vec![
            "main.lua".to_string(),
            "start.lua".to_string(),
            "scripts/init.lua".to_string(),
        ],
    )
}

fn parse_ok(source: &str) -> Manifest {
    match parse_manifest(source, &ctx()) {
        Ok(manifest) => manifest,
        Err(err) => panic!("expected valid manifest, got: {err:?}"),
    }
}

fn parse_err(source: &str) -> ManifestRejected {
    match parse_manifest(source, &ctx()) {
        Ok(manifest) => panic!("expected rejection, got {manifest:?}"),
        Err(err) => err,
    }
}

fn has(err: &ManifestRejected, code: ErrorCode) -> bool {
    err.has_code(code)
}

const EXAMPLE_MINIMAL: &str = r#"
-- hello_console: smallest useful SABSE mod. Loads at startup, adds one command + a tick counter.
return {
    name = "hello_console",
    displayName = "Hello Console",
    version = "0.1.0",
    author = "example",
    description = "Prints a hello line and exposes /hello.",
    apiVersion = 1,
    gameBuilds = { "gog-family-reference" },
    priority = 100,
    entry = "main.lua",
    load = "startup",
}
"#;

const EXAMPLE_FULL: &str = r#"
-- mission_timer: mission clock widget; depends on a HUD helper mod, has settings, one conflict.
return {
    name = "mission_timer",
    displayName = "Mission Timer",
    version = "1.2.0",
    author = "example",
    description = "Shows elapsed mission time; configurable format and position.",
    apiVersion = 1,
    gameBuilds = { "gog-family-reference" },
    priority = 60,
    dependencies = {
        { name = "hud_widget", version = ">=1.0.0" },
        "log_helper",
        { name = "debug_overlay", version = ">=0.5.0", optional = true },
    },
    conflicts = { "old_timer" },
    entry = "main.lua",
    load = "startup",
    settings = {
        { key = "format",   type = "string", default = "%02d:%02d", description = "printf pattern for mm:ss" },
        { key = "position", type = "string", default = "top-right", description = "top-left|top-right" },
        { key = "enabled",  type = "bool",   default = true },
        { key = "alpha",    type = "float",  default = 0.8, min = 0.0, max = 1.0 },
    },
    provides = { "hud.overlay" },
    notes = "Requires hud_widget; loads after it thanks to dependencies.",
}
"#;

#[test]
fn example_a_minimal_parses_with_all_fields() {
    let manifest = parse_ok(EXAMPLE_MINIMAL);
    assert_eq!(manifest.name, "hello_console");
    assert_eq!(manifest.display_name, "Hello Console");
    assert_eq!(manifest.version, Version::new(0, 1, 0));
    assert_eq!(manifest.author, "example");
    assert_eq!(manifest.api_version, 1);
    assert_eq!(manifest.priority, 100);
    assert_eq!(manifest.load, LoadMode::Startup);
    assert_eq!(manifest.entry, "main.lua");
    assert!(manifest.dependencies.is_empty());
    assert!(manifest.warnings.is_empty());
    assert!(manifest.unknown_fields.is_empty());
}

#[test]
fn example_b_full_parses_with_dependencies_settings_and_notes() {
    let manifest = parse_ok(EXAMPLE_FULL);
    assert_eq!(manifest.name, "mission_timer");
    assert_eq!(manifest.version, Version::new(1, 2, 0));
    assert_eq!(manifest.priority, 60);
    assert_eq!(manifest.dependencies.len(), 3);
    let hud = manifest.dependency("hud_widget").expect("hud dep");
    assert_eq!(hud.version.expect("version req").to_string(), ">=1.0.0");
    assert!(!hud.optional);
    let log_helper = manifest.dependency("log_helper").expect("log dep");
    assert!(log_helper.version.is_none());
    let overlay = manifest.dependency("debug_overlay").expect("overlay dep");
    assert!(overlay.optional);
    assert_eq!(manifest.conflicts, vec!["old_timer"]);
    assert_eq!(manifest.settings.len(), 4);
    assert_eq!(manifest.settings[3].key, "alpha");
    assert_eq!(manifest.settings[3].ty, SettingType::Float);
    assert_eq!(manifest.settings[3].default, SettingValue::Float(0.8));
    assert_eq!(manifest.settings[3].min, Some(0.0));
    assert_eq!(manifest.settings[3].max, Some(1.0));
    assert_eq!(manifest.provides, vec!["hud.overlay"]);
    assert!(manifest.notes.starts_with("Requires hud_widget"));
    assert!(manifest.required_dependencies().count() == 2);
}

#[test]
fn defaults_are_applied() {
    let manifest = parse_ok(
        r#"return { name = "minimal_mod", version = "1.0.0", author = "me", apiVersion = 1 }"#,
    );
    assert_eq!(manifest.display_name, "minimal_mod");
    assert_eq!(manifest.description, "");
    assert_eq!(manifest.game_builds, vec!["any".to_string()]);
    assert_eq!(manifest.priority, DEFAULT_PRIORITY);
    assert_eq!(manifest.entry, DEFAULT_ENTRY);
    assert_eq!(manifest.load, LoadMode::Startup);
    assert!(manifest.settings.is_empty());
    assert_eq!(manifest.notes, "");
    assert!(manifest.supports_build("anything"));
}

#[test]
fn unknown_fields_are_warnings_not_errors() {
    let manifest = parse_ok(
        r#"return { name = "warn_mod", version = "1.0.0", author = "me", apiVersion = 1, futureField = 3 }"#,
    );
    assert_eq!(manifest.unknown_fields, vec!["futureField"]);
    assert_eq!(manifest.warnings.len(), 1);
    assert!(manifest.warnings[0].contains("unknown manifest field 'futureField'"));
}

#[test]
fn e000_source_checks() {
    assert_eq!(check_manifest_bytes(&[]).unwrap_err().code, ErrorCode::E000);
    let oversize = vec![b'a'; 64 * 1024 + 1];
    assert_eq!(
        check_manifest_bytes(&oversize).unwrap_err().code,
        ErrorCode::E000
    );
    let bom = b"\xEF\xBB\xBFreturn {}";
    assert_eq!(check_manifest_bytes(bom).unwrap_err().code, ErrorCode::E000);
    assert_eq!(
        parse_manifest_bytes(b"\xff\xfe", &ctx())
            .unwrap_err()
            .diagnostics[0]
            .code,
        ErrorCode::E000
    );
}

#[test]
fn e001_invalid_name() {
    for name in [
        "UPPER",
        "a",
        "has space",
        "sabse",
        "-lead",
        "x".repeat(40).as_str(),
    ] {
        let src = format!(
            r#"return {{ name = "{name}", version = "1.0.0", author = "me", apiVersion = 1 }}"#
        );
        let err = parse_err(&src);
        assert!(has(&err, ErrorCode::E001), "name {name:?} -> {err:?}");
    }
}

#[test]
fn e002_invalid_display_name() {
    let src = r#"return { name = "ok_mod", displayName = "", version = "1.0.0", author = "me", apiVersion = 1 }"#;
    assert!(has(&parse_err(src), ErrorCode::E002));
    let too_long = "x".repeat(65);
    let src = format!(
        r#"return {{ name = "ok_mod", displayName = "{too_long}", version = "1.0.0", author = "me", apiVersion = 1 }}"#
    );
    assert!(has(&parse_err(&src), ErrorCode::E002));
    let src = r#"return { name = "ok_mod", displayName = 7, version = "1.0.0", author = "me", apiVersion = 1 }"#;
    assert!(has(&parse_err(src), ErrorCode::E002));
}

#[test]
fn e003_invalid_version() {
    for version in ["1.2", "1.2.3.4", "1.2.x", "1.2.3-beta"] {
        let src = format!(
            r#"return {{ name = "ok_mod", version = "{version}", author = "me", apiVersion = 1 }}"#
        );
        assert!(
            has(&parse_err(&src), ErrorCode::E003),
            "version {version:?}"
        );
    }
}

#[test]
fn e004_invalid_author() {
    let src = r#"return { name = "ok_mod", version = "1.0.0", author = "", apiVersion = 1 }"#;
    assert!(has(&parse_err(src), ErrorCode::E004));
}

#[test]
fn e005_and_e006_api_version() {
    let too_new = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 2 }"#;
    let err = parse_err(too_new);
    assert!(has(&err, ErrorCode::E005));
    assert!(err
        .diagnostics
        .iter()
        .any(|d| d.message.contains("newer than this core")));
    let too_old = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 0 }"#;
    assert!(has(&parse_err(too_old), ErrorCode::E006));
    let not_int =
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1.0 }"#;
    assert!(has(&parse_err(not_int), ErrorCode::E005));
    let missing = r#"return { name = "ok_mod", version = "1.0.0", author = "me" }"#;
    assert!(has(&parse_err(missing), ErrorCode::E005));
}

#[test]
fn e007_game_builds() {
    let unknown = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, gameBuilds = { "steam-build" } }"#;
    assert!(has(&parse_err(unknown), ErrorCode::E007));
    let combined = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, gameBuilds = { "any", "gog-family-reference" } }"#;
    assert!(has(&parse_err(combined), ErrorCode::E007));
    let empty = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, gameBuilds = {} }"#;
    assert!(has(&parse_err(empty), ErrorCode::E007));
    let known = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, gameBuilds = { "gog-family-reference" } }"#;
    assert!(parse_manifest(known, &ctx()).is_ok());
}

#[test]
fn e008_priority_range() {
    for priority in [1001, -1001] {
        let src = format!(
            r#"return {{ name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, priority = {priority} }}"#
        );
        assert!(
            has(&parse_err(&src), ErrorCode::E008),
            "priority {priority}"
        );
    }
    let edge = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, priority = -1000 }"#;
    assert_eq!(parse_ok(edge).priority, -1000);
}

#[test]
fn e009_malformed_dependencies_and_conflicts() {
    let cases = [
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, dependencies = { 7 } }"#,
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, dependencies = { { name = "x", version = "=1.0.0" } } }"#,
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, dependencies = { { name = "x", optional = "yes" } } }"#,
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, dependencies = { { version = ">=1.0.0" } } }"#,
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, dependencies = { { name = "x", bogus = 1 } } }"#,
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, conflicts = { "not valid!" } }"#,
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, conflicts = "old_timer" }"#,
    ];
    for src in cases {
        assert!(has(&parse_err(src), ErrorCode::E009), "source: {src}");
    }
}

#[test]
fn e012_entry_path_rules() {
    for entry in [
        "/etc/passwd",
        "C:/x.lua",
        "../x.lua",
        "sub/../x.lua",
        "main.txt",
        "missing.lua",
    ] {
        let src = format!(
            r#"return {{ name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, entry = "{entry}" }}"#
        );
        assert!(has(&parse_err(&src), ErrorCode::E012), "entry {entry:?}");
    }
    let ok = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, entry = "scripts/init.lua" }"#;
    assert_eq!(parse_ok(ok).entry, "scripts/init.lua");
}

#[test]
fn e013_invalid_load_mode() {
    let src = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, load = "lazy" }"#;
    assert!(has(&parse_err(src), ErrorCode::E013));
    let manual = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, load = "manual" }"#;
    assert_eq!(parse_ok(manual).load, LoadMode::Manual);
}

#[test]
fn e014_settings_schema() {
    let cases = [
        // bad key
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, settings = { { key = "Bad", type = "bool", default = true } } }"#,
        // bad type
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, settings = { { key = "x", type = "double", default = 1.0 } } }"#,
        // default mismatch
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, settings = { { key = "x", type = "int", default = "1" } } }"#,
        // min/max on string
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, settings = { { key = "x", type = "string", default = "a", min = 1.0 } } }"#,
        // min > max
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, settings = { { key = "x", type = "float", default = 0.5, min = 1.0, max = 0.0 } } }"#,
        // default outside range
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, settings = { { key = "x", type = "float", default = 2.0, min = 0.0, max = 1.0 } } }"#,
        // duplicate key
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, settings = { { key = "x", type = "bool", default = true }, { key = "x", type = "int", default = 1 } } }"#,
        // missing default
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, settings = { { key = "x", type = "bool" } } }"#,
    ];
    for src in cases {
        assert!(has(&parse_err(src), ErrorCode::E014), "source: {src}");
    }
    // unknown nested setting fields are warnings, not errors
    let manifest = parse_ok(
        r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, settings = { { key = "x", type = "bool", default = true, future = 1 } } }"#,
    );
    assert!(manifest
        .warnings
        .iter()
        .any(|w| w.contains("unknown setting field")));
}

#[test]
fn e015_manifest_shape_and_structural_errors() {
    let cases = [
        "return 1",
        "return { name = }",
        "return { name = \"ok_mod\" } trailing",
        "no return at all",
        "return { name = \"ok_mod\", name = \"again\" }",
    ];
    for src in cases {
        assert!(has(&parse_err(src), ErrorCode::E015), "source: {src:?}");
    }
    // description has no dedicated code; it is reported as the generic manifest-shape code.
    let src = format!(
        r#"return {{ name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, description = "{}" }}"#,
        "x".repeat(513)
    );
    assert!(has(&parse_err(&src), ErrorCode::E015));
}

#[test]
fn e016_dependency_on_self() {
    let src = r#"return { name = "self_mod", version = "1.0.0", author = "me", apiVersion = 1, dependencies = { "self_mod" } }"#;
    let err = parse_err(src);
    assert!(has(&err, ErrorCode::E016));
    assert!(err
        .diagnostics
        .iter()
        .any(|d| d.message.contains("dependency on self")));
}

#[test]
fn e018_runtime_path_helper() {
    // E018 is raised by the core for runtime paths; the model exposes the shared path rule.
    let unsafe_path = "../../evil.lua";
    let message = validate_relative_path(unsafe_path).unwrap_err();
    assert!(message.contains("'..' segment"), "message: {message}");
    assert_eq!(ErrorCode::E018.code(), "E018");
}

#[test]
fn all_collected_errors_are_reported_not_just_first() {
    let err = parse_err(
        r#"return { name = "BAD NAME", displayName = "", version = "x", author = "", apiVersion = 9, priority = 2000 }"#,
    );
    for code in [
        ErrorCode::E001,
        ErrorCode::E002,
        ErrorCode::E003,
        ErrorCode::E004,
        ErrorCode::E005,
        ErrorCode::E008,
    ] {
        assert!(has(&err, code), "missing {code}: {err:?}");
    }
    assert!(err.rejection_lines("bad_dir").len() >= 6);
    assert!(err.rejection_lines("bad_dir")[0].starts_with("SABSE mod 'bad_dir' rejected: "));
}

#[test]
fn requires_alias_is_accepted_for_dependencies() {
    let src = r#"return { name = "alias_mod", version = "1.0.0", author = "me", apiVersion = 1, requires = { "base_mod" } }"#;
    let manifest = parse_ok(src);
    assert_eq!(manifest.dependencies.len(), 1);
    assert_eq!(manifest.dependencies[0].name, "base_mod");
}

#[test]
fn parser_accepts_real_lua_comments_and_trailing_commas() {
    let src = r#"
        -- header comment
        return {
            name = "comments_mod", -- inline
            version = "1.2.3",
            author = "me",
            apiVersion = 1,
            dependencies = { "a", "b", }, -- trailing comma
        }
    "#;
    assert_eq!(parse_ok(src).dependencies.len(), 2);
}

#[test]
fn entry_existence_check_only_runs_when_context_supplies_files() {
    let src = r#"return { name = "ok_mod", version = "1.0.0", author = "me", apiVersion = 1, entry = "missing.lua" }"#;
    let pure = ManifestContext::default();
    assert!(parse_manifest(src, &pure).is_ok());
    assert!(has(&parse_err(src), ErrorCode::E012));
}
