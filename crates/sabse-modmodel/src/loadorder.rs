//! Deterministic discovery ordering, dependency resolution and failure semantics
//! (product spec §3.2, §3.7).
//!
//! Pure model: the core discovers mod directories and validates manifests (using [`crate::manifest`]),
//! then hands the validated set to [`plan_load_order`], which returns a deterministic plan:
//!
//! - duplicate names are rejected (E017);
//! - `state/disabled.txt` names become `DISABLED_USER`;
//! - `load = "manual"` mods are not in the startup order (loaded by `/enable`);
//! - required dependencies must exist, be startup-mods, and satisfy their version requirement (E010);
//! - dependency cycles are detected with Tarjan SCC and **all** members are blocked (E019);
//! - the topological order breaks ties by `(priority ASC, name ASC byte order)` (spec §3.2 rule 4);
//! - the later-loaded member of a declared conflict pair is blocked (E011), and blocking propagates to
//!   dependents; one-way conflicts are a warning (spec §2.5 step 6);
//! - every blocked mod carries an attributable diagnostic plus the causal chain (`a -> b -> c`).
//!
//! Inputs are treated as an unordered set: the output is identical for any permutation of the same
//! discovery list (tested).

use std::collections::{BTreeMap, BTreeSet};

use crate::errors::{sanitize_for_line, Diagnostic, ErrorCode};
use crate::manifest::{is_valid_ident, Dependency, LoadMode, Manifest, Version};
use crate::ModState;

/// A discovered mod directory with an already-validated manifest.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveredMod {
    /// Directory name under `SABSE/mods/` (used for diagnostics).
    pub dir: String,
    /// Validated manifest.
    pub manifest: Manifest,
}

impl DiscoveredMod {
    /// Convenience constructor.
    pub fn new(dir: impl Into<String>, manifest: Manifest) -> Self {
        DiscoveredMod {
            dir: dir.into(),
            manifest,
        }
    }

    /// Mod name from the manifest.
    pub fn name(&self) -> &str {
        &self.manifest.name
    }
}

/// One mod in the effective startup load order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedMod {
    /// Mod name.
    pub name: String,
    /// Directory name.
    pub dir: String,
    /// Manifest priority (lower loads earlier, subject to dependencies).
    pub priority: i32,
    /// Startup load mode.
    pub load: LoadMode,
    /// Zero-based position in the startup order (`None` for manual/disabled lists).
    pub order_index: Option<usize>,
    /// Required dependency names that were resolved in this plan (sorted).
    pub dependencies: Vec<String>,
}

/// A mod blocked before any code ran, with the causal chain (`a -> b -> c`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockedMod {
    /// Mod name.
    pub name: String,
    /// Directory name.
    pub dir: String,
    /// `Blocked` state for logging.
    pub state: ModState,
    /// Coded reason.
    pub diagnostic: Diagnostic,
    /// Causal chain, starting with this mod (`["cc", "b", "a"]` means c depends on b depends on a).
    pub chain: Vec<String>,
}

/// A mod rejected during whole-install checks (duplicate name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedMod {
    /// Mod name if it was parseable.
    pub name: Option<String>,
    /// Directory name.
    pub dir: String,
    /// All coded diagnostics.
    pub diagnostics: Vec<Diagnostic>,
}

/// The deterministic load plan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoadPlan {
    /// Startup mods in effective order.
    pub ordered: Vec<PlannedMod>,
    /// Mods loaded only by `/enable` (never in the startup order; sorted by name).
    pub manual: Vec<PlannedMod>,
    /// Mods disabled by `state/disabled.txt` (state `DISABLED_USER`; sorted by name).
    pub disabled: Vec<PlannedMod>,
    /// Mods blocked before execution (sorted by name).
    pub blocked: Vec<BlockedMod>,
    /// Mods rejected by whole-install checks (sorted by dir).
    pub rejected: Vec<RejectedMod>,
    /// Non-fatal, human-readable warnings in deterministic order (sorted, de-duplicated).
    pub warnings: Vec<String>,
}

impl LoadPlan {
    /// Names in effective startup order.
    pub fn order_names(&self) -> Vec<&str> {
        self.ordered.iter().map(|m| m.name.as_str()).collect()
    }

