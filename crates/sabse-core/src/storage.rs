//! Bounded, atomic side-file persistence. Save identities are explicit strings, never Lua floats.
//! Payloads are JSON with a SHA-256 envelope; migrations belong to the owning Lua mod.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
const HEADER: &str = "{\"format\":\"sabse-state-1\",\"payload_sha256\":\"";
const MIDDLE: &str = "\",\"payload\":";
static SERIAL: AtomicU64 = AtomicU64::new(0);
static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug)]
pub enum StorageError {
    InvalidIdentity,
    InvalidModId,
    InvalidPath(String),
    TooLarge,
    InvalidJson,
    Corrupt(String),
    Io(std::io::Error),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIdentity => f.write_str("save identity must be 1..128 lowercase ASCII letters, digits, '-' or '_': bind an explicit save first"),
            Self::InvalidModId => f.write_str("mod id must be 1..64 lowercase ASCII letters, digits, '.', '-' or '_'; no empty dot components"),
            Self::InvalidPath(reason) => write!(f, "persistence path refused: {reason}"),
            Self::TooLarge => f.write_str("state payload exceeds 1 MiB limit"),
            Self::InvalidJson => f.write_str("state must be complete valid JSON (maximum nesting 32)"),
            Self::Corrupt(reason) => write!(f, "state integrity failure: {reason}"),
            Self::Io(error) => write!(f, "persistence I/O: {error}"),
        }
    }
}

impl std::error::Error for StorageError {}
impl From<std::io::Error> for StorageError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePaths {
    pub primary: PathBuf,
    pub last_good: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadSource {
    Primary,
    LastGood,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredValue {
    pub json: String,
    pub source: ReadSource,
    /// Present when the primary was corrupt and the previous good state was used.
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

fn safe_component(text: &str, limit: usize, dots: bool) -> bool {
    !text.is_empty()
        && text.len() <= limit
        && text.bytes().all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || c == b'-'
                || c == b'_'
                || (dots && c == b'.')
        })
        && !text.split('.').any(str::is_empty)
        && !matches!(
            text,
            "con"
                | "prn"
                | "aux"
                | "nul"
                | "com1"
                | "com2"
                | "com3"
                | "com4"
                | "com5"
                | "com6"
                | "com7"
                | "com8"
                | "com9"
                | "lpt1"
                | "lpt2"
                | "lpt3"
                | "lpt4"
                | "lpt5"
                | "lpt6"
                | "lpt7"
                | "lpt8"
                | "lpt9"
        )
        && !matches!(
            text.split('.').next().unwrap_or(""),
            "con"
                | "prn"
                | "aux"
                | "nul"
                | "com1"
                | "com2"
                | "com3"
                | "com4"
                | "com5"
                | "com6"
                | "com7"
                | "com8"
                | "com9"
                | "lpt1"
                | "lpt2"
                | "lpt3"
                | "lpt4"
                | "lpt5"
                | "lpt6"
                | "lpt7"
                | "lpt8"
                | "lpt9"
        )
}

fn plain(path: &Path) -> Result<(), StorageError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if metadata.file_type().is_symlink() || reparse {
        return Err(StorageError::InvalidPath(format!(
            "linked/reparse component {}",
            path.display()
        )));
    }
    Ok(())
}

fn plain_chain(path: &Path) -> Result<(), StorageError> {
    for component in path.ancestors() {
        plain(component)?;
    }
    Ok(())
}

