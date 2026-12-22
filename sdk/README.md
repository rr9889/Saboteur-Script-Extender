# SABSE native SDK

This SDK (ABI 1, API 1.1) hosts trusted Windows x86 DLLs through an append-only C interface. The
host inspects the PE export table and fixed, inline metadata from the DLL file
before `LoadLibraryExW` executes the plugin or its dependencies. It rejects
incompatible versions, malformed exports and duplicate names. Once loaded, DLLs
remain resident until process exit, including plugins that decline loading.

`include/sabse.h` is the ABI contract. `examples/ExamplePlugin` contains a complete
C plugin. Build and exercise it in a local host with:

```powershell
pwsh -File tools/native_sdk_gate.ps1
```

The gate compiles the real x86 DLL with MSVC/static CRT, inspects it, loads it in
the Rust test process, delivers VM-ready notifications across three generations,
executes a queued action, invokes plugin-registered scalar functions, rejects a
duplicate, disables it, and shuts down the manager. A second DLL compiled against
the frozen API1.0 header loads alongside the API1.1 example, establishing binary
prefix compatibility. This proves the native plugin machinery offline. It does not establish
game-thread hook correctness or any engine operation.

The API provides logging, capability discovery, bounded, generation-stamped
named-action requests and registration of plugin-owned native functions. Logging,
capability lookup and action queue services are valid for the process lifetime
and may be called from any thread. Registration is allowed only during the
plugin's Load callback and on that callback's thread. Native events/ticks,
registered-function invocation and action execution are confined
to the thread that first publishes a VM generation. Only advertise
`action.<name>` when the integrating runtime actually implements that action.

Plugins must not throw or unwind across the C ABI. They must not assume Lua or
engine pointers, and they should treat all calls as fallible. These plugins are
trusted machine code: there is no sandbox or guarantee that a native fault can
be contained. The host contains Rust panics in its own FFI services; it cannot
repair memory corruption or catch access violations in a plugin.

## Root integration

Add `pub mod native_plugins;` to `sabse-core/src/lib.rs`. Create a
`PluginManager::new(HostServices { capabilities, logger })` on the loader worker,
call `load_directory(<game>/SABSE/plugins)` before first publication, and move the
manager to the game-thread runtime. Call `publish(generation)` only after actual
VM publication, `tick(dt)` on the verified update path, and
`drain_actions(generation,budget,dispatch)` at the chosen safe execution point.
The dispatcher receives a copied `NativeAction`; it alone may invoke the Lua or
engine service named by the request and must return an SDK result code. It must
implement its own capability/argument validation as appropriate. Call
`shutdown()` only for an orderly game-thread shutdown; never from `DllMain`.

## Native functions callable from Lua (API1.1)

During `SABSEPlugin_Load`, check `SABSE_FIELD_AVAILABLE(host, register_function)`
and register a sized `SABSE_Function` descriptor. Names are local to the plugin;
the host rejects duplicate names, invalid arity and registration outside Load.
It copies the descriptor/name; the callback and its user context must remain
valid for process lifetime. There is a limit of 64 functions per plugin and 256
total. API1.0 plugins need no rebuild and continue to see the original prefix.

The root Lua bridge marshals arguments into Rust `ScalarValue` and calls:

```rust,ignore
manager.invoke("ExamplePlugin", "example.add", generation,
    &[ScalarValue::Number(2.5), ScalarValue::Number(3.25)])
// Ok(vec![ScalarValue::Number(5.75)])
```

`invoke` is game-thread and generation checked. It supports nil, booleans,
32-bit Lua numbers, and UTF-8 strings including embedded NUL; no engine pointer,
table or Lua state crosses the native boundary. Arguments/results are bounded
at 16 each and strings at 4095 bytes. The native callback receives only borrowed
scalar views and a sized context with the current generation, writes result
views, and returns an SDK status. The host copies results immediately; returned
string memory must remain valid until that copy completes. Returning pointers
to expired local variables is forbidden. Native callbacks may queue actions,
but must not directly touch engine or VM state.

`manager.functions()` lists the names owned by enabled plugins for API discovery.
The example's `example.echo` demonstrates all scalar kinds, including strings
with embedded NUL. Missing functions, bad arity/types, stale generations and
disabled plugins return attributable status codes. Thread misuse is rejected
before invoking the callback. These checks do not contain native memory faults.