    /// Every blocked mod's diagnostic line for the session log.
    pub fn blocked_lines(&self) -> Vec<String> {
        self.blocked
            .iter()
            .map(|b| {
                format!(
                    "SABSE mod '{}' blocked: {} {} (chain: {})",
                    sanitize_for_line(&b.dir),
                    b.diagnostic.code.code(),
                    b.diagnostic.message,
                    b.chain.join(" -> ")
                )
            })
            .collect()
    }

    /// Summary counts used by the session header (`mods: N validated, N active, ...`).
    ///
    /// `validated` counts every mod whose manifest passed validation and that is not rejected
    /// (startup-order, manual, user-disabled and blocked), matching the session-header wording.
    pub fn counts(&self) -> PlanCounts {
        PlanCounts {
            validated: self.ordered.len()
                + self.manual.len()
                + self.disabled.len()
                + self.blocked.len(),
            active: self.ordered.len(),
            blocked: self.blocked.len(),
            rejected: self.rejected.len(),
            manual: self.manual.len(),
            disabled: self.disabled.len(),
        }
    }
}

/// Deterministic summary counts of a [`LoadPlan`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlanCounts {
    /// All validated mods considered (startup + manual + user-disabled).
    pub validated: usize,
    /// Startup mods that will be loaded.
    pub active: usize,
    /// Blocked mods.
    pub blocked: usize,
    /// Rejected mods.
    pub rejected: usize,
    /// Manual mods.
    pub manual: usize,
    /// User-disabled mods.
    pub disabled: usize,
}

/// Parse `state/disabled.txt`: one mod name per line, `#` comments, surrounding whitespace trimmed.
/// Empty and comment lines are ignored; names are returned in file order (validation happens in the
/// planner so invalid entries produce attributable warnings).
pub fn parse_disabled_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(ToOwned::to_owned)
        .collect()
}