impl Store {
    /// Does not create directories or read a game save. The caller chooses an owned state root.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, StorageError> {
        let root = root.as_ref();
        if root.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(StorageError::InvalidPath("parent traversal".into()));
        }
        let root = if root.is_absolute() {
            root.to_path_buf()
        } else {
            std::env::current_dir()?.join(root)
        };
        plain_chain(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn paths(&self, save_id: &str, mod_id: &str) -> Result<StoragePaths, StorageError> {
        if !safe_component(save_id, 128, false) {
            return Err(StorageError::InvalidIdentity);
        }
        if !safe_component(mod_id, 64, true) {
            return Err(StorageError::InvalidModId);
        }
        let dir = self.root.join(save_id);
        let paths = StoragePaths {
            primary: dir.join(format!("{mod_id}.json")),
            last_good: dir.join(format!("{mod_id}.lastgood.json")),
        };
        for path in [&paths.primary, &paths.last_good] {
            if !path.starts_with(&self.root) {
                return Err(StorageError::InvalidPath("escaped root".into()));
            }
            plain_chain(path)?;
        }
        // A dotted id must not alias another mod's reserved backup suffix.
        if mod_id.ends_with(".lastgood") {
            return Err(StorageError::InvalidModId);
        }
        Ok(paths)
    }

    pub fn read(&self, save_id: &str, mod_id: &str) -> Result<Option<StoredValue>, StorageError> {
        let paths = self.paths(save_id, mod_id)?;
        match read_envelope(&paths.primary) {
            Ok(Some(json)) => Ok(Some(StoredValue {
                json,
                source: ReadSource::Primary,
                warning: None,
            })),
            primary => {
                // Permission and path failures are not corruption: never hide a redirection or access refusal.
                if let Err(StorageError::InvalidPath(_) | StorageError::Io(_)) = &primary {
                    return primary.map(|_| None);
                }
                let warning = match &primary {
                    Err(error) => Some(error.to_string()),
                    _ => None,
                };
                match read_envelope(&paths.last_good)? {
                    Some(json) => Ok(Some(StoredValue {
                        json,
                        source: ReadSource::LastGood,
                        warning,
                    })),
                    None => match primary {
                        Ok(None) => Ok(None),
                        Err(error) => Err(error),
                        _ => unreachable!(),
                    },
                }
            }
        }
    }

    /// Commit one mod's JSON. On an update, the previous valid primary is committed as last-good first.
    /// First writes have no previous generation; a failed rename leaves the prior primary intact.
    pub fn write(
        &self,
        save_id: &str,
        mod_id: &str,
        json: &str,
    ) -> Result<StoragePaths, StorageError> {
        let _guard = WRITE_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let paths = self.paths(save_id, mod_id)?;
        validate_json(json)?;
        let encoded = envelope(json.trim());
        plain_chain(paths.primary.parent().expect("primary has parent"))?;
        fs::create_dir_all(paths.primary.parent().expect("primary has parent"))?;
        // Verify canonical containment once directories exist, as well as the pre-write component checks.
        let root = self.root.canonicalize()?;
        let parent = paths
            .primary
            .parent()
            .expect("primary has parent")
            .canonicalize()?;
        if !parent.starts_with(root) {
            return Err(StorageError::InvalidPath(
                "canonical parent escaped root".into(),
            ));
        }
        match read_envelope(&paths.primary) {
            Ok(Some(previous)) => atomic_write(&paths.last_good, envelope(&previous).as_bytes())?,
            Ok(None)
            | Err(StorageError::Corrupt(_) | StorageError::InvalidJson | StorageError::TooLarge) => {
            }
            Err(error) => return Err(error),
        }
        atomic_write(&paths.primary, encoded.as_bytes())?;
        Ok(paths)
    }
}

fn envelope(json: &str) -> String {
    format!(
        "{HEADER}{}{MIDDLE}{json}}}\n",
        crate::hash::sha256_hex(json.as_bytes())
    )
}

