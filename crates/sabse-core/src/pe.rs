//! Minimal PE32 parser: module identity, section map and VA→file mapping for byte checks.
//!
//! Used by the build gate (M0.4): identity fields (machine, image base, SizeOfImage, timestamp,
//! section table) plus *read-only* access to the bytes at a virtual address. Deliberately small and
//! dependency-free; it parses an in-memory buffer and never touches the filesystem.
//!
//! Tested offline on a synthetic PE32 image and on invalid/truncated inputs; the real retail exe is
//! covered by the fixture tests (address/build tables) only when the game install is present.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub virtual_address: u32,
    pub virtual_size: u32,
    pub raw_offset: u32,
    pub raw_size: u32,
    pub characteristics: u32,
}

impl Section {
    pub fn is_executable(&self) -> bool {
        self.characteristics & 0x2000_0000 != 0
    }
    pub fn is_writable(&self) -> bool {
        self.characteristics & 0x8000_0000 != 0
    }
    pub fn is_readable(&self) -> bool {
        self.characteristics & 0x4000_0000 != 0
    }

    /// True if `va` falls inside this section's virtual extent.
    pub fn contains(&self, va: u32) -> bool {
        va >= self.virtual_address
            && va
                < self
                    .virtual_address
                    .saturating_add(self.virtual_size.max(self.raw_size))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeImage {
    data: Vec<u8>,
    pub machine: u16,
    pub image_base: u32,
    pub size_of_image: u32,
    pub timestamp: u32,
    pub entry_point: u32,
    pub characteristics: u16,
    pub dll_characteristics: u16,
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeError {
    TooShort,
    NotPe,
    NotPe32,
    BadSectionTable,
    TooLarge,
}

impl std::fmt::Display for PeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            PeError::TooShort => "file too short for a PE header",
            PeError::NotPe => "missing MZ/PE signature",
            PeError::NotPe32 => "not a PE32 (32-bit) image",
            PeError::BadSectionTable => "malformed section table",
            PeError::TooLarge => "image exceeds parser limits",
        };
        f.write_str(s)
    }
}

impl std::error::Error for PeError {}

/// Hard cap for an in-memory PE image (~128 MiB); the game exe is ~14.8 MB.
const MAX_IMAGE: usize = 128 * 1024 * 1024;

impl PeImage {
    pub fn parse(data: Vec<u8>) -> Result<PeImage, PeError> {
        if data.len() > MAX_IMAGE {
            return Err(PeError::TooLarge);
        }
        if data.len() < 0x40 {
            return Err(PeError::TooShort);
        }
        if &data[0..2] != b"MZ" {
            return Err(PeError::NotPe);
        }
        let e_lfanew =
            u32::from_le_bytes([data[0x3c], data[0x3d], data[0x3e], data[0x3f]]) as usize;
        if e_lfanew
            .checked_add(0x18)
            .is_none_or(|end| end > data.len())
        {
            return Err(PeError::TooShort);
        }
        if &data[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
            return Err(PeError::NotPe);
        }
        let coff = e_lfanew + 4;
        let machine = u16::from_le_bytes([data[coff], data[coff + 1]]);
        let number_of_sections = u16::from_le_bytes([data[coff + 2], data[coff + 3]]);
        let timestamp = u32::from_le_bytes([
            data[coff + 4],
            data[coff + 5],
            data[coff + 6],
            data[coff + 7],
        ]);
        let size_of_optional_header = u16::from_le_bytes([data[coff + 16], data[coff + 17]]);
        let characteristics = u16::from_le_bytes([data[coff + 18], data[coff + 19]]);
        if number_of_sections > 96 || size_of_optional_header < 0xe0 {
            return Err(PeError::BadSectionTable);
        }
        let opt = coff + 20;
        if opt + size_of_optional_header as usize > data.len() {
            return Err(PeError::TooShort);
        }
        let magic = u16::from_le_bytes([data[opt], data[opt + 1]]);
        if magic != 0x10b {
            // 0x20b = PE32+ (x64): explicitly unsupported, the game is 32-bit.
            return Err(PeError::NotPe32);
        }
        let entry_point = u32::from_le_bytes([
            data[opt + 16],
            data[opt + 17],
            data[opt + 18],
            data[opt + 19],
        ]);
        let image_base = u32::from_le_bytes([
            data[opt + 28],
            data[opt + 29],
            data[opt + 30],
            data[opt + 31],
        ]);
        let size_of_image = u32::from_le_bytes([
            data[opt + 56],
            data[opt + 57],
            data[opt + 58],
            data[opt + 59],
        ]);
        let dll_characteristics = u16::from_le_bytes([data[opt + 70], data[opt + 71]]);

        let sec_off = opt + size_of_optional_header as usize;
        if sec_off + number_of_sections as usize * 40 > data.len() {
            return Err(PeError::BadSectionTable);
        }
        let mut sections = Vec::with_capacity(number_of_sections as usize);
        for i in 0..number_of_sections as usize {
            let o = sec_off + i * 40;
            let name_raw = &data[o..o + 8];
            let name = String::from_utf8_lossy(trim_nul(name_raw)).to_string();
            let virtual_size = le32(&data, o + 8);
            // PE headers store RVAs; the rest of the crate works in absolute VAs (image base 0x400000).
            let virtual_address = image_base.wrapping_add(le32(&data, o + 12));
            let raw_size = le32(&data, o + 16);
            let raw_offset = le32(&data, o + 20);
            let characteristics = le32(&data, o + 36);
            sections.push(Section {
                name,
                virtual_address,
                virtual_size,
                raw_offset,
                raw_size,
                characteristics,
            });
        }

        Ok(PeImage {
            data,
            machine,
            image_base,
            size_of_image,
            timestamp,
            entry_point,
            characteristics,
            dll_characteristics,
            sections,
        })
    }

