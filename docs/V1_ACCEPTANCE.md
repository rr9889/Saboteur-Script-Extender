# SABSE v1.0 delivery contract

User-authorized 2026-11-17: pursue the v1.0 acceptance gates, including reversible deployment,
bounded game launches, and live experiments. The implementation began as DeepSeek's SAB Script
Extender project. The frozen M0/M1 baseline is `8b98d41`; the v1.0 candidate remains an uncommitted
working-tree change and must be preserved. The final package is staged and installed as `v1.0.0`.

## Gate status

| Gate | Acceptance | State |
|---|---|---|
| G0 baseline | Workspace checks, 898/26 catalogue fixtures, executable signature gate | PASS |
| G1 lifecycle | Live Lua output/require/tick and a game transition observation; limits recorded | PASS, limited |
| G2 runtime | Shared Lua runtime, owned resources, attributed faults, disable/reload cleanup in float Lua | PASS |
| G3 engine integration | Real ASI/thread registration, build catalogue, existing ASI coexistence | PASS |
| G4 native SDK | Versioned C ABI, metadata/hash validation, sample plugin load/action and VM-ready notification | PASS |
| G5 persistence | Explicit identities, sidecar roundtrip/isolation, schema migration and game-load callback bridge | PASS, limited |
| G6 UI/input | Owned menu/prompts/input, live interaction, setting update and cleanup | PASS |
| G7 engine/content | Typed read facade, live existing-resource mission, reference preflight and placement-tool project roundtrip/stage | PASS, reference-only |
| G8 authoring tools | CLI, runtime diagnostics, event/resource counts and per-mod callback timings | PASS |
| G9 release | Rollback/reinstall, clean working-tree build, offline checks, live matrix and three sample mods | PASS, with lifecycle limits |

The release editor at the Saboteur Level Editor source release (github.com/rr9889/saboteur-level-editor) produced a real v2 project
from this game install. Its Workshop GUI opened that project, selected an object, moved it, undid/redid,
saved, reopened, and staged it; the editor report passed its static checks. SABSE imported the GUI-saved
project and verified both input-pack hashes against the real game directory. The marker remains
reference-only because this editor release omits most object-name mappings; no staged override was
installed in the game. The separate live survey mission resolves and completes against an existing
game object. See `docs/CONTENT_INTEGRATION.md` and `docs/V1_HANDOFF_2026-11-17.md`.

## Evidence

- Full `pwsh -NoProfile -File ci/check.ps1 -Full` passed. It includes fmt, clippy with warnings
  denied, workspace build/tests, i686 release build, fake-host selftest and M1 smoke, 898/26 fixture
  validation, static-CRT/import checks, the committed-baseline fresh export, and the 201-file isolated
  current-working-tree export at `%TEMP%/sabse-working-tree-export-20261117-031345`. Exact artifact
  hashes are enforced in the canonical tree; the relocated copy checks recorded sizes and static
  imports because its release hashes differ after relocation.
- Live logs and captures are under ignored `output/v1/`. `live-run-6.log` records RC4 PID 7336,
  a normal-mode boot, 898/898 binding validation, all three sample mods active, ExamplePlugin loaded
  and its action delivered. After Continue/Load returned to gameplay, all three mods were disabled and
  rebuilt by the adapter; the game stayed responsive and exited cleanly with code 0.
- Final `v1.0.0` smoke: `watchdog/v1.0.0-final-run.log` records PID 10104, normal-mode boot,
  supported executable, 898/898 bindings, all three sample mods, ExamplePlugin load/action, and exit
  code 0 after 24 seconds. The process responded throughout and wrote `CLEAN-SHUTDOWN exit`.
- `run6-escape.jpg` records the game menu. `run3-mod-key.jpg` records the owned “Photo location
  saved” HUD prompt. Earlier live probes exercised the camera setting update, sample survey mission,
  sidecar save/load with distinct IDs, migration, and runtime command/hook/timer/error-budget cleanup.
- The RC3 hang is captured in `watchdog/live-run-4.log`: after the game window stopped responding,
  the watchdog recorded `UNRESPONSIVE` and killed its process tree at the 20-second threshold. A
  separate blocked-window harness also passed. RC4's `live-run-6.log` ends `EXIT ... code=0` and
  `DONE ... result=exited`; `breadcrumb.txt` records `CLEAN-SHUTDOWN exit`.
- Before launch, 32 retail profile/config files were hash-manifested. After the final `v1.0.0` run,
  all 32 still match and there are no extra retail save files
  (`output/v1/evidence/save-integrity-after-final-run.json`). No stock game save writer was invoked.
  Sidecar test data is preserved under
  `output/v1/evidence/live-state-cosaves-run6/`.
- The deployment ledger restored all 13 owned files during rollback verification, then installed
  RC4 and upgraded to final `v1.0.0`. Current `deploy.py status`: 13 owned, no drift/recovery, game
  not running. The existing `sab_asi.asi` remains present and is chained by the live core.
- `ci/sabse_cli_test.py` covers six editor/resource/request cases; the live adapter diagnostics probe
  records callback counts and timing (`live-run-5.log` and its adjacent evidence).

## Limits

G1 confirms a Continue/Load transition and adapter rebuild in one process. It does not establish the
VM publication cadence for every checkpoint/level path. G5 verifies the extender's explicit sidecar
roundtrip, ID isolation, migration, callback rehooking and a real game-load callback path; it does not
claim that the stock profile writer was invoked in this acceptance run. G7 verifies the editor project's
reference-data handoff and external staging; it does not verify installing that staged override in a
running game.

Native plugins execute trusted in-process code; Lua protected calls cannot contain native memory
corruption. The watchdog kills a process whose Windows main window stops responding; a render or
simulation stall that keeps the message loop responsive needs a separate game-frame heartbeat.
Content support is read-only/reference-only for existing resources. Arbitrary collision, navigation,
terrain, or object-placement authoring is not part of the verified runtime.
