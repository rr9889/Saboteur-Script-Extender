//! Load-order integration tests: determinism, dependency/version/cycle/conflict semantics and the
//! product-spec failure messages (E010, E011, E017, E019).

use sabse_modmodel::errors::{sanitize_for_line, Diagnostic, ErrorCode};
use sabse_modmodel::loadorder::{
    dependency_satisfied, parse_disabled_list, plan_load_order, DiscoveredMod, LoadPlan,
};
use sabse_modmodel::manifest::{
    parse_manifest, Dependency, LoadMode, Manifest, ManifestContext, Version, VersionReq,
};
use sabse_modmodel::ModState;

fn ctx() -> ManifestContext {
    ManifestContext::default()
}

fn base_manifest(name: &str) -> Manifest {
    let src = format!(
        r#"return {{ name = "{name}", version = "1.0.0", author = "tests", apiVersion = 1 }}"#
    );
    match parse_manifest(&src, &ctx()) {
        Ok(manifest) => manifest,
        Err(err) => panic!("test manifest: {err}"),
    }
}

fn mod_with(name: &str, priority: i32, deps: Vec<Dependency>) -> DiscoveredMod {
    let mut manifest = base_manifest(name);
    manifest.priority = priority;
    manifest.dependencies = deps;
    DiscoveredMod::new(name.to_string(), manifest)
}

fn dep(name: &str) -> Dependency {
    Dependency {
        name: name.to_string(),
        version: None,
        optional: false,
    }
}

fn dep_min(name: &str, min: &str) -> Dependency {
    Dependency {
        name: name.to_string(),
        version: VersionReq::parse(min),
        optional: false,
    }
}

fn plan(input: Vec<DiscoveredMod>, disabled: &[&str]) -> LoadPlan {
    let disabled: Vec<String> = disabled.iter().map(|s| (*s).to_string()).collect();
    plan_load_order(&input, &disabled)
}

#[test]
fn empty_input_is_empty_plan() {
    let plan = plan(vec![], &[]);
    assert!(plan.ordered.is_empty() && plan.blocked.is_empty() && plan.rejected.is_empty());
    assert_eq!(plan.counts().validated, 0);
    assert!(plan.order_names().is_empty());
}

#[test]
fn priority_then_name_byte_order() {
    let input = vec![
        mod_with("zeta", 100, vec![]),
        mod_with("alpha", 100, vec![]),
        mod_with("early", 10, vec![]),
    ];
    let plan = plan(input, &[]);
    assert_eq!(plan.order_names(), vec!["early", "alpha", "zeta"]);
    assert_eq!(plan.ordered[0].order_index, Some(0));
    assert_eq!(plan.ordered[2].order_index, Some(2));
    assert_eq!(plan.counts().active, 3);
}

#[test]
fn dependencies_override_priority_and_are_recorded() {
    let input = vec![
        mod_with("base", 900, vec![]),
        mod_with("consumer", 0, vec![dep("base")]),
    ];
    let plan = plan(input, &[]);
    assert_eq!(plan.order_names(), vec!["base", "consumer"]);
    assert_eq!(plan.ordered[1].dependencies, vec!["base".to_string()]);
}

#[test]
fn deterministic_for_any_input_permutation() {
    let make = || {
        vec![
            mod_with("aa", 100, vec![dep("bb")]),
            mod_with("bb", 50, vec![]),
            mod_with("cc", 100, vec![]),
            mod_with("dd", 10, vec![dep("cc")]),
            mod_with("ee", 100, vec![dep("dd"), dep("bb")]),
        ]
    };
    let mut permutations = Vec::new();
    let original = make();
    permutations.push(original.clone());
    let mut reversed = original.clone();
    reversed.reverse();
    permutations.push(reversed);
    let mut sorted = original.clone();
    sorted.sort_by(|x, y| x.manifest.name.cmp(&y.manifest.name));
    permutations.push(sorted);
    let plans: Vec<LoadPlan> = permutations
        .iter()
        .map(|input| plan_load_order(input, &[]))
        .collect();
    assert_eq!(plans[0], plans[1]);
    assert_eq!(plans[0], plans[2]);
    assert_eq!(plans[0].order_names(), vec!["bb", "aa", "cc", "dd", "ee"]);
}

#[test]
fn missing_required_dependency_blocks_with_e010_and_chain() {
    let input = vec![mod_with("aa", 100, vec![dep("missing")])];
    let plan = plan(input, &[]);
    assert!(plan.ordered.is_empty());
    assert_eq!(plan.blocked.len(), 1);
    let blocked = &plan.blocked[0];
    assert_eq!(blocked.name, "aa");
    assert_eq!(blocked.state, ModState::Blocked);
    assert_eq!(blocked.diagnostic.code, ErrorCode::E010);
    assert_eq!(
        blocked.diagnostic.message,
        "dependency 'missing' is not installed"
    );
    assert_eq!(blocked.chain, vec!["aa", "missing"]);
    assert!(plan.blocked_lines()[0].contains("E010"));
}

