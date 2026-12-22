//! Runtime re-verification of the vendored Lua 5.1.0 source against `third_party/sha256s.txt`.
//!
//! `build.rs` refuses to build if the vendored tree differs from the pinned digests; this module
//! re-checks the same manifest at run time so `selftest` and the tests can *prove* the fake host is
//! running against the provenance-pinned stock Lua 5.1.0 release (see `third_party/PROVENANCE.md`).
//!
//! Paths are resolved from the compile-time `CARGO_MANIFEST_DIR`; the M0 fake host is a
//! repository-local tool (`cargo run -p sabse-fakehost` / `cargo test`), not a redistributable
//! binary, so the vendored tree is expected next to the crate.

use std::path::{Path, PathBuf};

use crate::check::CheckList;
use crate::sha256;

/// SHA-256 of the official Lua 5.1 release tarball the vendored tree was extracted from
/// (`https://web.archive.org/web/20060308051106id_/http://www.lua.org:80/ftp/lua-5.1.tar.gz`).
pub const LUA_TARBALL_SHA256: &str =
    "7f5bb9061eb3b9ba1e406a5aa68001a66cb82bac95748839dc02dd10048472c1";
/// Upstream identity of the vendored source.
pub const LUA_UPSTREAM: &str = "Lua 5.1 (5.1.0) release distribution, Lua.org / PUC-Rio, MIT";
/// Number of files pinned in `third_party/sha256s.txt` (complete `src/` + COPYRIGHT/README/HISTORY/MANIFEST).
pub const VENDORED_FILE_COUNT: usize = 60;

/// The pinned per-file SHA-256 manifest (`<sha256>  <path>` lines, path relative to
/// `third_party/lua-5.1.0/`), embedded at compile time.
pub const SHA256S_MANIFEST: &str = include_str!("../third_party/sha256s.txt");

/// Compile-time crate root (used to locate the vendored tree at run time).
pub fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Parsed digest manifest.
pub fn expected_files() -> Vec<(String, String)> {
    SHA256S_MANIFEST
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (hash, path) = line
                .split_once("  ")
                .unwrap_or_else(|| panic!("third_party/sha256s.txt: malformed line {line:?}"));
            (path.to_string(), hash.to_ascii_lowercase())
        })
        .collect()
}

/// Result of a successful vendor verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VendorReport {
    pub files_checked: usize,
}

/// Verify the vendored tree at the given crate root (repository checkout).
pub fn verify() -> Result<VendorReport, String> {
    verify_at(&crate_root())
}

/// Verify `<manifest_dir>/third_party/lua-5.1.0` against the embedded manifest.
///
/// Checks every pinned digest, every pinned file's existence, and that the tree contains no
/// unexpected files (a modified or added file is a provenance failure).
pub fn verify_at(manifest_dir: &Path) -> Result<VendorReport, String> {
    let vendor_root = manifest_dir.join("third_party").join("lua-5.1.0");
    if !vendor_root.is_dir() {
        return Err(format!(
            "vendored Lua tree not found at {}",
            vendor_root.display()
        ));
    }
    let expected = expected_files();
    if expected.len() != VENDORED_FILE_COUNT {
        return Err(format!(
            "third_party/sha256s.txt pins {} files, expected {VENDORED_FILE_COUNT}",
            expected.len()
        ));
    }
    let mut problems: Vec<String> = Vec::new();

    let mut actual: Vec<String> = Vec::new();
    collect_files(&vendor_root, &vendor_root, &mut actual)?;
    actual.sort();

    for (relative, hash) in &expected {
        let path = vendor_root.join(relative);
        if !path.is_file() {
            problems.push(format!("missing vendored file: {relative}"));
            continue;
        }
        let got =
            sha256::file_hex(&path).map_err(|e| format!("cannot hash {}: {e}", path.display()))?;
        if &got != hash {
            problems.push(format!(
                "modified vendored file: {relative} (expected {hash}, got {got})"
            ));
        }
    }
    for actual_path in &actual {
        if !expected
            .iter()
            .any(|(expected_path, _)| expected_path == actual_path)
        {
            problems.push(format!("unexpected file in vendored tree: {actual_path}"));
        }
    }

    if problems.is_empty() {
        Ok(VendorReport {
            files_checked: expected.len(),
        })
    } else {
        Err(format!(
            "vendored Lua source failed integrity verification:\n  {}",
            problems.join("\n  ")
        ))
    }
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry
            .map_err(|e| format!("cannot read entry in {}: {e}", dir.display()))?
            .path();
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else {
            let relative = path
                .strip_prefix(root)
                .map_err(|_| format!("walked path {} escaped {}", path.display(), root.display()))?
                .to_string_lossy()
                .replace('\\', "/");
            out.push(relative);
        }
    }
    Ok(())
}

/// Vendor/provenance checks for `selftest`: digest manifest embedded, tree unmodified, pins present.
pub fn integrity_checks() -> CheckList {
    let mut checks = CheckList::new();
    checks.check_eq(
        "vendor: tarball SHA-256 pin is a 64-hex digest",
        LUA_TARBALL_SHA256.len(),
        64usize,
    );
    checks.check(
        LUA_TARBALL_SHA256.bytes().all(|b| b.is_ascii_hexdigit()),
        "vendor: tarball SHA-256 pin is hexadecimal",
        LUA_TARBALL_SHA256,
    );
    checks.check_eq(
        "vendor: pinned file count is 60",
        expected_files().len(),
        VENDORED_FILE_COUNT,
    );
    match verify() {
        Ok(report) => checks.pass(
            "vendor: vendored Lua 5.1.0 tree matches third_party/sha256s.txt",
            format!(
                "{} files verified; upstream: {}; tarball sha256 {}…",
                report.files_checked,
                LUA_UPSTREAM,
                &LUA_TARBALL_SHA256[..8]
            ),
        ),
        Err(err) => checks.fail(
            "vendor: vendored Lua 5.1.0 tree matches third_party/sha256s.txt",
            err,
        ),
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendored_tree_verifies() {
        let report = verify().expect("vendored tree must verify");
        assert_eq!(report.files_checked, VENDORED_FILE_COUNT);
        let checks = integrity_checks();
        assert!(checks.is_ok(), "{}", checks.report());
    }

    #[test]
    fn manifest_shape() {
        let files = expected_files();
        assert_eq!(files.len(), VENDORED_FILE_COUNT);
        for (path, hash) in &files {
            assert_eq!(hash.len(), 64, "{path}");
            assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()), "{path}");
            assert!(
                !path.contains('\\'),
                "manifest paths use forward slashes: {path}"
            );
        }
        // The vendored core sources are all pinned (29 library translation units + headers/tools).
        for required in [
            "COPYRIGHT",
            "MANIFEST",
            "src/lapi.c",
            "src/lauxlib.c",
            "src/luaconf.h",
            "src/lua.h",
            "src/lobject.h",
            "src/lvm.c",
            "src/lzio.c",
        ] {
            assert!(
                files.iter().any(|(path, _)| path == required),
                "manifest is missing {required}"
            );
        }
    }
}
