# SABSE deployment and rollback

`tools/deploy.py` stages a SHA-256 manifest and performs journalled file deployment using Python's
standard library. The tool operates only on `scripts/SABSE.asi` and files beneath `SABSE/`. It never
packages a game executable, archive, or other retail asset. A manifest verifies package integrity;
it is not an authenticity signature or proof that the selected DLL is a compatible game build.

## Stage a candidate

Run from the `sabse` repository. Choose a new output directory for each candidate:

```powershell
python -B tools/deploy.py stage --out target/stage-candidate --artifact target/i686-pc-windows-msvc/release/sabse_core.dll --runtime crates/sabse-core/lua --version development
```

The ASI lands at `scripts/SABSE.asi` for Ultimate ASI Loader. Every `.lua` file under the supplied
runtime directory lands under `SABSE/runtime/`, retaining relative paths. Omit `--runtime` for an
embedded-runtime core. A supplied runtime directory must exist. Additional owned files can be
included with repeated `--extra "source=SABSE/package/path"` arguments, for example an independently
built example plugin at `SABSE/plugins/Example.dll`. The staging directory must not already exist.

`package.json` contains schema, candidate version, file paths, sizes, and SHA-256 hashes. Installation
rechecks every payload before any game file changes. Staging does not install or launch anything.

## Install, inspect, and uninstall

Keep the state directory outside the game tree and retain it for every upgrade and uninstall. It
holds original files, the ownership ledger, and transaction snapshots. Use the same directory for
all versions of this installation:

```powershell
python -B tools/deploy.py status --game "C:/Saboteur/The Saboteur" --state target/deployment-state
python -B tools/deploy.py install --game "C:/Saboteur/The Saboteur" --state target/deployment-state --stage target/stage-candidate
python -B tools/deploy.py uninstall --game "C:/Saboteur/The Saboteur" --state target/deployment-state
```

Installation, uninstall, and recovery refuse while any `Saboteur.exe` process is running. On Windows,
a named mutex prevents simultaneous deployment to the same game through different state paths.
If `scripts/sab_asi.asi` is present, install refuses by default. `--coexistence allow` is an explicit
compatibility choice for a core whose coexistence has been verified separately; it does not prove
that hooks can be chained. An existing root `SABSE.asi` causes refusal to prevent loading two cores.

The first overwritten version of each file is retained by content hash. Upgrades preserve that
original and remove retired package files, restoring their originals where necessary. Writes use
verified temporary files in the destination directory followed by `os.replace`, and installed bytes
are read back and verified. The ledger records owned hashes. Files edited after installation cause
upgrade/uninstall refusal, preserving the edits. No broad folder deletion occurs; only recorded owned
files change, and only recorded directories that remain empty are removed. Unknown mod/user files
remain present. Uninstall restores original **bytes**; original timestamps and ACLs are not preserved.

## Interrupted transaction

Before file replacement, a durable journal and per-file undo snapshots are written. Ordinary failures
roll back immediately. If the process or machine stops, the next install refuses until recovery:

```powershell
python -B tools/deploy.py recover --game "C:/Saboteur/The Saboteur" --state target/deployment-state
```

Recovery checks all current files against the journal's before/after hashes and all backups against
their recorded hashes before restoring anything. Foreign edits cause refusal. Restore the edited
file deliberately or retain it elsewhere before retrying; do not discard the state directory. The
deployment tool does not force overwrite drift. Original and transaction backups remain available
after a successful uninstall. A committed journal remaining after interruption is finalised without
reversing the committed installation.

Package paths reject traversal, absolute paths, alternate data streams, Windows device names,
case-colliding entries, and case-only ownership changes across upgrades. Game, package, and state
paths reject symbolic links and Windows reparse points/junctions. These checks protect ordinary
deployment from path redirection; this is not a security boundary against a privileged process
racing filesystem changes while deployment runs. A Windows process can still launch the game after
the process check; run deployment with the game closed and avoid simultaneous launches.