/// Compute the deterministic load plan.
pub fn plan_load_order(discovered: &[DiscoveredMod], disabled_names: &[String]) -> LoadPlan {
    let mut plan = LoadPlan::default();
    let mut warnings: Vec<String> = Vec::new();

    // --- 1. names and duplicates (E017) ------------------------------------------------
    let mut by_name: BTreeMap<&str, Vec<&DiscoveredMod>> = BTreeMap::new();
    for mod_ in discovered {
        by_name
            .entry(mod_.manifest.name.as_str())
            .or_default()
            .push(mod_);
    }
    let mut candidates: Vec<&DiscoveredMod> = Vec::new();
    for (name, mut entries) in by_name {
        if entries.len() > 1 {
            entries.sort_by(|a, b| a.dir.cmp(&b.dir));
            let dirs: Vec<String> = entries.iter().map(|e| sanitize_for_line(&e.dir)).collect();
            let message = format!(
                "duplicate mod name '{}' (directories: {})",
                name,
                dirs.join(", ")
            );
            for entry in entries {
                plan.rejected.push(RejectedMod {
                    name: Some(name.to_string()),
                    dir: entry.dir.clone(),
                    diagnostics: vec![Diagnostic::new(ErrorCode::E017, message.clone())],
                });
            }
        } else {
            candidates.extend(entries);
        }
    }
    plan.rejected.sort_by(|a, b| a.dir.cmp(&b.dir));

    // --- 2. disabled list and manual split --------------------------------------------
    let disabled_set: BTreeSet<&str> = disabled_names.iter().map(String::as_str).collect();
    let all_names: BTreeSet<&str> = candidates
        .iter()
        .map(|m| m.manifest.name.as_str())
        .collect();
    for name in &disabled_set {
        if !is_valid_ident(name) {
            warnings.push(format!(
                "disabled list entry '{}' is not a valid mod name (ignored)",
                sanitize_for_line(name)
            ));
        } else if !all_names.contains(*name) {
            warnings.push(format!(
                "disabled list names unknown mod '{}' (ignored)",
                sanitize_for_line(name)
            ));
        }
    }

    let mut startup: BTreeMap<String, &DiscoveredMod> = BTreeMap::new();
    for mod_ in candidates {
        let name = mod_.manifest.name.clone();
        if disabled_set.contains(name.as_str()) {
            plan.disabled.push(planned(mod_, None));
        } else if mod_.manifest.load == LoadMode::Manual {
            plan.manual.push(planned(mod_, None));
        } else {
            startup.insert(name, mod_);
        }
    }
    plan.manual.sort_by(|a, b| a.name.cmp(&b.name));
    plan.disabled.sort_by(|a, b| a.name.cmp(&b.name));

    // --- 3. dependency resolution and blocking (E010) ---------------------------------
    let manual_names: BTreeSet<&str> = plan.manual.iter().map(|m| m.name.as_str()).collect();
    let disabled_names_set: BTreeSet<&str> =
        plan.disabled.iter().map(|m| m.name.as_str()).collect();
    let rejected_names: BTreeSet<&str> = plan
        .rejected
        .iter()
        .filter_map(|r| r.name.as_deref())
        .collect();
    let mut blocked: BTreeMap<String, BlockedMod> = BTreeMap::new();
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();

    // Deterministic iteration: startup is a BTreeMap keyed by name.
    for (name, mod_) in &startup {
        let mut resolved: BTreeSet<String> = BTreeSet::new();
        let mut failure: Option<(Diagnostic, Vec<String>)> = None;
        for dep in &mod_.manifest.dependencies {
            let target = startup.get(&dep.name);
            let reason: Option<(Diagnostic, Vec<String>)> = match target {
                Some(target) => {
                    if let Some(req) = dep.version {
                        if !req.satisfied_by(target.manifest.version) {
                            Some((
                                Diagnostic::new(
                                    ErrorCode::E010,
                                    format!(
                                        "dependency '{}' {} not satisfied (found {})",
                                        dep.name, req, target.manifest.version
                                    ),
                                ),
                                vec![name.clone(), dep.name.clone()],
                            ))
                        } else {
                            resolved.insert(dep.name.clone());
                            None
                        }
                    } else {
                        resolved.insert(dep.name.clone());
                        None
                    }
                }
                None => {
                    let class = if manual_names.contains(dep.name.as_str()) {
                        "is manual (not loaded at startup)"
                    } else if disabled_names_set.contains(dep.name.as_str()) {
                        "is disabled"
                    } else if rejected_names.contains(dep.name.as_str()) {
                        "was rejected (duplicate name)"
                    } else {
                        "is not installed"
                    };
                    Some((
                        Diagnostic::new(
                            ErrorCode::E010,
                            format!("dependency '{}' {}", dep.name, class),
                        ),
                        vec![name.clone(), dep.name.clone()],
                    ))
                }
            };
            match reason {
                Some(reason) => {
                    if dep.optional {
                        warnings.push(format!(
                            "optional dependency '{}' {}; continuing",
                            dep.name, reason.0.message
                        ));
                    } else if failure.is_none() {
                        failure = Some(reason);
                    }
                }
                None => {
                    if let Some(target) = target {
                        if target.manifest.load == LoadMode::Startup {
                            resolved.insert(dep.name.clone());
                        }
                    }
                }
            }
        }
        edges.insert(name.clone(), resolved.into_iter().collect());
        if let Some((diagnostic, chain)) = failure {
            blocked.insert(
                name.clone(),
                BlockedMod {
                    name: name.clone(),
                    dir: mod_.dir.clone(),
                    state: ModState::Blocked,
                    diagnostic,
                    chain,
                },
            );
        }
    }

    // --- 4. cycles (E019) -------------------------------------------------------------
    let cycle_sccs = find_cycles(&startup, &edges, &blocked);
    for (members, path) in cycle_sccs {
        let message = format!("dependency cycle: {}", path.join(" -> "));
        for member in members {
            if let Some(mod_) = startup.get(&member) {
                blocked.entry(member.clone()).or_insert_with(|| BlockedMod {
                    name: member.clone(),
                    dir: mod_.dir.clone(),
                    state: ModState::Blocked,
                    diagnostic: Diagnostic::new(ErrorCode::E019, message.clone()),
                    chain: rotate_chain(&path, &member),
                });
            }
        }
    }
    // A blocked dependency blocks its dependents; iterate to a fixpoint.
    propagate_blocked(&startup, &edges, &mut blocked);

    // --- 5. deterministic topological order ------------------------------------------
    let mut ordered = topo_order(&startup, &edges, &blocked);
    // --- 6. conflicts (E011) and re-ordering ------------------------------------------
    let mut conflict_guard = 0usize;
    loop {
        conflict_guard += 1;
        if conflict_guard > startup.len() + 1 {
            break; // defensive: cannot loop forever
        }
        let index_of: BTreeMap<&str, usize> = ordered
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), i))
            .collect();
        let mut offender: Option<(usize, String, String)> = None;
        for (i, name) in ordered.iter().enumerate() {
            let Some(mod_) = startup.get(name) else {
                continue;
            };
            for conflict in &mod_.manifest.conflicts {
                if conflict == name {
                    warnings.push(format!(
                        "mod '{}' lists itself in conflicts (ignored)",
                        sanitize_for_line(name)
                    ));
                    continue;
                }
                if let Some(&other_index) = index_of.get(conflict.as_str()) {
                    if other_index < i {
                        offender = Some((i, name.clone(), conflict.clone()));
                        break;
                    }
                }
            }
            if offender.is_some() {
                break;
            }
        }
        let Some((index, name, conflict)) = offender else {
            break;
        };
        ordered.remove(index);
        let dir = startup
            .get(&name)
            .map(|m| m.dir.clone())
            .unwrap_or_default();
        blocked.insert(
            name.clone(),
            BlockedMod {
                name: name.clone(),
                dir,
                state: ModState::Blocked,
                diagnostic: Diagnostic::new(
                    ErrorCode::E011,
                    format!("declared conflict with '{conflict}' (loaded earlier)"),
                ),
                chain: vec![name.clone(), conflict],
            },
        );
        propagate_blocked(&startup, &edges, &mut blocked);
        // Recompute the order over the remaining unblocked mods; the earlier member is preserved by
        // the tie-break rules on the next pass.
        let mut remaining: BTreeMap<String, &DiscoveredMod> = BTreeMap::new();
        for (mod_name, mod_) in &startup {
            if !blocked.contains_key(mod_name) {
                remaining.insert(mod_name.clone(), *mod_);
            }
        }
        ordered = topo_order(&remaining, &edges, &blocked);
    }

    // One-way conflicts are a warning; conflicts against non-startup mods are warnings too.
    let final_index: BTreeMap<&str, usize> = ordered
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    for name in &ordered {
        let Some(mod_) = startup.get(name) else {
            continue;
        };
        for conflict in &mod_.manifest.conflicts {
            if conflict == name {
                continue;
            }
            if let Some(other) = startup.get(conflict) {
                if !other.manifest.conflicts.iter().any(|c| c == name) {
                    warnings.push(format!(
                        "conflict is declared one-way: '{}' -> '{}' (the other mod does not list '{}')",
                        sanitize_for_line(name),
                        sanitize_for_line(conflict),
                        sanitize_for_line(name)
                    ));
                }
                if !final_index.contains_key(conflict.as_str()) && !blocked.contains_key(conflict) {
                    warnings.push(format!(
                        "mod '{}' conflicts with '{}', which is not in the startup order",
                        sanitize_for_line(name),
                        sanitize_for_line(conflict)
                    ));
                }
            } else if !manual_names.contains(conflict.as_str())
                && !disabled_names_set.contains(conflict.as_str())
            {
                warnings.push(format!(
                    "mod '{}' declares a conflict with unknown mod '{}'",
                    sanitize_for_line(name),
                    sanitize_for_line(conflict)
                ));
            }
        }
    }

    // --- 7. assemble ------------------------------------------------------------------
    for (index, name) in ordered.iter().enumerate() {
        if let Some(mod_) = startup.get(name) {
            plan.ordered.push(PlannedMod {
                name: name.clone(),
                dir: mod_.dir.clone(),
                priority: mod_.manifest.priority,
                load: mod_.manifest.load,
                order_index: Some(index),
                dependencies: required_dep_names(&mod_.manifest),
            });
        }
    }
    plan.blocked = blocked.values().cloned().collect();
    plan.blocked.sort_by(|a, b| a.name.cmp(&b.name));

    let mut unique: BTreeSet<String> = BTreeSet::new();
    for warning in warnings {
        unique.insert(warning);
    }
    plan.warnings = unique.into_iter().collect();
    plan
}

