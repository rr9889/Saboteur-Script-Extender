# Stream State Watch

This read-only example samples explicit names passed to the game's existing `Util.IsBlockLoaded` and
`Util.IsCustomTagLoaded` Lua bindings. It logs each name's initial result and later changes, with the
player position/interior when those queries are available. Use `streamwatch.status` to print the current
watch-list state.

Configure `block_keys` and `static_tags` with semicolon-, comma-, or newline-separated values. `block_paths` remains accepted as a compatibility alias. The watcher accepts at most eight of each and samples no faster than once per second. Shipped-script `.wsd` and static-tag names are examples of accepted query inputs, not targets for the rooftop LOD issue.


The retail executable confirms `IsBlockLoaded` searches the manager's `PblTree<WSStreamBlock>`; terrain cells are indexed in that same tree with an enumerated key. Shipped scripts establish `.wsd` string inputs. The Lua string/hash for a particular `France_Streamblock_<id>` cell is not yet known, so do not guess it from a baked mesh name or pack path. `IsCustomTagLoaded` checks static entity-tag names. A loaded result does not prove an individual object is visible, at a particular LOD, or being simulated. See the rendering-research evidence file `Documents/Saboteur Rendering Research/evidence/lua-block-tree-trace-2026-11-19.md`.

