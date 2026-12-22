# `sabse-modmodel` — pure mod model for SABSE (M0)

Zero-dependency, `#![forbid(unsafe_code)]`, deterministic model crate for the SABSE v0.1 mod layer:
`manifest.lua` parsing/validation, deterministic load order and dependency semantics, per-mod error
budget, console grammar/registry, log formatting/safe-mode/`about` report.

**No Win32, no Lua, no engine, no I/O.** The crate is a pure state machine tested entirely offline; the
future `sabse-core` wires it to the real filesystem, Lua VM and console window. Frozen sources:

- `sabse-research/external-prior-art/SABSE_PRODUCT_SPEC.md` — §2 manifest + E000–E040, §3 lifecycle /
  load order / error budget / dependency semantics, §4 console grammar, §5 log + safe-mode + about.
- `sabse-research/04-architecture.md` D8 (mod layer) and D10 (events).
- `sabse-research/FREEZE.md`, `sabse-research/M0_IMPLEMENTATION_PLAN.md` M0.7/M0.8.

## Why a strict data subset for `manifest.lua`

The real file is Lua source that must `return` one table, later evaluated by the game VM in a restricted
environment (spec §2.1). This crate models it **as data first**: a documented strict subset of Lua table
literals is parsed directly. Rationale:

1. **Validation cannot execute untrusted code.** Manifest validation runs before any mod code; a pure
   parser has no `lua_State`, no `pcall` and no instruction budget to get wrong.
2. **Deterministic, attributable errors.** The parser knows the source position/field and reports every
   field error at once (spec §2.5 step 4), instead of a Lua traceback plus a half-built table.
3. **Offline testability.** Complete example manifests, all error codes and malformed-input cases are
   unit-tested without the game or a Lua host.
4. **Core keeps the same contract.** The core evaluates the real file in its restricted VM and must
   enforce the same subset/schema; if a manifest uses anything outside the subset, validation fails as
   E015 with a precise message rather than behaving differently from the model.

Subset grammar (also in `src/manifest.rs`):

```text
manifest  = ws 'return' ws table ws eof
table     = '{' ws [ item { ',' ws item } [ ',' ws ] ] '}'
item      = key ws '=' ws value | value            (* keyed fields or array elements *)
key       = [A-Za-z_][A-Za-z0-9_]*
value     = table | string | number | 'true' | 'false'
string    = '"' { '\\' ( '\\' | '"' | '\'' | 'n' | 'r' | 't' ) | any-char-except-quote/newline } '"'
          | "'" { … same … } "'"
number    = [ '-' ] digits [ '.' digits ]          (* int or float; no hex/exponent *)
ws        = whitespace | '--' line-comment | '--[[' … ']]' block-comment
```

Deliberate limits: no function calls, variables, operators, long strings, unicode escapes, computed keys,
or multiple return values. Unknown top-level fields are **warnings**; invalid types are **errors**
(spec §2.5 step 3/4).

## Modules and public API

| Module | Responsibility | Key items |
|---|---|---|
| `errors` | frozen error-code register + diagnostic helpers | `ErrorCode` (all 30 codes E000–E040), `Diagnostic`, `rejection_message` (`SABSE mod '<dir>' rejected: <CODE> <message>`), `sanitize_for_line` |
| `manifest` | strict subset parser + typed manifest + validator | `parse_manifest`, `parse_manifest_bytes`, `check_manifest_bytes`, `Manifest`, `ManifestContext`, `Version`, `VersionReq`, `Dependency`, `LoadMode`, `SettingSpec`, `validate_relative_path`, `ManifestRejected` |
| `loadorder` | discovery filter, dependency graph, cycles, deterministic order, failure semantics | `plan_load_order`, `DiscoveredMod`, `LoadPlan`, `PlannedMod`, `BlockedMod`, `RejectedMod`, `PlanCounts`, `parse_disabled_list` |
| `budget` | per-mod rolling error budget + dependency degradation | `ErrorBudget`, `BudgetConfig`, `BudgetState`, `RecordOutcome`, `EnableOutcome` |
| `console` | console grammar, tokenizer, registry, help, headless files | `classify_line`, `ShortcutCommand`, `CommandRegistry`, `CommandSpec`, `core_commands`, `MultilineBuffer`, `parse_headless_file`, `ModView`, pre-check helpers, `parse_log_level` |
| `logfmt` | exact log lines, session header fragments, safe mode, `about`, breadcrumb | `LogLine`, `LogLevel`, `LogComponent`, `LogTimestamp`, `SafeModeConfig`, `evaluate_start`, `AboutReport`, `CrashBreadcrumb`, `BuildTier`, `verify_mismatch` |
| root (`lib`) | shared lifecycle states + version constants | `ModState`, `MODEL_SCHEMA_VERSION`, `MODEL_API_VERSION`, `is_populated` |

Determinism: all maps are `BTreeMap`/`BTreeSet`, outputs are sorted by stable keys, time is **injected**
(no clocks), and the load plan is independent of discovery order (tested).

## Error-code coverage (spec Appendix A)

