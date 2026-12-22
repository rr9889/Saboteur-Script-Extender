//! Mod-manager core wrapper: discovery, validation, load plan, error-budget config (M0.8 wire-up).
//!
//! The pure rules live in `sabse-modmodel` (manifests, E000–E040, deterministic load order, budget,
//! console grammar). This module is the *environment adapter*: it reads `<game>/SABSE/mods/`, applies the
//! size/UTF-8 limits, builds the `ManifestContext` from the catalogue build list, and logs the plan in the
//! frozen formats. It does **not** execute Lua — the VM-side loading happens in M1 on the game thread.

use std::path::{Path, PathBuf};

use sabse_modmodel::budget::BudgetConfig;
use sabse_modmodel::loadorder::{self, DiscoveredMod, LoadPlan};
use sabse_modmodel::manifest::{self, ManifestContext, ManifestRejected};

/// Default relative location of the mod tree inside the game directory.
pub const MODS_SUBDIR: &str = "SABSE/mods";
/// Directory name of an individual mod folder's manifest.
pub const MANIFEST_FILE: &str = "manifest.lua";
/// Maximum manifest size accepted by the model crate (E000 beyond this).
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// Relative disabled-list file (`SABSE/state/disabled.txt`).
pub const DISABLED_FILE: &str = "SABSE/state/disabled.txt";

/// Full startup discovery result (validated + rejected).
#[derive(Debug, Default, Clone)]
pub struct DiscoveryOutcome {
    pub mods: Vec<DiscoveredMod>,
    pub rejected: Vec<(String, ManifestRejected)>,
    pub found: usize,
}

/// Discover mods under `mods_dir` (sorted by directory name for determinism). Missing dir = empty.
pub fn discover(mods_dir: &Path, ctx: &ManifestContext) -> DiscoveryOutcome {
    let mut out = DiscoveryOutcome::default();
    let Ok(rd) = std::fs::read_dir(mods_dir) else {
        return out;
    };
    let mut dirs: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for path in dirs {
        let dir_name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        out.found += 1;
        let manifest_path = path.join(MANIFEST_FILE);
        let result = match std::fs::read(&manifest_path) {
            Ok(bytes) => {
                if bytes.len() > MAX_MANIFEST_BYTES {
                    Err(ManifestRejected {
                        diagnostics: vec![sabse_modmodel::errors::Diagnostic::new(
                            sabse_modmodel::errors::ErrorCode::E000,
                            format!(
                                "manifest.lua is {} bytes, limit is {MAX_MANIFEST_BYTES} bytes",
                                bytes.len()
                            ),
                        )],
                        warnings: Vec::new(),
                    })
                } else {
                    manifest::parse_manifest_bytes(&bytes, ctx)
                }
            }
            Err(e) => Err(ManifestRejected {
                diagnostics: vec![sabse_modmodel::errors::Diagnostic::new(
                    sabse_modmodel::errors::ErrorCode::E000,
                    format!("cannot read manifest.lua: {e}"),
                )],
                warnings: Vec::new(),
            }),
        };
        match result {
            Ok(manifest) => out.mods.push(DiscoveredMod::new(dir_name, manifest)),
            Err(rejection) => out.rejected.push((dir_name, rejection)),
        }
    }
    out
}

/// Build the deterministic load plan from validated mods plus the user disabled list.
pub fn plan(mods: &[DiscoveredMod], disabled_text: &str) -> LoadPlan {
    let disabled = loadorder::parse_disabled_list(disabled_text);
    loadorder::plan_load_order(mods, &disabled)
}

/// Read `state/disabled.txt` (missing = empty).
pub fn read_disabled_list(game_dir: &Path) -> String {
    std::fs::read_to_string(game_dir.join(DISABLED_FILE)).unwrap_or_default()
}

/// Compose the model's `ManifestContext` from the catalogue build ids and an optional entry-file listing.
pub fn manifest_context(
    core_api: u32,
    known_build_ids: Vec<String>,
    entry_files: Option<Vec<String>>,
) -> ManifestContext {
    match entry_files {
        Some(files) => ManifestContext::new(core_api, known_build_ids, files),
        None => ManifestContext {
            core_api,
            known_build_ids,
            existing_entry_files: None,
        },
    }
}

/// Map core config (`safety.error_budget_n/s`) to the model budget config.
pub fn budget_config(safety: &crate::config::SafetyCfg) -> BudgetConfig {
    BudgetConfig::new(
        safety.error_budget_n,
        u64::from(safety.error_budget_s) * 1000,
    )
}

/// Log a plan using the frozen session-log formats; returns the number of lines attempted.
pub fn log_plan(
    game_dir: &Path,
    plan: &LoadPlan,
    rejected: &[(String, ManifestRejected)],
) -> usize {
    let mut n = 0;
    let counts = plan.counts();
    n += 1;
    let _ = crate::log::info(
        "modman",
        &format!(
            "mods: {} validated, {} active, {} manual, {} disabled, {} blocked, {} rejected (dir: {})",
            counts.validated,
            counts.active,
            counts.manual,
            counts.disabled,
            counts.blocked,
            counts.rejected + rejected.len(),
            game_dir.join(MODS_SUBDIR).display()
        ),
    );
    for m in &plan.ordered {
        n += 1;
        let _ = crate::log::info(
            "modman",
            &format!(
                "order[{}] {} (priority {}, dir {})",
                m.order_index.unwrap_or(0),
                m.name,
                m.priority,
                m.dir
            ),
        );
    }
    for line in plan.blocked_lines() {
        n += 1;
        let _ = crate::log::warn("modman", &line);
    }
    for (dir, rejection) in rejected {
        for line in rejection.rejection_lines(dir) {
            n += 1;
            let _ = crate::log::warn("modman", &line);
        }
    }
    for w in &plan.warnings {
        n += 1;
        let _ = crate::log::warn("modman", w);
    }
    n
}