#[test]
fn version_mismatch_uses_spec_message() {
    let mut hud = base_manifest("hud_widget");
    hud.version = Version::new(0, 9, 2);
    let hud = DiscoveredMod::new("hud_widget", hud);
    let consumer = mod_with("mission_timer", 100, vec![dep_min("hud_widget", ">=1.0.0")]);
    let plan = plan_load_order(&[hud, consumer], &[]);
    let blocked = plan
        .blocked
        .iter()
        .find(|b| b.name == "mission_timer")
        .expect("mission_timer blocked");
    assert_eq!(blocked.diagnostic.code, ErrorCode::E010);
    assert_eq!(
        blocked.diagnostic.message,
        "dependency 'hud_widget' >=1.0.0 not satisfied (found 0.9.2)"
    );
    assert_eq!(
        blocked.diagnostic.rejection("mission_timer"),
        "SABSE mod 'mission_timer' rejected: E010 dependency 'hud_widget' >=1.0.0 not satisfied (found 0.9.2)"
    );
}

#[test]
fn optional_missing_dependency_is_a_warning() {
    let mut optional = dep("missing");
    optional.optional = true;
    let input = vec![mod_with("aa", 100, vec![optional])];
    let plan = plan(input, &[]);
    assert_eq!(plan.order_names(), vec!["aa"]);
    assert!(plan.blocked.is_empty());
    assert!(plan
        .warnings
        .iter()
        .any(|w| w.contains("optional dependency 'missing'")));
}

#[test]
fn cycle_blocks_all_members_with_e019() {
    let input = vec![
        mod_with("aa", 100, vec![dep("bb")]),
        mod_with("bb", 100, vec![dep("cc")]),
        mod_with("cc", 100, vec![dep("aa")]),
    ];
    let plan = plan(input, &[]);
    assert!(plan.ordered.is_empty());
    assert_eq!(plan.blocked.len(), 3);
    for blocked in &plan.blocked {
        assert_eq!(blocked.diagnostic.code, ErrorCode::E019);
        assert!(blocked.diagnostic.message.contains("dependency cycle"));
        assert_eq!(blocked.chain.first(), Some(&blocked.name));
        assert_eq!(blocked.chain.last(), Some(&blocked.name));
    }
}

#[test]
fn dependent_of_cycle_is_blocked_with_chain() {
    let input = vec![
        mod_with("aa", 100, vec![dep("bb")]),
        mod_with("bb", 100, vec![dep("aa")]),
        mod_with("consumer", 100, vec![dep("aa")]),
    ];
    let plan = plan(input, &[]);
    assert_eq!(plan.blocked.len(), 3);
    let consumer = plan
        .blocked
        .iter()
        .find(|b| b.name == "consumer")
        .expect("consumer blocked");
    assert_eq!(consumer.diagnostic.code, ErrorCode::E010);
    assert_eq!(consumer.diagnostic.message, "dependency 'aa' is blocked");
    assert_eq!(consumer.chain[0], "consumer");
}

#[test]
fn duplicate_names_reject_both_deterministically() {
    let mut one = base_manifest("dup");
    one.author = "one".to_string();
    let mut two = base_manifest("dup");
    two.author = "two".to_string();
    let plan = plan_load_order(
        &[
            DiscoveredMod::new("zz_dir", one),
            DiscoveredMod::new("aa_dir", two),
        ],
        &[],
    );
    assert_eq!(plan.rejected.len(), 2);
    assert!(plan
        .rejected
        .iter()
        .all(|r| r.diagnostics[0].code == ErrorCode::E017));
    // deterministic by directory: aa_dir first
    assert_eq!(plan.rejected[0].dir, "aa_dir");
    assert_eq!(plan.counts().rejected, 2);
}

#[test]
fn disabled_by_user_is_not_loaded_and_blocks_dependents() {
    let input = vec![
        mod_with("base", 100, vec![]),
        mod_with("child", 100, vec![dep("base")]),
        mod_with("other", 100, vec![]),
    ];
    let plan = plan(input, &["base"]);
    assert_eq!(plan.disabled.len(), 1);
    assert_eq!(plan.disabled[0].name, "base");
    assert_eq!(plan.order_names(), vec!["other"]);
    let blocked = plan
        .blocked
        .iter()
        .find(|b| b.name == "child")
        .expect("child blocked");
    assert_eq!(blocked.diagnostic.code, ErrorCode::E010);
    assert!(blocked.diagnostic.message.contains("disabled"));
}

