# SABSE example mods

These independent mods exercise the shared runtime and typed engine facade. They query existing game
objects and keep their own state; they do not change game archives, spawn mission assets, grant game
rewards or claim a complete gameplay overhaul. Install through SABSE's mod deployment tooling.

| Mod | Commands | Demonstrated feature |
|---|---|---|
| `stealth_observer` | `stealth.stats` | Configurable sampling of disguise transitions and escalation changes; persistent counters |
| `mission_pack` | `survey.start <existing_object_name>`, `survey.status`, `survey.cancel` | A reach-location mission with persistent active/completed state and owned HUD/event output |
| `camera_tools` | `photo.bookmark [label]`, `photo.count`, `photo.focus` | Photo location/yaw bookmarks, camera focus inspection, configurable F11 input and HUD feedback |
| `stream_state_watch` | `streamwatch.status` | Read-only watch list for WSD block and static entity-tag load transitions, with player location context |
| `tourism_mode` | `tourism.next`, `tourism.previous`, `tourism.select`, `tourism.drop`, `tourism.return`, `tourism.status`, `tourism.show`, `tourism.hide` | Vanilla-HUD Paris landmark cycle and guarded sky-drops |

`survey.start` requires the real name of a currently loaded game object or locator; a missing object is
reported without starting the objective. The destination is recorded as a position. Reaching within
the configurable arrival radius completes the objective and emits `survey.completed`; this is a
mod-owned objective and does not replace a stock mission or alter stock progression.

The photo tool records the player's location and angle for planning a shot. Its focus command reads
the engine's focus flag. It does not claim to provide a free camera or camera transform editing.
F11 defaults to virtual key 122 and only bookmarks on the rising edge. Set `bookmark_key` to 0 to
disable the shortcut. At most 100 bookmarks are retained.

`stream_state_watch` samples only explicitly configured WSD paths and static entity tags, at one second
or slower. It logs initial state and transitions, adding the player's position/interior when available.
This distinguishes resource loading changes for a known block or tag; it cannot say whether an
individual building or NPC was render-culled or simulated. Its query keys have not been mapped to
France terrain streamblock cells; see [`stream_state_watch/README.md`](stream_state_watch/README.md).

All persistent state contains numbers, strings, booleans and tables, never session object handles.
Persistence is supplied by the SABSE host adapter; the mods themselves perform no file IO.

Tourism Mode's command-file workflow, safety behavior, native HUD presentation, and coordinate evidence
are documented in [`tourism_mode/README.md`](tourism_mode/README.md).

Offline evidence: `cargo test -p sabse-fakehost --test engine_v1` validates its manifests through the
actual Rust manifest model, runs the real shared Lua runtime with the selected entry-file fixtures, and
checks state persistence, mission completion, key edge handling, command ownership and cleanup.
Engine stubs in that test obey the binding contracts listed in `crates/sabse-core/lua/ENGINE.md`;
that evidence does not establish live game behavior.
