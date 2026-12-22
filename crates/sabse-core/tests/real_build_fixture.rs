//! Integration test: the build gate + catalogue signatures against the real game executables.
//!
//! This is **read-only** (opens the exes for reading only) and **skips** when the game install is absent,
//! so it is safe for any machine and adds no requirement to launch or install anything.
//!
//! What it proves (M0.4 acceptance): the catalogue's signature set accepts every known GOG-family copy
//! (including community-patched ones) and reports `Supported`, with the known-hash layer agreeing, and every
//! gate address is actually file-backed in the real image.

use std::path::{Path, PathBuf};

use sabse_core::buildgate::Tier;
use sabse_core::catalogue_glue;

fn game_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("SABSE_GAME_DIR") {
        return PathBuf::from(p);
    }
    PathBuf::from(r"C:\Saboteur\The Saboteur")
}

fn skip(reason: &str) -> bool {
    eprintln!("SKIP real_build_fixture: {reason}");
    true
}

#[test]
fn real_exe_copies_are_supported_or_skipped() {
    let dir = game_dir();
    if !dir.is_dir() {
        assert!(skip(&format!("game dir {} not present", dir.display())));
        return;
    }
    let identity = catalogue_glue::build_identity();
    let signatures = catalogue_glue::signature_checks();
    assert!(!signatures.is_empty(), "catalogue must provide signatures");

    let mut checked = 0usize;
    let mut supported = 0usize;
    for build in sabse_catalogue::builds() {
        let path = dir.join(build.file_name);
        if !path.is_file() {
            eprintln!(
                "note: fixture copy {} absent at {}",
                build.id,
                path.display()
            );
            continue;
        }
        let bytes = std::fs::read(&path).expect("read exe copy");
        assert_eq!(
            bytes.len() as u32,
            build.size,
            "{} size matches fixture",
            build.id
        );
        let report = sabse_core::buildgate::gate(&bytes, &identity, &signatures);
        eprintln!(
            "{} ({:?}) -> {:?} sha256={} signatures={} failed={} missing={}",
            build.id,
            build.classification,
            report.tier,
            &report.sha256[..16],
            report.signatures_checked,
            report.signatures_failed.len(),
            report.signatures_missing.len()
        );
        assert_eq!(
            report.tier,
            Tier::Supported,
            "{} must be Supported: {report:?}",
            build.id
        );
        assert!(
            report.hash_known,
            "{} sha256 is in the frozen allowlist",
            build.id
        );
        assert_eq!(
            report.sha256, build.sha256,
            "{} hash matches fixture",
            build.id
        );
        checked += 1;
        supported += 1;
    }
    if checked == 0 {
        assert!(skip("no fixture exe copies found in the game directory"));
        return;
    }
    eprintln!("real_build_fixture: {supported}/{checked} copies Supported");
}

#[test]
fn every_gate_address_is_file_backed_in_installed_exe() {
    let dir = game_dir();
    let exe = dir.join("Saboteur.exe");
    if !exe.is_file() {
        assert!(skip(&format!("{} not present", exe.display())));
        return;
    }
    let bytes = std::fs::read(&exe).expect("read installed exe");
    let pe = sabse_core::pe::PeImage::parse(bytes).expect("parse installed exe");
    assert!(pe.is_x86(), "game exe is i386");
    assert!(
        !pe.has_relocations(),
        "game exe has no relocations (absolute hooks safe)"
    );
    let non_backed = catalogue_glue::count_non_file_backed(&pe);
    assert_eq!(
        non_backed, 0,
        "every catalogue signature address must be file-backed"
    );
    eprintln!(
        "installed exe: {} bytes, image base {:#x}, SizeOfImage {:#x}, sections {}",
        pe.image_len(),
        pe.image_base,
        pe.size_of_image,
        pe.sections.len()
    );
    assert!(Path::new(&exe).exists());
}