#[test]
fn manual_mods_are_never_in_startup_order() {
    let mut manual = base_manifest("tool");
    manual.load = LoadMode::Manual;
    let plan = plan_load_order(
        &[
            DiscoveredMod::new("tool", manual),
            mod_with("auto", 100, vec![]),
        ],
        &[],
    );
    assert_eq!(plan.order_names(), vec!["auto"]);
    assert_eq!(plan.manual.len(), 1);
    assert_eq!(plan.manual[0].order_index, None);
}

#[test]
fn dependency_on_manual_mod_blocks_at_startup() {
    let mut manual = base_manifest("tool");
    manual.load = LoadMode::Manual;
    let input = vec![
        DiscoveredMod::new("tool", manual),
        mod_with("needs_tool", 100, vec![dep("tool")]),
    ];
    let plan = plan_load_order(&input, &[]);
    assert!(plan.ordered.is_empty());
    let blocked = &plan.blocked[0];
    assert_eq!(blocked.name, "needs_tool");
    assert!(blocked.diagnostic.message.contains("manual"));
}

#[test]
fn declared_conflict_blocks_later_mod() {
    let mut aaa = base_manifest("aaa");
    aaa.conflicts = vec!["bbb".to_string()];
    let mut bbb = base_manifest("bbb");
    bbb.conflicts = vec!["aaa".to_string()];
    let plan = plan_load_order(
        &[
            DiscoveredMod::new("aaa", aaa),
            DiscoveredMod::new("bbb", bbb),
        ],
        &[],
    );
    assert_eq!(plan.order_names(), vec!["aaa"]);
    assert_eq!(plan.blocked.len(), 1);
    assert_eq!(plan.blocked[0].name, "bbb");
    assert_eq!(plan.blocked[0].diagnostic.code, ErrorCode::E011);
    assert_eq!(
        plan.blocked[0].diagnostic.message,
        "declared conflict with 'aaa' (loaded earlier)"
    );
}

#[test]
fn conflict_with_earlier_priority_blocks_later_priority_mod() {
    let mut aa = base_manifest("aa");
    aa.conflicts = vec!["zz".to_string()];
    let mut zz = base_manifest("zz");
    zz.conflicts = vec!["aa".to_string()];
    // zz has better priority, so it loads first; aa must then be blocked as the later-loaded mod.
    zz.priority = 10;
    let plan = plan_load_order(
        &[DiscoveredMod::new("aa", aa), DiscoveredMod::new("zz", zz)],
        &[],
    );
    assert_eq!(plan.order_names(), vec!["zz"]);
    assert_eq!(plan.blocked[0].name, "aa");
}

#[test]
fn one_way_conflict_is_warning() {
    let mut aa = base_manifest("aa");
    aa.conflicts = vec!["zz".to_string()];
    let input = vec![DiscoveredMod::new("aa", aa), mod_with("zz", 100, vec![])];
    let plan = plan(input, &[]);
    assert_eq!(plan.order_names(), vec!["aa", "zz"]);
    assert!(plan
        .warnings
        .iter()
        .any(|w| w.contains("one-way") && w.contains("aa")));
}

#[test]
fn unknown_disabled_entry_is_warning() {
    let input = vec![mod_with("aa", 100, vec![])];
    let plan = plan(input, &["does_not_exist", "BAD NAME"]);
    assert!(plan
        .warnings
        .iter()
        .any(|w| w.contains("unknown mod 'does_not_exist'")));
    assert!(plan
        .warnings
        .iter()
        .any(|w| w.contains("not a valid mod name")));
}

#[test]
fn disabled_list_parser_matches_spec() {
    let parsed = parse_disabled_list("# disabled\nfoo\n\n  bar  \n# tail\n");
    assert_eq!(parsed, vec!["foo".to_string(), "bar".to_string()]);
}

#[test]
fn dependency_satisfied_helper() {
    let required = dep_min("x", ">=1.2.0");
    assert!(dependency_satisfied(&required, Version::new(1, 2, 0)));
    assert!(!dependency_satisfied(&required, Version::new(1, 1, 9)));
    assert!(dependency_satisfied(&dep("x"), Version::new(0, 0, 1)));
}

#[test]
fn plan_lines_and_counts_are_renderable() {
    let input = vec![
        mod_with("aa", 100, vec![]),
        mod_with("bb", 100, vec![dep("missing")]),
    ];
    let plan = plan(input, &[]);
    assert_eq!(plan.counts().validated, 2);
    assert_eq!(plan.counts().active, 1);
    assert_eq!(plan.counts().blocked, 1);
    let line = &plan.blocked_lines()[0];
    assert!(line.contains("SABSE mod 'bb' blocked: E010"));
    assert!(line.contains("chain: bb -> missing"));
    let sanitized = sanitize_for_line("weird\ndir");
    assert!(!sanitized.contains('\n'));
    let diagnostic = Diagnostic::new(ErrorCode::E010, "x");
    assert_eq!(diagnostic.code, ErrorCode::E010);
}
