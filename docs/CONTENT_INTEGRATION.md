# Existing-resource authoring handoff

SABSE v1 supports reference data and read-only engine checks. It does not patch a game level or write
retail archives.

## Editor journal adapter

`tools/sabse_cli.py import-editor --project <project.json> --out <recipe.json>` accepts
`sab_placement_project` versions 1 and 2. It reads the editor's applied journal through `cursor`,
uses verified pack hashes from the project header, and converts 12-byte little-endian Position edits
into named object references when a name receipt is available. Unknown names remain reference markers.
Edits in containers with structural changes and non-Position edits are skipped. The output is always
`approved: false` and `reference_only: true`; review is required before preflight. It never issues a
game command or changes a level.

The second step is:

```powershell
python -B tools/sabse_cli.py resources --recipe <reviewed-recipe.json> --game "C:/Saboteur/The Saboteur"
```

This verifies the approved recipe's referenced asset paths and SHA-256 values against the selected
game install. It reports `runtime_objects_verified: false`: offline asset verification cannot prove
that a named object is currently loaded in a live world.

## Live object lookup

The live typed facade exposes `engine.named(name)` and `engine.position(ref)`. The sample mission
uses both before starting its mod-owned reach-location objective, and its live run completed. An
unknown or unloaded name is rejected before the objective changes state. To prepare a diagnostic
request without executing it:

```powershell
python -B tools/sabse_cli.py emit object --object "Saboteur" --out output/v1/object-request.lua
```

The generated Lua is data-quoted and written outside the game. A live-session owner may submit it as
`SABSE/command.lua`; the game adapter consumes that trusted request on the game thread. `emit` itself
does not submit the request.

## Verification boundary

The real editor release is the Saboteur Level Editor source release (github.com/rr9889/saboteur-level-editor). Its `sab_tools places`
interface created a project from this game install, planned and applied a 0.25 m Position change to
the project journal, and reopened it at revision 1. The Workshop GUI then opened that same project and
ran its Places-page workflow: select, move, undo, redo, save, reopen and stage. The GUI run log is
`output/v1/evidence/editor-handoff/gui-autotest/autotest_log.txt`; it ends with `ALL STATIC CHECKS
PASS: true`. Its staged EditNodes pack is under
`output/v1/evidence/editor-handoff/gui-autotest/editnodes_stage_1794903015/`.

SABSE imported the GUI-saved `autotest.sabproj.json` as a review-only recipe and verified the hashes of
the real `France/loosefiles_BinPC.pack` and `DLC/01/France/EditNodes/EditNodes.pack`. The editor release
does not include the full object-name catalog, so the moved object is retained as an unnamed reference
marker; no engine object name is fabricated. The resource report therefore has one marker,
`runtime_objects_verified: false`, and both pack hashes verified. The existing-resource survey mission
is a separate live proof of the runtime facade.

The staged override stayed under `output/v1/evidence/`; it was not installed into the retail game.
This verifies the editor-to-SABSE project/reference/preflight handoff and safe external stage. It does
not claim that the modified static placement was loaded into a running game.

`ci/sabse_cli_test.py` exercises six cases: journal parsing, hash-pinned asset preflight, changed-asset
refusal, malformed input refusal, rejection of hex fallback names, and safe Lua request quoting. The
actual editor project and GUI run provide the end-to-end integration evidence that the synthetic tests
cannot provide.
