# Typed engine read facade

`engine.lua` returns `factory(globals, options)`. Supply the game's `_G` and a generation function:

```lua
local engine = engine_factory(_G, { generation = function() return current_generation end })
local runtime = runtime_factory({ engine = engine, ... })
local player, error = engine.player()
local position, error = engine.position(player)
```

The factory resolves namespaces/functions dynamically. Missing capabilities are explicitly reported.
Every engine call is a Lua `pcall`; native access violations remain the native host's responsibility.
This module has **no mutation methods and no native memory reads**.

| Facade method | Verified published binding | Evidence in notes repo |
|---|---|---|
| `named(name)`, `player()` | `Util.GetHandleByName(name)`; player name `Saboteur` | `docs/saboteur-luacd/src/Includes/WRAPPER_Actor.lua:137`; `data/lua_registration_map.tsv`, Util/GetHandleByName |
| `position(ref)` | `Object.GetPosition(handle)` -> X,Y,Z | `docs/saboteur-luacd/src/Experimental/Checkpoint.lua:47` |
| `angle(ref)` | `Object.GetAngle(handle)` | `docs/sab-engine-lua-seam/21-family-utility-saveload-object.md` Object table; registration map |
| `health(ref)` | `Object.GetHealth(handle)` | `docs/sab-engine-lua-seam/21-family-utility-saveload-object.md:302` |
| `alive(ref)` | `Object.IsAlive(handle)` | Same Object table; shipped `Missions/P1FP_Jailbreak.lua:971` |
| `disguised(ref)` | `Actor.IsDisguised(handle)` | `docs/saboteur-luacd/src/Missions/P1FP_Jailbreak.lua:977`; seam doc 10 row 165 |
| `vehicle(ref)` | `Actor.GetVehicle(handle)` | Registration map Actor/GetVehicle and seam doc 10 |
| `escalation()` | `Suspicion.GetEscalation()` | Registration map Suspicion/GetEscalation; seam doc 12 |
| `camera_focus()` | `FocusPt.GetForceCameraFocus()` | `docs/sab-engine-lua-seam/18-family-cinematics-camera-face.md:89` (confirmed signature; no corpus callers) |
| `interior()` | `Util.GetPlayersInterior()` | `docs/sab-engine-lua-seam/21-family-utility-saveload-object.md:174` (shipped zero-argument caller; semantics partly open) |
| `block_loaded(key)` | `Util.IsBlockLoaded(key)` | `docs/saboteur-luacd/src/Missions/Act_3_Mission_2.lua:1450`; lookup in `PblTree<WSStreamBlock>` at manager `+0x5DC`; terrain-cell string/hash mapping remains open |
| `custom_tag_loaded(tag)` | `Util.IsCustomTagLoaded(tag)` | `docs/saboteur-luacd/src/Missions/CFP_GiselleRescue.lua:99`; static entity-tag loaded-state query |

The facade does not invent `Actor.GetPlayer`; the shipped player acquisition path is name lookup.
Presence of a published binding is reported as a capability, not as evidence that a player/world
object currently exists or that every individual query will succeed.

`named` and `player` return `{ handle, name?, generation }`, or `nil,error`. Any operation on a
reference from an earlier generation is refused before calling the engine. `vehicle` returns another
such reference. Do not persist these tables. Normal polling should reacquire the player each time.

`position` returns `{x,y,z}` with finite numeric values. `angle`, `health`, `escalation` require finite
numbers. `alive`, `disguised` and `camera_focus` normalize Lua booleans and numeric 0/1, avoiding Lua's
truthiness pitfall where numeric zero is true. Other results are rejected explicitly.

`block_loaded(key)` and `custom_tag_loaded(tag)` also normalize booleans and numeric 0/1. The former
searches the retail manager's `PblTree<WSStreamBlock>`; shipped Lua uses `.wsd` string keys, and the
terrain loader uses the same tree with an enumerated cell key. The string/hash mapping for a particular
terrain cell remains open. A loaded block/tag does not prove a particular object is rendered, visible,
simulated, or resident in the current render list. Use known keys to separate some block-residency cases
from render culling.

`inspect(ref)` and `player_snapshot()` return available position/angle/health/alive/disguised values
plus an `errors` map for unavailable or malformed fields. They never fabricate success/default zeroes.
`capability(name)` and `capabilities()` report binding presence. `distance(position,position)` is a
pure vector-distance helper used by the survey example.

The shared Lua/fakehost tests prove contract plumbing, normalized booleans, per-generation refusal,
sample mod composition and no attempted setters. They do not prove engine implementation behavior;
live evidence must be recorded separately by the adapter's integration session.
