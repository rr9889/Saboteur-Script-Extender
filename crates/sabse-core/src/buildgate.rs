//! Layered build gate (frozen decision D5 / product spec §7).
//!
//! The Saboteur has several GOG-family copies that share one code layout but differ in whole-file
//! SHA-256 (community patches). Therefore:
//!   1. **identity layer** — PE32/i386, image base, SizeOfImage, section table; a SHA-256 allowlist is
//!      used for *telemetry/logging only* and never to refuse a signature-matching build;
//!   2. **compatibility layer** — every catalogued hook site / code signature must match its expected
//!      bytes at the expected VA;
//!   3. **tier** — `Supported` (identity + all signatures), `Degraded` (identity ok, optional
//!      signatures missing → engine features off, logging/console still possible when allowed),
//!      `Refused` (identity/signature failure → no hooks, no engine calls).
//!
//! The gate is pure (bytes in, verdict + report out); file IO is the caller's job. All expected values
//! come from the generated `sabse-catalogue` data at integration time — M0 tests use synthetic values.

use crate::hash::sha256_hex;
use crate::pe::PeImage;

/// One expected code signature (hook site or helper) from the catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureCheck {
    pub name: String,
    pub va: u32,
    /// Expected bytes at `va` (prologue / code signature).
    pub expected: Vec<u8>,
    /// When false, a mismatch yields `Degraded` instead of `Refused`.
    pub required: bool,
}

/// Identity expectations for the frozen GOG-family layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildIdentity {
    /// Lowercase hex SHA-256 of a *known* copy (diagnostic only; never the refusal predicate).
    pub known_sha256: Vec<String>,
    pub size_of_image: u32,
    pub image_base: u32,
    /// PE timestamp of the family (may vary; log-only when 0).
    pub timestamp: u32,
    /// Required section-name set (e.g. [".text", ".rdata", ".data", ".rsrc", ".secu"]).
    pub sections: Vec<String>,
}

