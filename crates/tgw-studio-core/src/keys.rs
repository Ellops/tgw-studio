//! Per-device command keys, and the key file `telemetry-gateway` imports with
//! `cargo loco task keys:import file:<path>`.
//!
//! Each node gets its own random 32-byte key: the tool writes it into the node's config record and
//! into the key file, and the gateway signs that node's commands with it. A key file is a secret:
//! import it, then delete it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::hex::{self, HexError};

/// Value of the key file's `format` field.
pub const KEY_FILE_FORMAT: &str = "tgw-command-keys";
/// Value of the key file's `version` field.
pub const KEY_FILE_VERSION: u32 = 1;

/// A node's 32-byte command key. Its `Debug` output never shows the key, and it is wiped from
/// memory when dropped.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct CommandKey([u8; tgw_devcfg::COMMAND_KEY_LEN]);

/// A key the tool refuses.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum KeyError {
    /// Not 64 hex digits, or not hex at all.
    #[error("bad command key: {0}")]
    Hex(HexError),
    /// All zeros, all `0xFF`, or the published development key.
    #[error("the command key is all zeros, all FF or the published development key")]
    Weak,
    /// The system's random source failed.
    #[error("no random bytes from the system: {0}")]
    Random(String),
}

impl CommandKey {
    /// Draws a new key from the operating system's secure random source.
    pub fn generate() -> Result<Self, KeyError> {
        loop {
            let mut key = Self([0; tgw_devcfg::COMMAND_KEY_LEN]);
            getrandom::fill(&mut key.0).map_err(|e| KeyError::Random(e.to_string()))?;
            if !key.is_weak() {
                return Ok(key);
            }
        }
    }

    /// Reads 64 hex digits, refusing weak keys.
    pub fn from_hex(text: &str) -> Result<Self, KeyError> {
        let key = Self(hex::decode(text).map_err(KeyError::Hex)?);
        if key.is_weak() {
            return Err(KeyError::Weak);
        }
        Ok(key)
    }

    /// The key as 64 hex digits.
    #[must_use]
    pub fn to_hex(&self) -> String {
        hex::encode(&self.0)
    }

    /// The raw key.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; tgw_devcfg::COMMAND_KEY_LEN] {
        &self.0
    }

    fn is_weak(&self) -> bool {
        self.0 == [0; tgw_devcfg::COMMAND_KEY_LEN]
            || self.0 == [0xFF; tgw_devcfg::COMMAND_KEY_LEN]
            || self.0 == tgw_devcfg::DEV_COMMAND_KEY
    }
}

impl std::fmt::Debug for CommandKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CommandKey(<redacted>)")
    }
}

/// Formats a device UID the way the firmware and the gateway write it: `0x32000001`.
#[must_use]
pub fn format_uid(uid: u32) -> String {
    format!("0x{uid:08X}")
}