fn required_dep_names(manifest: &Manifest) -> Vec<String> {
    let mut names: Vec<String> = manifest
        .required_dependencies()
        .map(|d| d.name.clone())
        .collect();
    names.sort();
    names.dedup();
    names
}

fn planned(mod_: &DiscoveredMod, order_index: Option<usize>) -> PlannedMod {
    PlannedMod {
        name: mod_.manifest.name.clone(),
        dir: mod_.dir.clone(),
        priority: mod_.manifest.priority,
        load: mod_.manifest.load,
        order_index,
        dependencies: required_dep_names(&mod_.manifest),
    }
}

/// Block every mod that (transitively) requires a blocked mod; first reason wins, deterministic order.
fn propagate_blocked(
    startup: &BTreeMap<String, &DiscoveredMod>,
    edges: &BTreeMap<String, Vec<String>>,
    blocked: &mut BTreeMap<String, BlockedMod>,
) {
    loop {
        let mut changed = false;
        for (name, mod_) in startup {
            if blocked.contains_key(name) {
                continue;
            }
            let Some(deps) = edges.get(name) else {
                continue;
            };
            for dep in deps {
                if let Some(reason) = blocked.get(dep) {
                    let mut chain = vec![name.clone()];
                    chain.extend(reason.chain.iter().cloned());
                    blocked.insert(
                        name.clone(),
                        BlockedMod {
                            name: name.clone(),
                            dir: mod_.dir.clone(),
                            state: ModState::Blocked,
                            diagnostic: Diagnostic::new(
                                ErrorCode::E010,
                                format!("dependency '{}' is blocked", dep),
                            ),
                            chain,
                        },
                    );
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            return;
        }
    }
}

/// Tarjan SCC over the dependency graph, returning `(members, cycle path)` for every SCC that is a
/// cycle (more than one member, or a self-edge). Edges/vertices in blocked mods are ignored.
fn find_cycles(
    startup: &BTreeMap<String, &DiscoveredMod>,
    edges: &BTreeMap<String, Vec<String>>,
    blocked: &BTreeMap<String, BlockedMod>,
) -> Vec<(Vec<String>, Vec<String>)> {
    let mut adjacency: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, deps) in edges {
        if blocked.contains_key(name) {
            continue;
        }
        let filtered: Vec<String> = deps
            .iter()
            .filter(|d| startup.contains_key(*d) && !blocked.contains_key(*d))
            .cloned()
            .collect();
        adjacency.insert(name.clone(), filtered);
    }
    let mut state = TarjanState::default();
    for node in startup.keys() {
        if !blocked.contains_key(node) && !state.indices.contains_key(node) {
            strongconnect(node, &adjacency, &mut state);
        }
    }
    let mut out: Vec<(Vec<String>, Vec<String>)> = Vec::new();
    for scc in state.components {
        if scc.len() > 1
            || (scc.len() == 1 && adjacency.get(&scc[0]).is_some_and(|v| v.contains(&scc[0])))
        {
            let mut members = scc;
            members.sort();
            let path = cycle_path(&members, &adjacency);
            out.push((members, path));
        }
    }
    out
}

#[derive(Default)]
struct TarjanState {
    indices: BTreeMap<String, usize>,
    low: BTreeMap<String, usize>,
    stack: Vec<String>,
    on_stack: BTreeSet<String>,
    next_index: usize,
    components: Vec<Vec<String>>,
}

fn strongconnect(node: &str, adjacency: &BTreeMap<String, Vec<String>>, state: &mut TarjanState) {
    state.indices.insert(node.to_string(), state.next_index);
    state.low.insert(node.to_string(), state.next_index);
    state.next_index += 1;
    state.stack.push(node.to_string());
    state.on_stack.insert(node.to_string());
    if let Some(neighbours) = adjacency.get(node) {
        for next in neighbours.clone() {
            if !state.indices.contains_key(&next) {
                strongconnect(&next, adjacency, state);
                let next_low = state.low.get(&next).copied().unwrap_or(0);
                let current_low = state.low.get(node).copied().unwrap_or(0);
                state
                    .low
                    .insert(node.to_string(), current_low.min(next_low));
            } else if state.on_stack.contains(&next) {
                let next_index = state.indices.get(&next).copied().unwrap_or(0);
                let current_low = state.low.get(node).copied().unwrap_or(0);
                state
                    .low
                    .insert(node.to_string(), current_low.min(next_index));
            }
        }
    }
    let low = state.low.get(node).copied().unwrap_or(0);
    let index = state.indices.get(node).copied().unwrap_or(0);
    if low == index {
        let mut component = Vec::new();
        while let Some(top) = state.stack.pop() {
            state.on_stack.remove(&top);
            component.push(top.clone());
            if top == node {
                break;
            }
        }
        component.sort();
        state.components.push(component);
    }
}

/// Walk a cycle path starting at `members[0]` (always returns to the start).
fn cycle_path(members: &[String], adjacency: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let member_set: BTreeSet<&str> = members.iter().map(String::as_str).collect();
    let start = members[0].clone();
    let mut path = vec![start.clone()];
    let mut current = start.clone();
    for _ in 0..=members.len() {
        let next = adjacency
            .get(&current)
            .and_then(|neighbours| {
                neighbours
                    .iter()
                    .filter(|n| member_set.contains(n.as_str()))
                    .min()
            })
            .cloned();
        match next {
            Some(next) => {
                path.push(next.clone());
                if next == start {
                    return path;
                }
                current = next;
            }
            None => break,
        }
    }
    // Defensive fallback: a sorted member ring (should not happen for a non-trivial SCC).
    let mut ring: Vec<String> = members.to_vec();
    if let Some(first) = ring.first().cloned() {
        ring.push(first);
    }
    ring
}

fn rotate_chain(path: &[String], member: &str) -> Vec<String> {
    // `path` is a closed cycle `[start, ..., start]`; rotate the open ring so it begins and ends at
    // `member`, preserving the traversal direction.
    if path.len() >= 2 && path.first() == path.last() {
        let ring = &path[..path.len() - 1];
        if let Some(position) = ring.iter().position(|n| n == member) {
            let mut rotated: Vec<String> = ring[position..].to_vec();
            rotated.extend(ring[..position].iter().cloned());
            rotated.push(member.to_string());
            return rotated;
        }
    }
    vec![member.to_string()]
}

/// Deterministic topological order among unblocked mods:
/// repeatedly pick the ready node with `(priority ASC, name ASC byte order)`.
fn topo_order(
    startup: &BTreeMap<String, &DiscoveredMod>,
    edges: &BTreeMap<String, Vec<String>>,
    blocked: &BTreeMap<String, BlockedMod>,
) -> Vec<String> {
    let active: BTreeSet<String> = startup
        .keys()
        .filter(|name| !blocked.contains_key(*name))
        .cloned()
        .collect();
    let mut indegree: BTreeMap<String, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in &active {
        indegree.insert(name.clone(), 0);
    }
    for name in &active {
        let Some(deps) = edges.get(name) else {
            continue;
        };
        let mut unique: BTreeSet<&str> = BTreeSet::new();
        for dep in deps {
            if dep != name && active.contains(dep) {
                unique.insert(dep.as_str());
            }
        }
        for dep in unique {
            *indegree.get_mut(name).expect("inserted") += 1;
            dependents
                .entry(dep.to_string())
                .or_default()
                .push(name.clone());
        }
    }
    let mut ready: BTreeSet<(i32, String)> = BTreeSet::new();
    for (name, degree) in &indegree {
        if *degree == 0 {
            let mod_ = startup.get(name).expect("active mod");
            ready.insert((mod_.manifest.priority, name.clone()));
        }
    }
    for list in dependents.values_mut() {
        list.sort();
    }
    let mut ordered = Vec::with_capacity(active.len());
    while let Some((priority, name)) = ready.iter().next().cloned() {
        ready.remove(&(priority, name.clone()));
        if let Some(list) = dependents.get(&name) {
            for dependent in list {
                if let Some(degree) = indegree.get_mut(dependent) {
                    *degree -= 1;
                    if *degree == 0 {
                        let priority = startup
                            .get(dependent)
                            .map(|m| m.manifest.priority)
                            .unwrap_or(0);
                        ready.insert((priority, dependent.clone()));
                    }
                }
            }
        }
        ordered.push(name);
    }
    // After cycle removal every active node must be orderable; keep a deterministic leftover append
    // as a safety net rather than silently dropping mods.
    if ordered.len() != active.len() {
        let mut leftover: Vec<String> = active
            .iter()
            .filter(|name| !ordered.contains(*name))
            .cloned()
            .collect();
        leftover.sort_by(|a, b| {
            let pa = startup.get(a).map(|m| m.manifest.priority).unwrap_or(0);
            let pb = startup.get(b).map(|m| m.manifest.priority).unwrap_or(0);
            pa.cmp(&pb).then_with(|| a.cmp(b))
        });
        ordered.extend(leftover);
    }
    ordered
}

/// Resolve a dependency's version requirement against a found manifest, for `/list` and diagnostics.
pub fn dependency_satisfied(dep: &Dependency, found: Version) -> bool {
    match dep.version {
        Some(req) => req.satisfied_by(found),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Dependency, LoadMode, Manifest, ManifestContext, Version, VersionReq};

    pub(crate) fn manifest(name: &str, priority: i32, deps: Vec<Dependency>) -> Manifest {
        let src = format!(
            r#"return {{ name = "{name}", version = "1.0.0", author = "tests", apiVersion = 1 }}"#
        );
        let mut manifest = crate::manifest::parse_manifest(&src, &ManifestContext::default())
            .unwrap_or_else(|e| panic!("test manifest: {e}"));
        manifest.priority = priority;
        manifest.dependencies = deps;
        manifest.load = LoadMode::Startup;
        manifest
    }

    fn dep(name: &str) -> Dependency {
        Dependency {
            name: name.to_string(),
            version: None,
            optional: false,
        }
    }

    fn mod_(name: &str, priority: i32, deps: Vec<Dependency>) -> DiscoveredMod {
        DiscoveredMod::new(name, manifest(name, priority, deps))
    }

    #[test]
    fn priority_then_name_orders_deterministically() {
        let input = vec![
            mod_("zeta", 100, vec![]),
            mod_("alpha", 100, vec![]),
            mod_("early", 10, vec![]),
        ];
        let plan = plan_load_order(&input, &[]);
        assert_eq!(plan.order_names(), vec!["early", "alpha", "zeta"]);
    }

    #[test]
    fn dependencies_force_order_despite_priority() {
        let input = vec![
            mod_("base", 900, vec![]),
            mod_("consumer", 0, vec![dep("base")]),
        ];
        let plan = plan_load_order(&input, &[]);
        assert_eq!(plan.order_names(), vec!["base", "consumer"]);
    }

    #[test]
    fn missing_dependency_blocks_dependent() {
        let input = vec![mod_("aa", 100, vec![dep("missing")])];
        let plan = plan_load_order(&input, &[]);
        assert!(plan.ordered.is_empty());
        assert_eq!(plan.blocked.len(), 1);
        assert_eq!(plan.blocked[0].name, "aa");
        assert_eq!(plan.blocked[0].diagnostic.code, ErrorCode::E010);
        assert_eq!(plan.blocked[0].chain, vec!["aa", "missing"]);
    }

    #[test]
    fn optional_missing_dependency_is_warning() {
        let mut d = dep("missing");
        d.optional = true;
        let input = vec![mod_("aa", 100, vec![d])];
        let plan = plan_load_order(&input, &[]);
        assert_eq!(plan.order_names(), vec!["aa"]);
        assert!(plan
            .warnings
            .iter()
            .any(|w| w.contains("optional dependency")));
    }

    #[test]
    fn cycle_blocks_every_member_with_e019() {
        let input = vec![
            mod_("aa", 100, vec![dep("bb")]),
            mod_("bb", 100, vec![dep("aa")]),
        ];
        let plan = plan_load_order(&input, &[]);
        assert!(plan.ordered.is_empty());
        assert_eq!(plan.blocked.len(), 2);
        for blocked in &plan.blocked {
            assert_eq!(blocked.diagnostic.code, ErrorCode::E019);
            assert!(blocked.diagnostic.message.contains("dependency cycle"));
        }
    }

    #[test]
    fn duplicate_name_rejects_all_and_is_order_independent() {
        let mut m1 = manifest("dup", 100, vec![]);
        m1.author = "one".to_string();
        let mut m2 = manifest("dup", 200, vec![]);
        m2.author = "two".to_string();
        let a = plan_load_order(
            &[
                DiscoveredMod::new("z_dir", m1.clone()),
                DiscoveredMod::new("a_dir", m2.clone()),
            ],
            &[],
        );
        let b = plan_load_order(
            &[
                DiscoveredMod::new("a_dir", m2),
                DiscoveredMod::new("z_dir", m1),
            ],
            &[],
        );
        assert_eq!(a, b);
        assert_eq!(a.rejected.len(), 2);
        assert!(a
            .rejected
            .iter()
            .all(|r| r.diagnostics[0].code == ErrorCode::E017));
    }

    #[test]
    fn disabled_mod_is_not_ordered_and_blocks_dependents() {
        let input = vec![
            mod_("base", 100, vec![]),
            mod_("child", 100, vec![dep("base")]),
        ];
        let plan = plan_load_order(&input, &["base".to_string()]);
        assert_eq!(plan.disabled.len(), 1);
        assert_eq!(plan.ordered.len(), 0);
        assert_eq!(plan.blocked.len(), 1);
        assert_eq!(plan.blocked[0].name, "child");
    }

    #[test]
    fn manual_mods_are_not_in_startup_order() {
        let mut manual = manifest("tool", 1, vec![]);
        manual.load = LoadMode::Manual;
        let plan = plan_load_order(
            &[
                DiscoveredMod::new("tool", manual),
                mod_("auto", 100, vec![]),
            ],
            &[],
        );
        assert_eq!(plan.order_names(), vec!["auto"]);
        assert_eq!(plan.manual.len(), 1);
        assert_eq!(plan.manual[0].name, "tool");
    }

    #[test]
    fn conflict_blocks_the_later_loaded_mod() {
        let mut a = manifest("aaa", 10, vec![]);
        a.conflicts = vec!["bbb".to_string()];
        let mut b = manifest("bbb", 20, vec![]);
        b.conflicts = vec!["aaa".to_string()];
        let plan = plan_load_order(
            &[DiscoveredMod::new("aaa", a), DiscoveredMod::new("bbb", b)],
            &[],
        );
        assert_eq!(plan.order_names(), vec!["aaa"]);
        assert_eq!(plan.blocked.len(), 1);
        assert_eq!(plan.blocked[0].name, "bbb");
        assert_eq!(plan.blocked[0].diagnostic.code, ErrorCode::E011);
    }

    #[test]
    fn version_mismatch_message_matches_spec_example() {
        let mut hud = manifest("hud_widget", 100, vec![]);
        hud.version = Version::new(0, 9, 2);
        let mut consumer = manifest("mission_timer", 100, vec![]);
        consumer.dependencies = vec![Dependency {
            name: "hud_widget".to_string(),
            version: Some(VersionReq::parse(">=1.0.0").expect("req")),
            optional: false,
        }];
        let plan = plan_load_order(
            &[
                DiscoveredMod::new("hud_widget", hud),
                DiscoveredMod::new("mission_timer", consumer),
            ],
            &[],
        );
        let blocked = &plan.blocked[0];
        assert_eq!(blocked.name, "mission_timer");
        assert_eq!(
            blocked.diagnostic.message,
            "dependency 'hud_widget' >=1.0.0 not satisfied (found 0.9.2)"
        );
    }

    #[test]
    fn dependent_of_cycle_propagates_chain() {
        let input = vec![
            mod_("aa", 100, vec![dep("bb")]),
            mod_("bb", 100, vec![dep("aa")]),
            mod_("cc", 100, vec![dep("aa")]),
        ];
        let plan = plan_load_order(&input, &[]);
        assert_eq!(plan.blocked.len(), 3);
        let c = plan.blocked.iter().find(|b| b.name == "cc").expect("cc");
        assert_eq!(c.diagnostic.code, ErrorCode::E010);
        assert_eq!(c.chain[0], "cc");
        assert!(c.chain.contains(&"aa".to_string()));
    }

    #[test]
    fn disabled_list_parser_handles_comments_and_blank_lines() {
        let parsed = parse_disabled_list("# disabled by user\nfoo_bar\n\n  baz-1  \n# another\n");
        assert_eq!(parsed, vec!["foo_bar", "baz-1"]);
    }

    #[test]
    fn output_is_permutation_independent() {
        let input = vec![
            mod_("aa", 100, vec![dep("bb")]),
            mod_("bb", 50, vec![]),
            mod_("cc", 100, vec![]),
            mod_("dd", 10, vec![dep("cc")]),
        ];
        let plan_a = plan_load_order(&input, &[]);
        let mut reversed = input.clone();
        reversed.reverse();
        let plan_b = plan_load_order(&reversed, &[]);
        assert_eq!(plan_a, plan_b);
        assert_eq!(plan_a.order_names(), vec!["bb", "aa", "cc", "dd"]);
    }
}
