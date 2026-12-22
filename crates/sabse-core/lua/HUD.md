# Native owned HUD and settings menu

`src/hud.rs` implements direct native button-prompt delivery. Every engine virtual address and entry
fingerprint is resolved from the existing `sabse-catalogue`; no new engine addresses were introduced.
ABI/layout evidence is the reference `tools/sab_asi/src/bodydrag/prompt.rs` and
`docs/bodydrag-context-prompt-investigation-2026-10-27.md` in the notes repository.

The native integration calls `hud::verify()` only after the supported-build gate. It validates
GET_HUD_OBJECT, HAS_PROMPT, ADD_PROMPT, UPDATE_PROMPT, CLEAR_PROMPT code fingerprints and the mapped
HUD_MANAGER global. `hud::show(owner,text,seconds)` queues a request; its success is not visual
confirmation. Only `hud::tick()` performs engine calls, on the game thread. `hud::cleanup(owner)`
removes that mod's request and clears only its owned native ID on the next tick.

Each owner has its own entry ID. The widget has four ordinary entries, shared with stock gameplay
and existing ASIs. If full, SABSE waits without eviction. Expired requests are cleared; widget loss
or a changed widget pointer invalidates cached IDs. The host calls `hud::invalidate()` when engine
objects genuinely change generation, so old IDs cannot accidentally clear newly allocated stock
entries. A failed native update clears its own old entry and retries later, preventing leaked IDs.

The source contains only established layout constants from the reference prompt implementation:
HUD slot 0x13, widget ready virtual function at +8, ordinary-entry count at +0xC88, and minimum widget
read window 0xC90. Heap reads are checked with VirtualQuery and ready-function pointers must map to
executable memory. Text is bounded to 120 UTF-16 units without splitting surrogate pairs; native
binding-token brackets are replaced and embedded NULs sanitized. Requests accept durations of 0..3600
seconds (zero persists), with at most 32 queued owners.

## Settings menu adapter

`menu.lua` returns `factory(host, options)` and provides `menu.tick()`, `open()` and `close()`.
Required host functions:

| Service | Meaning |
|---|---|
| `key_down(vk)` | Boolean current input state; native host should restrict this to game focus |
| `hud(owner,text,seconds)` | Queue text through the owned native HUD service |
| `cleanup(owner)` | Clear the menu's entry on close |
| `configs()` | Return settings rows `{mod,key,type,value,min?,max?,step?,choices?}` |
| `set_config(mod,key,value)` | Validate, apply and persist a change; return `true` or `false,error` |

F12 (virtual key 123) opens/closes the menu. Up/Down select a row, Left/Right edit, Enter toggles or
increments, Escape closes. Input uses rising edges; holding a key does not repeatedly edit. Settings
are sorted by mod/key. Numeric limits are respected and the host remains responsible for final schema
validation/persistence. Text settings without a choice list direct the user to the configuration file.
The owner defaults to `sabse.menu`; the native HUD shows the selected setting and controls in one line.

This menu uses the real game HUD prompt widget. It does not claim to pause gameplay or intercept stock
input exclusively. Full-screen custom panels and mouse widgets are beyond this implementation.

Offline evidence includes native text and invalid-request tests in `hud.rs` plus a real float-Lua
integration test `fakehost/tests/menu_v1.rs` covering input edges, bool/int updates, numeric bounds,
text-setting feedback and owner cleanup. Live native widget delivery requires the parent session's
own logs and visual evidence; the offline tests do not establish it.