/// Reads a device UID as hex (`0x32000001`) or decimal (`838860801`).
#[must_use]
pub fn parse_uid(text: &str) -> Option<u32> {
    let text = text.trim().replace('_', "");
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// A key file the tool cannot use.
#[derive(Debug, Error)]
pub enum KeyFileError {
    /// Reading or writing the file failed.
    #[error("key file: {0}")]
    Io(#[from] io::Error),
    /// Not the expected JSON.
    #[error("the key file is not valid JSON: {0}")]
    Json(String),
    /// Another format or version.
    #[error("not a tgw-command-keys version 1 file (format {format:?}, version {version})")]
    Format {
        /// The `format` field.
        format: String,
        /// The `version` field.
        version: u32,
    },
    /// An entry's UID does not parse.
    #[error("entry {index}: {value:?} is not a device UID")]
    DeviceUid {
        /// Entry position.
        index: usize,
        /// The UID text.
        value: String,
    },
    /// An entry's key is refused.
    #[error("entry {index} ({uid}): {error}")]
    Key {
        /// Entry position.
        index: usize,
        /// The entry's UID.
        uid: String,
        /// Why the key is refused.
        error: KeyError,
    },
    /// Two entries for one device.
    #[error("device {0} is listed twice")]
    Duplicate(String),
}

#[derive(Serialize, Deserialize)]
struct KeyFileJson {
    format: String,
    version: u32,
    keys: Vec<KeyEntryJson>,
}

#[derive(Serialize, Deserialize)]
struct KeyEntryJson {
    device_uid: String,
    command_key: String,
}

/// The command keys of several nodes, by device UID.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyFile {
    keys: BTreeMap<u32, CommandKey>,
}

impl KeyFile {
    /// An empty key file.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads a key file. Like the gateway, it refuses the whole file over one bad entry.
    pub fn parse(json: &str) -> Result<Self, KeyFileError> {
        let file: KeyFileJson =
            serde_json::from_str(json).map_err(|e| KeyFileError::Json(e.to_string()))?;
        if file.format != KEY_FILE_FORMAT || file.version != KEY_FILE_VERSION {
            return Err(KeyFileError::Format {
                format: file.format,
                version: file.version,
            });
        }
        let mut keys = BTreeMap::new();
        for (index, entry) in file.keys.iter().enumerate() {
            let uid = parse_uid(&entry.device_uid).ok_or_else(|| KeyFileError::DeviceUid {
                index,
                value: entry.device_uid.clone(),
            })?;
            let key =
                CommandKey::from_hex(&entry.command_key).map_err(|error| KeyFileError::Key {
                    index,
                    uid: format_uid(uid),
                    error,
                })?;
            if keys.insert(uid, key).is_some() {
                return Err(KeyFileError::Duplicate(format_uid(uid)));
            }
        }
        Ok(Self { keys })
    }

    /// Reads a key file from disk, or starts an empty one if there is none.
    pub fn read_or_new(path: &Path) -> Result<Self, KeyFileError> {
        match fs::read_to_string(path) {
            Ok(json) => Self::parse(&json),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::new()),
            Err(e) => Err(e.into()),
        }
    }

    /// Adds a node's key, replacing the one it had.
    pub fn insert(&mut self, uid: u32, key: CommandKey) -> Option<CommandKey> {
        self.keys.insert(uid, key)
    }

    /// A node's key.
    #[must_use]
    pub fn get(&self, uid: u32) -> Option<&CommandKey> {
        self.keys.get(&uid)
    }

    /// Number of nodes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// No nodes yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The file as the gateway reads it, ordered by UID.
    #[must_use]
    pub fn to_json(&self) -> String {
        let file = KeyFileJson {
            format: KEY_FILE_FORMAT.into(),
            version: KEY_FILE_VERSION,
            keys: self
                .keys
                .iter()
                .map(|(uid, key)| KeyEntryJson {
                    device_uid: format_uid(*uid),
                    command_key: key.to_hex(),
                })
                .collect(),
        };
        let mut json = serde_json::to_string_pretty(&file).unwrap_or_default();
        json.push('\n');
        json
    }

    /// Writes the file, creating its folder if needed. It goes to a temporary file first, so a
    /// failed write never leaves half a key file behind.
    pub fn write(&self, path: &Path) -> Result<(), KeyFileError> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        fs::write(&tmp, self.to_json())?;
        fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    #[test]
    fn generated_keys_differ_and_round_trip() {
        let a = CommandKey::generate().unwrap();
        let b = CommandKey::generate().unwrap();
        assert_ne!(a, b);
        assert_eq!(CommandKey::from_hex(&a.to_hex()).unwrap(), a);
        assert_eq!(format!("{a:?}"), "CommandKey(<redacted>)");
    }

    #[test]
    fn refuses_weak_keys() {
        for weak in [
            "00".repeat(32),
            "ff".repeat(32),
            hex::encode(&tgw_devcfg::DEV_COMMAND_KEY),
        ] {
            assert_eq!(CommandKey::from_hex(&weak), Err(KeyError::Weak));
        }
        assert!(matches!(CommandKey::from_hex("abc"), Err(KeyError::Hex(_))));
    }

    #[test]
    fn uids_read_as_the_gateway_reads_them() {
        assert_eq!(parse_uid("0x32000001"), Some(0x3200_0001));
        assert_eq!(parse_uid("0X3200_0001"), Some(0x3200_0001));
        assert_eq!(parse_uid(" 838860801 "), Some(0x3200_0001));
        assert_eq!(parse_uid("0x1_0000_0000"), None);
        assert_eq!(parse_uid("node-1"), None);
        assert_eq!(format_uid(0x3200_00AB), "0x320000AB");
    }

    #[test]
    fn writes_the_gateway_format() {
        let mut file = KeyFile::new();
        file.insert(0x3200_0002, CommandKey::from_hex(KEY_HEX).unwrap());
        file.insert(
            0x3200_0001,
            CommandKey::from_hex(&KEY_HEX.replace("00", "ab")).unwrap(),
        );
        let json: serde_json::Value = serde_json::from_str(&file.to_json()).unwrap();
        assert_eq!(json["format"], "tgw-command-keys");
        assert_eq!(json["version"], 1);
        assert_eq!(json["keys"][0]["device_uid"], "0x32000001");
        assert_eq!(json["keys"][1]["device_uid"], "0x32000002");
        assert_eq!(json["keys"][1]["command_key"], KEY_HEX);
        assert_eq!(KeyFile::parse(&file.to_json()).unwrap(), file);
    }

    #[test]
    fn refuses_a_file_with_one_bad_entry() {
        let entry =
            |uid: &str, key: &str| format!(r#"{{"device_uid":"{uid}","command_key":"{key}"}}"#);
        let file = |entries: &[String]| {
            format!(
                r#"{{"format":"tgw-command-keys","version":1,"keys":[{}]}}"#,
                entries.join(",")
            )
        };
        let good = entry("0x32000001", KEY_HEX);
        assert_eq!(
            KeyFile::parse(&file(std::slice::from_ref(&good)))
                .unwrap()
                .len(),
            1
        );
        let dup = file(&[good.clone(), entry("838860801", KEY_HEX)]);
        assert!(matches!(
            KeyFile::parse(&dup),
            Err(KeyFileError::Duplicate(_))
        ));
        let weak = file(&[good.clone(), entry("0x32000002", &"00".repeat(32))]);
        assert!(matches!(
            KeyFile::parse(&weak),
            Err(KeyFileError::Key { index: 1, .. })
        ));
        let uid = file(&[entry("node", KEY_HEX)]);
        assert!(matches!(
            KeyFile::parse(&uid),
            Err(KeyFileError::DeviceUid { .. })
        ));
        let other = r#"{"format":"tgw-command-keys","version":2,"keys":[]}"#;
        assert!(matches!(
            KeyFile::parse(other),
            Err(KeyFileError::Format { .. })
        ));
    }

    #[test]
    fn writes_and_reads_back_from_disk() {
        let dir = std::env::temp_dir().join(format!("tgw-studio-keys-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys.json");
        assert!(KeyFile::read_or_new(&path).unwrap().is_empty());
        let mut file = KeyFile::new();
        file.insert(0x3200_0001, CommandKey::generate().unwrap());
        file.write(&path).unwrap();
        assert_eq!(KeyFile::read_or_new(&path).unwrap(), file);
        fs::remove_dir_all(&dir).unwrap();
    }
}
