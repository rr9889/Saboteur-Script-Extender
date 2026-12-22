# Paris Tourism Mode

Tour Tourism Mode through the SABSE game-thread command file. The native HUD prompt is drawn with
the game's own prompt widget and fonts; the mod adds no texture, archive, or save-format changes.

Stops cycle in this order: Eiffel Tower, Notre-Dame, Arc de Triomphe, Sacré-Cœur. `tourism.next`,
`tourism.previous`, and `tourism.select` update the selected card. `tourism.drop` starts the selected
sky-drop, `tourism.return` goes to the previously verified Belle de Nuit exterior, and
`tourism.status` reports the selection and drop state. Run `tourism.show` or `tourism.hide` to control
the HUD prompt.

## Use `SABSE/command.lua`

The adapter consumes one trusted Lua chunk from `<game>/SABSE/command.lua` and removes it before
execution. Put one of these lines in that file while the game is in gameplay:

```lua
SABSE.command('tourism.next')
```

```lua
SABSE.command('tourism.select', 'notre_dame')
SABSE.command('tourism.drop')
```

```lua
SABSE.command('tourism.status')
```

The in-game prompt shows the current stop and the next/drop commands. Calls run on the game thread.
The mod refuses to start another drop while one is active, refuses to move Sean from a vehicle, polls
his height until he lands, and turns fall protection off after landing. If the player falls through the
world or the landing check times out, it makes one bounded recovery attempt to Belle de Nuit. No
`PlayerTeleportToPos`, save/load-manager call, stock mission edit, or save write is used.

## Automated-test safety HUD

The shared research runner places a persistent native HUD warning before any test action:
`AUTOMATED TEST: DO NOT TOUCH THE GAME OR PRESS ANYTHING. GAME WILL CLOSE.` It verifies the
native HUD add/update log and OCR-reads the actual screen capture before it can inject the menu
continue key or stage a test command. If the text is missing, clipped, or unreadable, the runner
requests game close without sending input. `tourism.test_complete` changes the persistent gate text
to a completion/closing notice; it does not tell the user to resume touching the controls.

## Coordinate and verification notes

Live smoke on the installed game confirmed the Tourism Mode load, HUD prompt, command-file cycling,
and sky-drop/readback for Notre-Dame, Arc de Triomphe, and Sacré-Cœur. Eiffel Tower was not reached
before the watchdog's hard timeout. The three completed landings reached the configured x/z points
within a few metres, at y about 60–65. The screenshots and exact coordinates are recorded in
`output/v1/evidence/tourism-live/` and summarized in
`../../../../docs/TOURISM_MODE_RESEARCH_2026-11-17.md`.

Treat the three new stops as **landing-verified, landmark-view pending**: the screenshots establish
the surrounding live game scene, but do not conclusively show the named structure in frame. Eiffel's
starting footprint is based on the local game placement search; its Tourism Mode drop remains untested.
The research remains ongoing. Any future game-side landmark check must use the persistent HUD/OCR gate
above before any game input; offline coordinate and placement research can continue meanwhile.

This is intended for outdoor free roam. Start a trip on foot and do not trigger a game save during the
fall. The control is deliberately command-file driven, so it does not take over a game key.