## Acceptance evidence

```powershell
python -B ci/deploy_test.py
```

The suite creates non-executable dummy EXE/ASI bytes under `target/deploy-tests/`. It covers package
tampering, exact-byte restoration, unrelated file preservation, multi-version upgrades, retired
files, foreign drift, backup corruption, rollback after partial failure, interruption/recovery from
a fresh installer instance, running-game refusal, path traversal, case collisions, game/state
binding, Windows mutex contention, and junction containment in both game and backup state paths.
Symbolic-link coverage skips when the host cannot create symlinks; Windows junction tests still run.
No test launches a game or writes to the real installation.

## Game launch watchdog

Use `tools/watchdog.ps1` for a bounded launch. It records the executable path/hash and PID, allows the
startup grace period, then polls the game's main-window responsiveness. If the window stays
unresponsive through the threshold, it kills that process tree with `taskkill /T /F`; the hard timeout
also ends a process that remains open indefinitely.

```powershell
pwsh -NoProfile -File tools/watchdog.ps1 `
  -LogPath output/v1/watchdog/game-run.log `
  -StartupGraceSeconds 120 -HangThresholdSeconds 20 -PollSeconds 2 `
  -HardTimeoutSeconds 1200
```

To monitor a game already running, pass `-AttachProcessId <pid>`; this mode does not start another
copy. A blocked WinForms window harness was run through the attach path: the log recorded
`UNRESPONSIVE`, killed the fixture after four seconds past threshold, and confirmed its process exited.
This detects a Windows window that stops processing messages. A render/simulation stall that leaves
the window message loop responsive requires a separate game-frame heartbeat and is not detected by
the window check alone.

## Explicit save identity and side-file state

Before automatic save lifecycle wiring has been observed in game, binding a persistence scope is an
explicit choice. Snapshot an exact chosen save:

```powershell
python -B tools/deploy_save_identity.py --profile "C:/path/to/chosen.profile"
```

This command only reads the selected file and prints JSON. It never picks the newest save and never
claims the chosen file is the active game save. `identity` is a string beginning `profile-` followed
by the SHA-256 of its canonical normalized path. That identity remains stable when the file is saved
again; copying or renaming it creates a different identity. `content_sha256` is a separate snapshot
of the mutable bytes. `active_save_confirmed` is always false until a separate observed engine
lifecycle supplies that fact. Large numeric identifiers must stay strings because the game's Lua
float numbers cannot exactly represent every integer beyond 2^24.

The core `storage::Store` accepts an owned state root and exposes `paths(save_id, mod_id)`,
`read(save_id, mod_id)`, and `write(save_id, mod_id, json)`. Save IDs accept 1..128 lowercase ASCII
letters/digits/hyphen/underscore; mod IDs accept 1..64 with dots as well. Windows device names,
traversal, case aliases, and the reserved `.lastgood` suffix are refused. JSON payloads are capped
at 1 MiB and nesting 32; strings, escapes, and surrogate pairs are validated without executing Lua.

Each primary `.json` contains a versioned envelope and SHA-256 of its exact JSON payload. Updates
atomically retain the previous valid state as `.lastgood.json` before committing a new primary.
Reads report whether the primary or last-good state was used, including an attributable warning for
primary corruption. The first write has no previous state. A corrupt primary does not overwrite a
good backup during the next update. File writes use exclusive temporary creation, flush/sync, byte
verification, and rename; a failed rename preserves the existing primary. Linked/reparse components
are refused and canonical parent containment is checked before writing. This is not a security
boundary against hostile native code in the same process. Mod schema migration belongs to the Lua
runtime and consumes the returned JSON; the storage layer does not guess a version conversion.

Acceptance commands are `cargo test -p sabse-core storage:: -- --test-threads=1` (11 checks, including
Windows junction and locked-file rename cases) and `python -B ci/deploy_identity_test.py` (four checks
using dummy profiles). Game save bytes are never modified by either storage or identity snapshot.
