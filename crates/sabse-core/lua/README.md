# Shared Lua runtime

`runtime.lua` is production source shared by the in-game adapter and the fake host. It contains no
addresses, file access or engine ABI assumptions. Loading the chunk returns a factory:

```lua
local factory = assert(loadstring(runtime_source, '@SABSE/runtime.lua'))()
local runtime = factory(host, { generation = 1 })
local ok, api_or_error = runtime.load(validated_manifest, entry_source)
runtime.tick(0.016) -- host-normalized finite, nonnegative seconds
runtime.emit('vehicle_enter', vehicle_handle)
```

The native adapter supplies these host services; absent optional services report unavailable capabilities:

| Service | Contract |
|---|---|
| `log(mod_id, level, text)` | Attributed output; exceptions in logging are contained |
| `storage_write(save_id, mod_id, json)` | Return `true`, or `false,error`; implement atomic replace and path validation in the host |
| `storage_read(save_id, mod_id)` | Return JSON text; `nil` means absent; `nil,error` means failure |
| `engine` | Table of approved engine API namespaces; no private pointers |
| `hud(mod_id, text, seconds)` | Optional owner-aware HUD delivery; returns delivery status |
| `key_down(key)` | Optional input adapter; return a boolean |
| `cleanup(mod_id)` | Optional removal of host-owned mod resources on disable/reload |
| `capabilities` | Optional additional capability booleans; advertise only implemented services |
| `clock()` | Optional monotonic seconds source for per-mod callback profiling; `os.clock()` is the fallback |

The factory options are `generation`, `error_budget` (default 3), `error_window` (60 seconds),
`instruction_budget` (200,000 Lua instructions per callback; 0 disables), and `callback_limit` (1,000
due timers per tick). Tick elapsed time comes from the host; **the runtime does not assume an engine
callback supplies dt as its first argument**.

## Core operations

- `load({id, entry?, state_version?, config?}, source)` returns `true,mod_api` or `false,error`. The
  caller validates the complete manifest/dependency plan using `sabse-modmodel` first. Syntax/load
  failures disable the mod and remove any registrations created before failure.
- `disable(id, reason?)`, `reload(id, source?)`, `shutdown()` remove owned events, timers, commands,
  hooks and host resources. Reload preserves the previous state table's contents before the new entry
  executes. Disabled API objects cannot create new registrations.
- `emit(name, ...)` dispatches a snapshot in registration order; modifications during dispatch apply
  to subsequent emissions. A mod disabled during dispatch is skipped immediately. Event recursion is
  bounded to 16 levels.
- `tick(dt)` emits `tick` and runs due timers in registration order. Repeating timers run at most once
  per tick, then schedule relative to current time; they do not cause catch-up storms.
- `command(name, ...)` returns `true,results...` or `false,error` with nil arguments/results preserved.
- `save(string_save_id)` / `restore(string_save_id)` transport strict JSON through the storage adapter.
  State envelopes contain `version` and `state`. Each mod can register a migration function; a mismatched
  version without a migration is refused, preserving the current state. Save identity must be a string
  to avoid losing large identifiers through the game's float Lua numbers.
- `snapshot()` returns runtime version/generation/time and sorted mod status/error reports.
- `profile(true)` starts per-mod callback timing and resets its counters; `profile(false)` stops sampling.
  Profiling is off by default. `diagnostics()` lists mod errors/resources, event listeners, timers,
  commands, hook owners and each mod's callback count/total/last/maximum seconds. Timing covers guarded
  load, event, timer, command and hook callbacks; it does not profile native engine calls.

## Per-mod API

Each mod executes in its own environment with `SABSE` pointing to its owned API. The environment
inherits the game globals and is **not a security sandbox**. Local mods are trusted code.

```lua
SABSE.state.visits = SABSE.state.visits or 0
SABSE.on('vehicle_enter', function(vehicle)
    SABSE.state.visits = SABSE.state.visits + 1
    SABSE.log('Vehicle visits: ' .. SABSE.state.visits)
end)
SABSE.command('example.count', function() return SABSE.state.visits end)
SABSE.after(2, function() SABSE.hud('Example mod ready', 3) end)
SABSE.migrate(function(old_version, state, new_version) return state end)
```

API fields: `version`, `api_version`, `mod_id`, `generation`, `state`, `config`, `engine`, `json`.
Functions: `capability(name)`, `log(text,level?)`, `on(event,fn)`, `off(id)`, `emit(event,...)`,
`after(seconds,fn)`, `every(seconds,fn)`, `cancel(id)`, `command(name,fn)`, `hook(table,key,fn)`,
`hud(text,seconds?)`, `key_down(key)`, `migrate(fn)`.

## In-game author diagnostics

The adapter consumes one trusted Lua chunk from `SABSE/command.lua` on the game thread and removes the
file before execution. Use it to start profiling:

```lua
SABSE.profile(true)
```

After the game has run for the interval being measured, write a second chunk that calls
`SABSE.diagnostics()`. The returned report is a snapshot: `mods` contains load/error/resource and
callback timing rows; `events`, `timers`, `commands` and `hooks` contain their current owners. To emit
a compact timing report through the normal SABSE log:

```lua
local report = SABSE.diagnostics()
for _, mod in ipairs(report.mods) do
  local p = mod.performance
  SABSEHost.Log('diagnostics', mod.id, string.format(
    'enabled=%s errors=%d active_resources=%d calls=%d total_ms=%.3f max_ms=%.3f',
    tostring(mod.enabled), mod.errors, mod.active_resources, p.calls,
    p.total_seconds * 1000, p.max_seconds * 1000))
end
for _, event in ipairs(report.events) do
  SABSEHost.Log('diagnostics', 'event', event.name .. ' listeners=' .. event.count)
end
SABSE.profile(false)
```

Profiling is disabled by default. It samples guarded Lua callbacks and does not time native work
performed inside an engine binding.

Hook callbacks receive `next,...`. Hooks compose in registration order; calling `next` twice returns
the same result and does not execute the underlying engine operation twice. If a hook fails after
calling `next`, fallback returns the cached result. A failing original is not retried. Removing the
final hook restores the original only if the current table field is still SABSE's wrapper, so an
external replacement is not overwritten silently.

Every entry/callback runs under `xpcall` with mod/file attribution and a traceback. Repeated failures
within the error window disable that mod. The optional instruction hook interrupts ordinary runaway
Lua loops and restores any previous debug hook. It is not preemption for native C calls and cannot
contain a malicious trusted script deliberately swallowing errors or replacing debug hooks. It does
not protect against native memory faults.

JSON uses deterministic sorted object keys, preserves null through `json.null`, and provides
`json.array()` to distinguish an empty array from an empty object. The parser never evaluates Lua.
It rejects duplicate keys, malformed numbers/escapes, nonfinite numbers, cycles, sparse numeric tables,
depth above 64 and payloads above 1 MiB. Numbers retain the host's float precision.

## Evidence

`cargo test -p sabse-fakehost --test runtime_v1` executes this exact source in the vendored Lua 5.1.0
float VM. Nine integration tests cover ownership/cleanup, error attribution and auto-disable,
hook composition and exactly-once original calls, reload state, save identities and migration,
strict JSON/Unicode, instruction budget and prior-hook restoration, and repeated registration reuse.
These are offline runtime results; game lifecycle, native adapter and storage atomicity require their
own integration evidence.