impl Default for BuildIdentity {
    fn default() -> Self {
        // Frozen at M0 from the dossier (used only until the catalogue crate is wired in tests).
        Self {
            known_sha256: Vec::new(),
            size_of_image: 0x0123_ca40,
            image_base: 0x0040_0000,
            timestamp: 0x4b22_c67e,
            sections: vec![
                ".text".into(),
                ".rdata".into(),
                ".data".into(),
                ".rsrc".into(),
                ".secu".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tier {
    Supported,
    Degraded,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateReport {
    pub tier: Tier,
    pub sha256: String,
    pub machine_ok: bool,
    pub identity_ok: bool,
    pub identity_reasons: Vec<String>,
    pub hash_known: bool,
    pub signatures_checked: usize,
    pub signatures_failed: Vec<String>,
    pub signatures_missing: Vec<String>,
    pub optional_failures: Vec<String>,
    /// Informational, non-gating notes (e.g. PE timestamp differs from the frozen family). Never affects tier.
    pub notes: Vec<String>,
}

impl GateReport {
    pub fn refused(&self) -> bool {
        self.tier == Tier::Refused
    }
    pub fn engine_features_allowed(&self) -> bool {
        self.tier == Tier::Supported
    }
}

/// Run the layered gate. `image_bytes` is the full file (exe or DLL); read-only.
pub fn gate(
    image_bytes: &[u8],
    identity: &BuildIdentity,
    signatures: &[SignatureCheck],
) -> GateReport {
    let sha256 = sha256_hex(image_bytes);
    let mut report = GateReport {
        tier: Tier::Refused,
        sha256: sha256.clone(),
        machine_ok: false,
        identity_ok: false,
        identity_reasons: Vec::new(),
        hash_known: identity
            .known_sha256
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&sha256)),
        signatures_checked: 0,
        signatures_failed: Vec::new(),
        signatures_missing: Vec::new(),
        optional_failures: Vec::new(),
        notes: Vec::new(),
    };

    let pe = match PeImage::parse(image_bytes.to_vec()) {
        Ok(pe) => pe,
        Err(e) => {
            report
                .identity_reasons
                .push(format!("PE parse failed: {e}"));
            return report;
        }
    };

    report.machine_ok = pe.is_x86();
    if !report.machine_ok {
        report
            .identity_reasons
            .push(format!("machine 0x{:04x} is not i386", pe.machine));
    }
    if pe.image_base != identity.image_base {
        report.identity_reasons.push(format!(
            "image base 0x{:08x} != expected 0x{:08x}",
            pe.image_base, identity.image_base
        ));
    }
    if pe.size_of_image != identity.size_of_image {
        report.identity_reasons.push(format!(
            "SizeOfImage 0x{:x} != expected 0x{:x}",
            pe.size_of_image, identity.size_of_image
        ));
    }
    if identity.timestamp != 0 && pe.timestamp != identity.timestamp {
        // Timestamp is informational only (audit MF3): a rebuilt/relinked exe may share the code layout
        // but not the PE timestamp. It must NOT downgrade the tier or disable engine features.
        report.notes.push(format!(
            "timestamp 0x{:08x} != frozen family 0x{:08x} (informational only; tier unaffected)",
            pe.timestamp, identity.timestamp
        ));
    }
    for want in &identity.sections {
        if pe.section(want).is_none() {
            report
                .identity_reasons
                .push(format!("missing section {want}"));
        }
    }
    if pe.has_relocations() {
        report
            .identity_reasons
            .push("image has relocations; absolute hooks are unsafe".into());
    }

    let hard_identity_fail = !report.machine_ok
        || pe.image_base != identity.image_base
        || pe.size_of_image != identity.size_of_image
        || identity.sections.iter().any(|s| pe.section(s).is_none())
        || pe.has_relocations();
    report.identity_ok = !hard_identity_fail;

    // Signature layer (runs even when identity metadata is off, so the report names the exact site).
    let mut required_ok = true;
    for sig in signatures {
        report.signatures_checked += 1;
        match pe.bytes_at_va(sig.va, sig.expected.len()) {
            None => {
                report.signatures_missing.push(sig.name.clone());
                if sig.required {
                    required_ok = false;
                    report
                        .identity_reasons
                        .push(format!("{}: VA 0x{:08x} not file-backed", sig.name, sig.va));
                } else {
                    report.optional_failures.push(sig.name.clone());
                }
            }
            Some(actual) if actual != sig.expected.as_slice() => {
                report.signatures_failed.push(sig.name.clone());
                if sig.required {
                    required_ok = false;
                } else {
                    report.optional_failures.push(sig.name.clone());
                }
            }
            Some(_) => {}
        }
    }

    report.tier = if !report.identity_ok || !required_ok {
        Tier::Refused
    } else if !report.optional_failures.is_empty() {
        Tier::Degraded
    } else {
        Tier::Supported
    };

    report
}

/// Refusal reason code (logged and exposed via `sabse.about`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NotI386,
    IdentityMismatch,
    SignatureMismatch,
    RelocationsPresent,
    ParseFailed,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synth_pe32(size_of_image: u32, image_base: u32, with_reloc: bool) -> Vec<u8> {
        let mut d = vec![0u8; 0x400];
        d[0..2].copy_from_slice(b"MZ");
        d[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        d[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        d[coff..coff + 2].copy_from_slice(&0x014cu16.to_le_bytes());
        d[coff + 2..coff + 4].copy_from_slice(&5u16.to_le_bytes());
        d[coff + 4..coff + 8].copy_from_slice(&0x4b22_c67eu32.to_le_bytes());
        d[coff + 16..coff + 18].copy_from_slice(&0xe0u16.to_le_bytes());
        d[coff + 18..coff + 20].copy_from_slice(&0x0102u16.to_le_bytes());
        let opt = coff + 20;
        d[opt..opt + 2].copy_from_slice(&0x010bu16.to_le_bytes());
        d[opt + 28..opt + 32].copy_from_slice(&image_base.to_le_bytes());
        d[opt + 56..opt + 60].copy_from_slice(&size_of_image.to_le_bytes());
        let sec = opt + 0xe0;
        for (i, name) in [".text", ".rdata", ".data", ".rsrc", ".secu"]
            .iter()
            .enumerate()
        {
            if i >= 2 && !with_reloc && i == 4 {
                // no .secu in this synthetic image; tests that need it add it
            }
            let o = sec + i * 40;
            let mut n = [0u8; 8];
            n[..name.len()].copy_from_slice(name.as_bytes());
            d[o..o + 8].copy_from_slice(&n);
            // give every section a raw byte at file 0x200..0x300 area for simplicity:
            d[o + 8..o + 12].copy_from_slice(&0x10u32.to_le_bytes()); // vsize
            d[o + 12..o + 16].copy_from_slice(&(0x1000u32 + i as u32 * 0x10).to_le_bytes());
            d[o + 16..o + 20].copy_from_slice(&0x10u32.to_le_bytes()); // raw size
            d[o + 20..o + 24].copy_from_slice(&(0x300u32 + i as u32 * 0x10).to_le_bytes());
            d[o + 36..o + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes());
        }
        for b in d[0x300..0x400].iter_mut() {
            *b = 0x90;
        }
        d
    }

    fn no_hash_identity() -> BuildIdentity {
        BuildIdentity {
            known_sha256: vec![],
            size_of_image: 0x3000,
            image_base: 0x0040_0000,
            timestamp: 0x4b22_c67e,
            sections: vec![
                ".text".into(),
                ".rdata".into(),
                ".data".into(),
                ".rsrc".into(),
                ".secu".into(),
            ],
        }
    }

    #[test]
    fn supported_when_identity_and_signatures_match() {
        let mut bytes = synth_pe32(0x3000, 0x0040_0000, false);
        // make the synthetic image actually have 5 sections so identity passes:
        bytes[0x86..0x88].copy_from_slice(&5u16.to_le_bytes());
        let identity = BuildIdentity {
            known_sha256: vec![sha256_hex(&bytes)],
            ..no_hash_identity()
        };
        let sigs = vec![SignatureCheck {
            name: "test".into(),
            va: 0x0040_1000,
            expected: vec![0x90; 8],
            required: true,
        }];
        let r = gate(&bytes, &identity, &sigs);
        assert_eq!(r.tier, Tier::Supported, "report: {r:?}");
        assert!(r.hash_known);
        assert!(r.engine_features_allowed());
    }

    #[test]
    fn refuse_on_machine_mismatch() {
        let mut bytes = synth_pe32(0x3000, 0x0040_0000, false);
        bytes[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        let r = gate(&bytes, &no_hash_identity(), &[]);
        assert_eq!(r.tier, Tier::Refused);
        assert!(!r.machine_ok);
    }

    #[test]
    fn refuse_on_signature_mismatch_but_optional_degrades() {
        let bytes = synth_pe32(0x3000, 0x0040_0000, false);
        let identity = no_hash_identity();
        let bad = vec![SignatureCheck {
            name: "req".into(),
            va: 0x0040_1000,
            expected: vec![0xCC; 8],
            required: true,
        }];
        let r = gate(&bytes, &identity, &bad);
        assert_eq!(r.tier, Tier::Refused);
        assert_eq!(r.signatures_failed, vec!["req".to_string()]);

        let opt = vec![SignatureCheck {
            name: "opt".into(),
            va: 0x0040_1000,
            expected: vec![0xCC; 8],
            required: false,
        }];
        let r2 = gate(&bytes, &identity, &opt);
        assert_eq!(r2.tier, Tier::Degraded);
        assert!(r2.optional_failures.contains(&"opt".to_string()));
    }

    #[test]
    fn hash_allowlist_is_log_only() {
        let bytes = synth_pe32(0x3000, 0x0040_0000, false);
        let identity = BuildIdentity {
            known_sha256: vec!["deadbeef".into()],
            ..no_hash_identity()
        };
        let sigs = vec![SignatureCheck {
            name: "test".into(),
            va: 0x0040_1000,
            expected: vec![0x90; 8],
            required: true,
        }];
        let r = gate(&bytes, &identity, &sigs);
        assert!(
            !r.hash_known,
            "unknown hash must not refuse a signature-matching build"
        );
        assert_eq!(r.tier, Tier::Supported);
    }

    #[test]
    fn timestamp_mismatch_is_informational_only() {
        // Audit MF3 regression: a rebuilt exe with a different PE timestamp but the same code layout and
        // matching signatures must stay Supported (engine features ON), with the mismatch recorded as a note.
        let bytes = synth_pe32(0x3000, 0x0040_0000, false);
        let mut identity = no_hash_identity();
        identity.timestamp = 0xDEAD_BEEF;
        let sigs = vec![SignatureCheck {
            name: "test".into(),
            va: 0x0040_1000,
            expected: vec![0x90; 8],
            required: true,
        }];
        let r = gate(&bytes, &identity, &sigs);
        assert_eq!(r.tier, Tier::Supported, "report: {r:?}");
        assert!(
            r.engine_features_allowed(),
            "engine features must stay enabled"
        );
        assert!(
            r.identity_reasons.is_empty(),
            "timestamp must not be an identity failure: {:?}",
            r.identity_reasons
        );
        assert!(
            r.notes
                .iter()
                .any(|n| n.contains("timestamp") && n.contains("informational")),
            "notes: {:?}",
            r.notes
        );
    }

    #[test]
    fn non_file_backed_required_signature_refuses() {
        let bytes = synth_pe32(0x3000, 0x0040_0000, false);
        let identity = no_hash_identity();
        // VA far outside every section -> not file-backed
        let sigs = vec![SignatureCheck {
            name: "outside".into(),
            va: 0x9000,
            expected: vec![0; 4],
            required: true,
        }];
        let r = gate(&bytes, &identity, &sigs);
        assert_eq!(r.tier, Tier::Refused);
        assert_eq!(r.signatures_missing, vec!["outside".to_string()]);
    }
}