    /// PE machine == 0x014c (IMAGE_FILE_MACHINE_I386). The Saboteur only accepts an i386 image.
    pub fn is_x86(&self) -> bool {
        self.machine == 0x014c
    }

    /// True when the image declares an absolute fixed base (`.reloc` stripped / DYNAMIC_BASE clear).
    pub fn is_fixed_base(&self) -> bool {
        self.characteristics & 0x0001 != 0
    }

    pub fn has_relocations(&self) -> bool {
        // IMAGE_FILE_RELOCS_STRIPPED set => no relocations; else look for a .reloc section.
        if self.characteristics & 0x0001 != 0 {
            return false;
        }
        self.sections
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(".reloc"))
    }

    pub fn section(&self, name: &str) -> Option<&Section> {
        self.sections
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    pub fn section_containing(&self, va: u32) -> Option<&Section> {
        self.sections.iter().find(|s| s.contains(va))
    }

    /// Map a virtual address to a file offset (None = not backed by raw bytes, e.g. BSS).
    pub fn va_to_offset(&self, va: u32) -> Option<usize> {
        for s in &self.sections {
            if !s.contains(va) {
                continue;
            }
            let delta = va.checked_sub(s.virtual_address)?;
            if delta >= s.raw_size {
                return None; // zero-filled extent (BSS): no file bytes
            }
            let off = s.raw_offset.checked_add(delta)? as usize;
            if off < self.data.len() {
                return Some(off);
            }
            return None;
        }
        None
    }

    /// Read `len` bytes at `va`. None if the range is not fully backed by the file image.
    pub fn bytes_at_va(&self, va: u32, len: usize) -> Option<&[u8]> {
        let section = self.section_containing(va)?;
        let delta = va.checked_sub(section.virtual_address)?;
        // The whole range must be inside the section's on-disk raw extent (not just the file).
        if delta.checked_add(len as u32)? > section.raw_size {
            return None;
        }
        let off = self.va_to_offset(va)?;
        let end = off.checked_add(len)?;
        if end <= self.data.len() {
            Some(&self.data[off..end])
        } else {
            None
        }
    }

    pub fn image_len(&self) -> usize {
        self.data.len()
    }

    /// The whole file bytes (borrowed).
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

fn trim_nul(raw: &[u8]) -> &[u8] {
    match raw.iter().position(|&b| b == 0) {
        Some(p) => &raw[..p],
        None => raw,
    }
}

fn le32(data: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal valid PE32 image with two sections.
    fn synth_pe32() -> Vec<u8> {
        let mut d = vec![0u8; 0x200];
        d[0..2].copy_from_slice(b"MZ");
        d[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        d[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        d[coff..coff + 2].copy_from_slice(&0x014cu16.to_le_bytes()); // machine i386
        d[coff + 2..coff + 4].copy_from_slice(&2u16.to_le_bytes()); // 2 sections
        d[coff + 4..coff + 8].copy_from_slice(&0x4b22_c67eu32.to_le_bytes()); // timestamp
        d[coff + 16..coff + 18].copy_from_slice(&0xe0u16.to_le_bytes()); // optional header size
        d[coff + 18..coff + 20].copy_from_slice(&0x0103u16.to_le_bytes()); // RELOCS_STRIPPED | EXECUTABLE_IMAGE | 32BIT_MACHINE
        let opt = coff + 20;
        d[opt..opt + 2].copy_from_slice(&0x010bu16.to_le_bytes()); // PE32
        d[opt + 16..opt + 20].copy_from_slice(&0x1000u32.to_le_bytes()); // entry point
        d[opt + 28..opt + 32].copy_from_slice(&0x0040_0000u32.to_le_bytes()); // image base
        d[opt + 56..opt + 60].copy_from_slice(&0x3000u32.to_le_bytes()); // SizeOfImage
        d[opt + 70..opt + 72].copy_from_slice(&0u16.to_le_bytes()); // no ASLR
        let sec = opt + 0xe0;
        // .text: VA 0x1000, vsize 0x100, raw 0x1ff*? use raw 0x200 at file 0x200 (extend file)
        d.resize(0x400, 0);
        let s0 = sec;
        d[s0..s0 + 8].copy_from_slice(b".text\0\0\0");
        d[s0 + 8..s0 + 12].copy_from_slice(&0x100u32.to_le_bytes());
        d[s0 + 12..s0 + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        d[s0 + 16..s0 + 20].copy_from_slice(&0x100u32.to_le_bytes());
        d[s0 + 20..s0 + 24].copy_from_slice(&0x200u32.to_le_bytes());
        d[s0 + 36..s0 + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes()); // CODE|EXEC|READ
        let s1 = s0 + 40;
        d[s1..s1 + 8].copy_from_slice(b".data\0\0\0");
        d[s1 + 8..s1 + 12].copy_from_slice(&0x100u32.to_le_bytes());
        d[s1 + 12..s1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        d[s1 + 16..s1 + 20].copy_from_slice(&0x0u32.to_le_bytes());
        d[s1 + 20..s1 + 24].copy_from_slice(&0x300u32.to_le_bytes());
        d[s1 + 36..s1 + 40].copy_from_slice(&0xc000_0040u32.to_le_bytes()); // INIT|READ|WRITE
                                                                            // body bytes at file 0x200 = VA 0x1000
        for i in 0..0x100 {
            d[0x200 + i] = (i as u8).wrapping_mul(3);
        }
        d
    }

    #[test]
    fn parses_identity_and_sections() {
        let pe = PeImage::parse(synth_pe32()).unwrap();
        assert!(pe.is_x86());
        assert_eq!(pe.image_base, 0x0040_0000);
        assert_eq!(pe.size_of_image, 0x3000);
        assert_eq!(pe.timestamp, 0x4b22_c67e);
        assert_eq!(pe.sections.len(), 2);
        assert_eq!(pe.section(".text").unwrap().virtual_address, 0x0040_1000);
        assert!(pe.section(".text").unwrap().is_executable());
        assert!(pe.section(".data").unwrap().is_writable());
        assert!(!pe.has_relocations());
        assert!(pe.is_fixed_base());
    }

    #[test]
    fn va_mapping_and_bytes() {
        let pe = PeImage::parse(synth_pe32()).unwrap();
        assert_eq!(pe.va_to_offset(0x0040_1000), Some(0x200));
        assert_eq!(pe.va_to_offset(0x0040_10ff), Some(0x2ff));
        assert_eq!(pe.va_to_offset(0x0040_1100), None, "past raw_size of .text");
        // .data has raw_size 0 -> BSS-like, no file bytes
        assert_eq!(pe.va_to_offset(0x0040_2000), None);
        let b = pe.bytes_at_va(0x0040_1000, 4).unwrap();
        assert_eq!(b, &[0, 3, 6, 9]);
        assert!(pe.bytes_at_va(0x0040_1000, 0x200).is_none());
    }

    #[test]
    fn rejects_bad_inputs() {
        assert_eq!(PeImage::parse(vec![]).unwrap_err(), PeError::TooShort);
        assert_eq!(
            PeImage::parse(b"hello world".to_vec()).unwrap_err(),
            PeError::TooShort
        );
        let mut mz = vec![0u8; 0x100];
        mz[0..2].copy_from_slice(b"MZ");
        assert_eq!(PeImage::parse(mz).unwrap_err(), PeError::NotPe);
        let mut pe64 = synth_pe32();
        pe64[0x98..0x9a].copy_from_slice(&0x020bu16.to_le_bytes()); // PE32+ magic
        assert_eq!(PeImage::parse(pe64).unwrap_err(), PeError::NotPe32);
    }
}
