//! M1-offline smoke: spawns `sabse-fakehost smoke` and checks the machine-readable contract.
//!
//! This is the *integration of the integration*: it runs the real fakehost binary as CI would, with an
//! explicit scratch root (`SABSE_FAKEHOST_SCRATCH`) so it never depends on `%TEMP%` or machine paths.
//! The smoke suite itself proves the core seams; this test proves the command contract (PASS n /
//! FAIL 0, exit code, key evidence lines) and that it stays fast enough for offline CI.

use std::path::Path;
use std::process::Command;

fn exe() -> &'static str {
    env!("CARGO_BIN_EXE_sabse-fakehost")
}

#[test]
fn smoke_command_proves_the_offline_core_integration() {
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("m1-smoke-scratch");
    let _ = std::fs::remove_dir_all(&scratch);

    let started = std::time::Instant::now();
    let output = Command::new(exe())
        .arg("smoke")
        .env("SABSE_FAKEHOST_SCRATCH", &scratch)
        .output()
        .expect("spawn sabse-fakehost smoke");
    let elapsed = started.elapsed();

    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    let err = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "smoke failed (status {:?}):\nstdout:\n{out}\nstderr:\n{err}",
        output.status.code()
    );
    assert!(out.contains("\nPASS "), "missing PASS summary:\n{out}");
    assert!(out.contains("\nFAIL 0"), "expected FAIL 0:\n{out}");
    assert!(!out.contains("[FAIL]"), "smoke reported failures:\n{out}");

    // One evidence line per integration section (boot / catalogue / registry / exec / console / mods).
    for expected in [
        "boot: bootstrap Step::Ok",
        "boot: log line present (catalogue)",
        "boot: SABSE.safe sentinel forces safe mode",
        "catalogue: verify_bindings 898/898 against the synthetic VM (existence+type tier)",
        "catalogue: verifier identity branch accepts the mapped pointers (898/898)",
        "catalogue: tier honesty",
        "registry: publish starts generation 1 and enables work",
        "registry: duplicate binding rejected",
        "exec: queued stale-generation work is dropped on publish",
        "exec: drain executes only live-generation queued chunks",
        "console: handler executes through the fake VM",
        "console: unknown command message is exact",
        "modman: deterministic startup order (priority + dependency)",
        "mods: entry chunks executed in the planned order",
        "mods: blocked/rejected/disabled mods never ran",
        "smoke: fake VM stack balanced at end",
    ] {
        assert!(
            out.contains(expected),
            "smoke output missing `{expected}`:\n{out}"
        );
    }
    assert!(err.contains("[smoke]"), "missing smoke timing line:\n{err}");
    assert!(
        elapsed.as_secs() < 10,
        "M1 smoke must stay fast for CI (<10 s), took {elapsed:?}"
    );
    assert!(
        err.contains("scratch workspace cleaned = true"),
        "successful smoke should clean its scratch workspace:\n{err}"
    );
    // Scratch run dirs are removed on success; the (env-provided) base may remain.
    let leftovers = std::fs::read_dir(&scratch)
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(
        leftovers,
        0,
        "scratch workspace not cleaned: {}",
        scratch.display()
    );
}