Raised by this crate:

| Code | Raised at |
|---|---|
| E000 | `manifest::check_manifest_bytes` / `parse_manifest_bytes` (missing/oversize/BOM/not-UTF-8) |
| E001–E009, E012–E016 | `manifest::parse_manifest` (per §2.2 field rules: name/displayName/version/author, apiVersion too new/old, gameBuilds, priority, dependency/conflict entries, entry path, load mode, settings schema, manifest shape, self-dependency) |
| E010 | `loadorder::plan_load_order` (missing/blocked/manual/disabled dependency; version unsatisfied) |
| E011 | `loadorder::plan_load_order` (declared conflict; later-loaded mod blocked) |
| E017 | `loadorder::plan_load_order` (duplicate mod name — all copies rejected) |
| E019 | `loadorder::plan_load_order` (dependency cycle via Tarjan SCC) |
| E021 | `console::CommandRegistry::register` (command/alias collision) |
| E030 | `console::require_mod` (unknown mod) |
| E031 | `console::enable_precheck` (blocked/rejected/error mod) |
| E032 | `console::enable_precheck` (re-enable lock) |
| E033 | `console::reload_precheck` (mod not active) |
| E036 | `console::parse_log_level` (bad log level) |
| E040 | `logfmt::verify_mismatch` (install-manifest mismatch diagnostic) |

Defined and message-stable, but raised by core modules (no pure-model site): **E018** (runtime path; the
shared path rule is exposed as `manifest::validate_relative_path` for the core to wrap), **E020** (entry
init/runtime budget), **E034/E035** (per-mod config).

## Test summary

`cargo test -p sabse-modmodel` (from `sabse/`): **128 tests, all passing** —
47 unit tests in the modules + integration suites `tests/manifest.rs` (23), `tests/loadorder.rs` (20),
`tests/budget.rs` (13), `tests/console.rs` (14), `tests/logfmt.rs` (11). Covered: both complete product-spec
example manifests; every raised error code; deterministic/permutation-independent ordering; cycle/missing
dep/conflict/duplicate; exact N/T budget boundaries (inclusive window, expiry at T+1, weighted re-enable,
forced reset); console quoting/escaping/multiline/headless/help; golden log lines, truncation, safe-mode
transitions, `about` rendering and breadcrumb JSON.

## Spec ambiguities and the choices made (do not silently "fix" these)

The frozen spec does not define every edge; these are documented decisions, each with a test:

1. **`requires` alias.** Task wording shows `requires = {...}`; spec §2.2 is authoritative for
   `dependencies`. Both field names are accepted (alias documented); if both appear, the last one wins.
2. **Fields with no page code** (`description` length, `notes`/`description` type, `provides` shape) have
   `—` in the spec's error column. They are reported under **E015** with a precise message rather than
   inventing a code.
3. **Missing required `apiVersion`** has no "missing" code; reported as **E005** (the field's own code).
4. **Error-window boundary.** "N errors in T seconds" is implemented as an **inclusive** rolling window
   (`now - t <= T`): an error exactly T ms old still counts. A test pins both edges.
5. **Error-budget weighting.** After a one-shot re-enable every error is weighted ×3 against the same N,
   so one further error re-disables and locks (spec §3.6 "counts 3 events"). `--force` clears lock+window.
6. **Command names.** Not specified in the spec; grammar is `[a-z][a-z0-9_.-]*` (lowercase first).
7. **Tokenizer escapes.** Only `\\`, `\"`, `\'` are escapes (as specified); an unknown `\x` stays literal
   (documented; no shell expansion).
8. **Manifest path separator.** Only `/` is accepted; any `\` is rejected as a forbidden character (also
   rejects UNC). The spec rejects UNC and `..` but does not define the separator; the model is stricter.
9. **Multiline markers** are exact trimmed lines (`--[[` / `]]--`); `]]--` outside multiline mode is an
   ordinary Lua line (not an error).
10. **Headless comments** are whole lines starting `#` or `--`; there are no inline comments, one command
    per line, and multiline chunks are rejected with the line number.
11. **Log level field.** "5-char uppercase, left-aligned" is rendered as `[INFO ]`/`[WARN ]` inside the
    brackets (the token itself is unpadded). Golden tests fix this interpretation.
12. **`PlanCounts.validated`** counts startup + manual + disabled + blocked (all manifests that passed
    validation); rejected manifests are counted separately, matching the session-header wording.
13. **Cycle chain format** uses ASCII `->` (log-line-safe) where the spec's prose uses `→`.
14. **Manifest fingerprint (spec §2.5 step 7 sha256)** is core responsibility: this crate has no crypto
    dependency; the core hashes the bytes and stores the fingerprint beside the parsed manifest.
15. **Dependency on a `load="manual"` or user-disabled mod** is blocked at startup with E010
    ("manual"/"disabled"); the spec states the outcome but not the message.
16. **Conflict resolution** blocks the later mod in the *effective* order (priority/name tie-break), then
    propagates to dependents and re-toposorts; one-way conflicts are warnings (spec §2.5 step 6).