fn read_envelope(path: &Path) -> Result<Option<String>, StorageError> {
    plain_chain(path)?;
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let limit = MAX_PAYLOAD_BYTES + 256;
    if file.metadata()?.len() > limit as u64 {
        return Err(StorageError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(StorageError::TooLarge);
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| StorageError::Corrupt("non-UTF-8 envelope".into()))?;
    let rest = text
        .strip_prefix(HEADER)
        .ok_or_else(|| StorageError::Corrupt("unknown envelope".into()))?;
    let (expected, rest) = rest
        .split_once(MIDDLE)
        .ok_or_else(|| StorageError::Corrupt("missing payload".into()))?;
    let payload = rest
        .strip_suffix("}\n")
        .ok_or_else(|| StorageError::Corrupt("truncated envelope".into()))?;
    if expected.len() != 64 || expected != crate::hash::sha256_hex(payload.as_bytes()) {
        return Err(StorageError::Corrupt("payload SHA-256 differs".into()));
    }
    validate_json(payload)?;
    Ok(Some(payload.into()))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    plain_chain(path)?;
    let sequence = SERIAL.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}-{sequence}.tmp", std::process::id()));
    let mut created = false;
    let result = (|| {
        let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
        created = true;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if fs::read(&tmp)? != bytes {
            return Err(StorageError::Corrupt("temporary write mismatch".into()));
        }
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    // Only the exact temporary path we created is removed; no recursive cleanup.
    if created {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Full JSON grammar check with bounded recursion, UTF-8 input, paired surrogate escapes and no Lua values.
pub fn validate_json(json: &str) -> Result<(), StorageError> {
    if json.len() > MAX_PAYLOAD_BYTES {
        return Err(StorageError::TooLarge);
    }
    let mut parser = Json {
        bytes: json.as_bytes(),
        pos: 0,
    };
    parser.value(0).map_err(|_| StorageError::InvalidJson)?;
    parser.ws();
    if parser.pos != parser.bytes.len() {
        return Err(StorageError::InvalidJson);
    }
    Ok(())
}

struct Json<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl Json<'_> {
    fn ws(&mut self) {
        while matches!(self.bytes.get(self.pos), Some(b' ' | b'\r' | b'\n' | b'\t')) {
            self.pos += 1;
        }
    }
    fn take(&mut self, value: u8) -> Result<(), ()> {
        if self.bytes.get(self.pos) != Some(&value) {
            return Err(());
        }
        self.pos += 1;
        Ok(())
    }
    fn literal(&mut self, value: &[u8]) -> Result<(), ()> {
        if self.bytes.get(self.pos..self.pos + value.len()) != Some(value) {
            return Err(());
        }
        self.pos += value.len();
        Ok(())
    }
    fn hex4(&mut self) -> Result<u16, ()> {
        let mut value = 0;
        for _ in 0..4 {
            let byte = *self.bytes.get(self.pos).ok_or(())?;
            self.pos += 1;
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return Err(()),
            };
            value = value * 16 + u16::from(digit);
        }
        Ok(value)
    }
    fn string(&mut self) -> Result<(), ()> {
        self.take(b'"')?;
        loop {
            let byte = *self.bytes.get(self.pos).ok_or(())?;
            self.pos += 1;
            match byte {
                b'"' => return Ok(()),
                0..=31 => return Err(()),
                b'\\' => {
                    let escaped = *self.bytes.get(self.pos).ok_or(())?;
                    self.pos += 1;
                    match escaped {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        b'u' => {
                            let value = self.hex4()?;
                            if (0xD800..=0xDBFF).contains(&value) {
                                self.literal(b"\\u")?;
                                if !(0xDC00..=0xDFFF).contains(&self.hex4()?) {
                                    return Err(());
                                }
                            } else if (0xDC00..=0xDFFF).contains(&value) {
                                return Err(());
                            }
                        }
                        _ => return Err(()),
                    }
                }
                _ => {}
            }
        }
    }
    fn digits(&mut self) -> Result<(), ()> {
        let start = self.pos;
        while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.pos == start {
            Err(())
        } else {
            Ok(())
        }
    }
    fn number(&mut self) -> Result<(), ()> {
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        if self.bytes.get(self.pos) == Some(&b'0') {
            self.pos += 1;
        } else {
            self.digits()?;
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            self.digits()?;
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            self.digits()?;
        }
        Ok(())
    }
    fn value(&mut self, depth: usize) -> Result<(), ()> {
        if depth > 32 {
            return Err(());
        }
        self.ws();
        match self.bytes.get(self.pos) {
            Some(b'"') => self.string(),
            Some(b't') => self.literal(b"true"),
            Some(b'f') => self.literal(b"false"),
            Some(b'n') => self.literal(b"null"),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b'[' | b'{') => {
                let object = self.bytes[self.pos] == b'{';
                let close = if object { b'}' } else { b']' };
                self.pos += 1;
                self.ws();
                if self.bytes.get(self.pos) == Some(&close) {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.ws();
                    if object {
                        self.string()?;
                        self.ws();
                        self.take(b':')?;
                    }
                    self.value(depth + 1)?;
                    self.ws();
                    if self.bytes.get(self.pos) == Some(&close) {
                        self.pos += 1;
                        return Ok(());
                    }
                    self.take(b',')?;
                }
            }
            _ => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn store(tag: &str) -> Store {
        Store::new(crate::testutil::tmp_dir(tag)).unwrap()
    }

    #[test]
    fn payload_roundtrip_and_previous_good_recovery() {
        let store = store("storage-roundtrip");
        let paths = store
            .write("profile-0123", "test.mod", r#"{"schema":1,"score":9}"#)
            .unwrap();
        assert_eq!(
            store
                .read("profile-0123", "test.mod")
                .unwrap()
                .unwrap()
                .source,
            ReadSource::Primary
        );
        store
            .write("profile-0123", "test.mod", r#"{"schema":2,"score":10}"#)
            .unwrap();
        fs::write(paths.primary, b"truncated").unwrap();
        let value = store.read("profile-0123", "test.mod").unwrap().unwrap();
        assert_eq!(value.source, ReadSource::LastGood);
        assert_eq!(value.json, r#"{"schema":1,"score":9}"#);
        assert!(value.warning.is_some());
    }

    #[test]
    fn semantic_tampering_is_detected_and_good_backup_survives_rewrite() {
        let store = store("storage-checksum");
        let paths = store.write("chosen", "mod", r#"{"n":1}"#).unwrap();
        store.write("chosen", "mod", r#"{"n":2}"#).unwrap();
        let text = fs::read_to_string(&paths.primary)
            .unwrap()
            .replace("\"n\":2", "\"n\":8");
        fs::write(&paths.primary, text).unwrap();
        store.write("chosen", "mod", r#"{"n":3}"#).unwrap();
        fs::write(&paths.primary, "corrupt").unwrap();
        assert_eq!(
            store.read("chosen", "mod").unwrap().unwrap().json,
            r#"{"n":1}"#
        );
    }

    #[test]
    fn explicit_identity_and_mod_partition_without_float_conversion() {
        let store = store("storage-identity");
        store.write("16777217", "a", "1").unwrap();
        store.write("16777216", "a", "2").unwrap();
        store.write("16777217", "b", "3").unwrap();
        assert_eq!(store.read("16777217", "a").unwrap().unwrap().json, "1");
        assert_eq!(store.read("16777216", "a").unwrap().unwrap().json, "2");
        assert_eq!(store.read("16777217", "b").unwrap().unwrap().json, "3");
        assert!(store.read("unbound", "a").unwrap().is_none());
    }

    #[test]
    fn invalid_ids_paths_and_reserved_backup_names_are_refused() {
        let store = store("storage-path");
        for id in [
            "", "../x", "A", "x/y", "x\\y", "x:y", "con", "aux", ".", "x.",
        ] {
            assert!(store.paths(id, "mod").is_err(), "{id}");
        }
        for id in ["..", "/x", "mod..x", "MOD", "mod.lastgood", "com1.foo"] {
            assert!(store.paths("save", id).is_err(), "{id}");
        }
        assert!(Store::new(store.root().join("../escape")).is_err());
    }

    #[test]
    fn grammar_and_unicode_validation() {
        for json in [
            "null",
            "true",
            "false",
            "-1.2e+3",
            r#"{"s":"é\uD83D\uDE00","a":[1,null,false]}"#,
            " \n[{}]\t",
        ] {
            assert!(validate_json(json).is_ok(), "{json}");
        }
        for json in [
            "",
            "01",
            "+1",
            "-",
            "1.",
            "1e",
            "NaN",
            "[1,]",
            "{a:1}",
            r#""\uD800""#,
            r#""\uDC00""#,
            r#""\x00""#,
            "{} true",
        ] {
            assert!(validate_json(json).is_err(), "{json}");
        }
        assert!(validate_json(&format!("{}0{}", "[".repeat(34), "]".repeat(34))).is_err());
    }

    #[test]
    fn oversized_and_invalid_write_never_replace_prior_state() {
        let store = store("storage-size");
        store.write("save", "mod", "42").unwrap();
        assert!(matches!(
            store.write("save", "mod", &" ".repeat(MAX_PAYLOAD_BYTES + 1)),
            Err(StorageError::TooLarge)
        ));
        assert!(store.write("save", "mod", "function() end").is_err());
        assert_eq!(store.read("save", "mod").unwrap().unwrap().json, "42");
    }

    #[test]
    fn corrupt_without_backup_is_an_error_and_missing_is_not() {
        let store = store("storage-corrupt");
        assert!(store.read("save", "mod").unwrap().is_none());
        let paths = store.write("save", "mod", "{}").unwrap();
        fs::write(&paths.primary, "not JSON").unwrap();
        assert!(store.read("save", "mod").is_err());
    }

    #[test]
    fn failed_atomic_replace_preserves_existing_primary() {
        let store = store("storage-atomic");
        let paths = store.write("save", "mod", "1").unwrap();
        let _guard = WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let sequence = SERIAL.load(Ordering::Relaxed);
        let temp = paths
            .primary
            .with_extension(format!("{}-{sequence}.tmp", std::process::id()));
        // A collision makes create_new fail before the primary can be touched.
        fs::write(&temp, b"foreign temp file").unwrap();
        let result = atomic_write(&paths.primary, envelope("2").as_bytes());
        assert!(result.is_err());
        assert_eq!(store.read("save", "mod").unwrap().unwrap().json, "1");
        assert_eq!(fs::read(temp).unwrap(), b"foreign temp file");
    }

    #[cfg(windows)]
    #[test]
    fn windows_locked_primary_rename_failure_keeps_old_state() {
        use std::os::windows::fs::OpenOptionsExt;
        let store = store("storage-locked-primary");
        let paths = store.write("save", "mod", "1").unwrap();
        let _guard = WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&paths.primary)
            .unwrap();
        assert!(atomic_write(&paths.primary, envelope("2").as_bytes()).is_err());
        drop(locked);
        assert_eq!(store.read("save", "mod").unwrap().unwrap().json, "1");
        assert!(!fs::read_dir(paths.primary.parent().unwrap())
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "tmp")));
    }

    #[test]
    fn oversized_disk_state_and_corrupt_backup_are_explicit_errors() {
        let store = store("storage-read-limit");
        let paths = store.write("save", "mod", "{}").unwrap();
        fs::write(&paths.primary, vec![b' '; MAX_PAYLOAD_BYTES + 257]).unwrap();
        assert!(matches!(
            store.read("save", "mod"),
            Err(StorageError::TooLarge)
        ));
        fs::write(&paths.last_good, b"also corrupt").unwrap();
        assert!(store.read("save", "mod").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn junction_state_escape_is_refused() {
        let parent = crate::testutil::tmp_dir("storage-junction");
        let outside = parent.join("outside");
        fs::create_dir_all(&outside).unwrap();
        let link = parent.join("store");
        let output = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(matches!(
            Store::new(&link),
            Err(StorageError::InvalidPath(_))
        ));
        fs::remove_dir(link).unwrap();
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }
}