/// Convenience: full startup discovery for a game directory with a given catalogue context.
pub fn startup_scan(game_dir: &Path, ctx: &ManifestContext) -> (DiscoveryOutcome, LoadPlan) {
    let mods_dir = game_dir.join(MODS_SUBDIR);
    let discovered = discover(&mods_dir, ctx);
    let plan = plan(&discovered.mods, &read_disabled_list(game_dir));
    (discovered, plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_game(tag: &str) -> PathBuf {
        let dir = crate::testutil::tmp_dir(tag);
        std::fs::create_dir_all(dir.join(MODS_SUBDIR)).unwrap();
        dir
    }

    fn write_mod(game: &Path, dir: &str, manifest: &str) {
        let m = game.join(MODS_SUBDIR).join(dir);
        std::fs::create_dir_all(&m).unwrap();
        std::fs::write(m.join(MANIFEST_FILE), manifest).unwrap();
        std::fs::write(m.join("main.lua"), "-- test mod\n").unwrap();
    }

    fn valid_manifest(name: &str, priority: i32) -> String {
        format!(
            r#"return {{
  name = "{name}",
  version = "1.0.0",
  author = "tester",
  apiVersion = 1,
  priority = {priority},
  entry = "main.lua",
}}
"#
        )
    }

    #[test]
    fn discovers_and_orders_valid_mods() {
        let game = temp_game("discover");
        write_mod(&game, "b_mod", &valid_manifest("b_mod", 100));
        write_mod(&game, "a_mod", &valid_manifest("a_mod", 50));
        let ctx = manifest_context(1, vec![], None);
        let (d, plan) = startup_scan(&game, &ctx);
        assert_eq!(d.found, 2);
        assert_eq!(d.mods.len(), 2, "rejected: {:?}", d.rejected);
        assert!(d.rejected.is_empty());
        assert_eq!(
            plan.order_names(),
            vec!["a_mod", "b_mod"],
            "priority ascending"
        );
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn rejects_bad_manifest_and_missing_manifest() {
        let game = temp_game("bad");
        write_mod(
            &game,
            "bad_api",
            &valid_manifest("bad_api", 100).replace("apiVersion = 1", "apiVersion = 99"),
        );
        std::fs::create_dir_all(game.join(MODS_SUBDIR).join("empty")).unwrap();
        let ctx = manifest_context(1, vec![], None);
        let (d, plan) = startup_scan(&game, &ctx);
        assert_eq!(d.found, 2);
        assert_eq!(d.mods.len(), 0, "mods: {:?}", d.mods);
        assert_eq!(d.rejected.len(), 2);
        assert!(plan.ordered.is_empty());
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn disabled_list_removes_from_startup_order() {
        let game = temp_game("disabled");
        write_mod(&game, "keep", &valid_manifest("keep", 100));
        write_mod(&game, "skipme", &valid_manifest("skipme", 100));
        let state = game.join("SABSE/state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("disabled.txt"), "skipme\n").unwrap();
        let ctx = manifest_context(1, vec![], None);
        let (d, plan) = startup_scan(&game, &ctx);
        assert_eq!(d.mods.len(), 2);
        assert_eq!(plan.order_names(), vec!["keep"]);
        assert_eq!(plan.disabled.len(), 1);
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn entry_file_checked_when_context_lists_files() {
        let game = temp_game("entry");
        write_mod(&game, "entry_mod", &valid_manifest("entry_mod", 100));
        let mods_dir = game.join(MODS_SUBDIR);
        let ctx = manifest_context(1, vec![], Some(vec!["main.lua".to_string()]));
        let d = discover(&mods_dir, &ctx);
        assert_eq!(d.mods.len(), 1, "rejected: {:?}", d.rejected);
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn budget_config_from_safety() {
        let s = crate::config::SafetyCfg {
            error_budget_n: 5,
            error_budget_s: 3,
            breadcrumb_ticks: 30,
            auto_safe_after: 2,
            instruction_budget: 20_000_000,
            safe_mode: false,
        };
        let b = budget_config(&s);
        assert_eq!(b.max_errors, 5);
        assert_eq!(b.window_ms, 3_000);
    }

    #[test]
    fn oversized_manifest_rejected_before_parse() {
        let game = temp_game("big");
        let m = game.join(MODS_SUBDIR).join("big");
        std::fs::create_dir_all(&m).unwrap();
        let big = vec![b'x'; MAX_MANIFEST_BYTES + 1];
        std::fs::write(m.join(MANIFEST_FILE), &big).unwrap();
        let ctx = manifest_context(1, vec![], None);
        let d = discover(&game.join(MODS_SUBDIR), &ctx);
        assert_eq!(d.rejected.len(), 1);
        assert_eq!(
            d.rejected[0].1.diagnostics[0].code,
            sabse_modmodel::errors::ErrorCode::E000
        );
        let _ = std::fs::remove_dir_all(&game);
    }
}
