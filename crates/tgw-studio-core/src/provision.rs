//! Getting a node's config record ready, and keeping the key file in step with it.
//!
//! The key file is written before anything goes to the node. If the write to the node then
//! fails, the file already holds the key, and a retry reuses it: the file never misses a key that
//! a node holds.

use std::path::{Path, PathBuf};

use serde::Serialize;
use thiserror::Error;

use crate::config::{ConfigError, ConfigRecord, ConfigSummary, NodeSettings};
use crate::keys::{CommandKey, KeyError, KeyFile, KeyFileError};

/// Why a node could not be prepared.
#[derive(Debug, Error)]
pub enum ProvisionError {
    /// The settings would be refused by the firmware.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// No key could be drawn.
    #[error(transparent)]
    Key(#[from] KeyError),
    /// The key file could not be read or written.
    #[error(transparent)]
    KeyFile(#[from] KeyFileError),
}

/// A record ready to write, whose key is already in the key file.
#[derive(Debug)]
pub struct Prepared {
    record: ConfigRecord,
    report: ProvisionReport,
}

/// What preparing a node did, for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProvisionReport {
    /// What the record holds, without secrets.
    pub config: ConfigSummary,
    /// The key file.
    pub key_file: PathBuf,
    /// A new key was drawn (`false`: the node keeps the key the file had for it).
    pub new_key: bool,
    /// Nodes in the key file.
    pub nodes_in_key_file: usize,
}

impl Prepared {
    /// The record to write.
    #[must_use]
    pub fn record(&self) -> &ConfigRecord {
        &self.record
    }

    /// What was done.
    #[must_use]
    pub fn report(&self) -> &ProvisionReport {
        &self.report
    }
}

/// Builds the node's record. The key is the one the key file has for this UID, or a new one if
/// it has none or `renew_key` is set; a new key is saved to the file before this returns.
pub fn prepare(
    settings: &NodeSettings,
    key_file: &Path,
    renew_key: bool,
) -> Result<Prepared, ProvisionError> {
    let mut keys = KeyFile::read_or_new(key_file)?;
    let uid = settings.device_uid;
    let (key, new_key) = match keys.get(uid) {
        Some(key) if !renew_key => (key.clone(), false),
        _ => (CommandKey::generate()?, true),
    };
    let record = ConfigRecord::build(settings, &key)?;
    if new_key {
        keys.insert(uid, key);
        keys.write(key_file)?;
    }
    let report = ProvisionReport {
        config: record.summary().clone(),
        key_file: key_file.to_owned(),
        new_key,
        nodes_in_key_file: keys.len(),
    };
    Ok(Prepared { record, report })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn settings(uid: u32) -> NodeSettings {
        let json = format!(
            r#"{{"device_uid":{uid},"wifi_ssid":"bench","wifi_password":"correct horse",
                 "gateway":"192.168.1.50:9000"}}"#
        );
        serde_json::from_str(&json).unwrap()
    }

    fn key_in_record(prepared: &Prepared) -> [u8; 32] {
        *tgw_devcfg::DeviceConfig::decode(prepared.record().as_bytes())
            .unwrap()
            .command_key()
    }

    #[test]
    fn saves_new_keys_first_and_reuses_them() {
        let dir = std::env::temp_dir().join(format!("tgw-studio-prov-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("nodes.tgwkeys.json");

        let first = prepare(&settings(1), &path, false).unwrap();
        assert!(first.report().new_key);
        let file = KeyFile::read_or_new(&path).unwrap();
        assert_eq!(file.get(1).unwrap().as_bytes(), &key_in_record(&first));

        let again = prepare(&settings(1), &path, false).unwrap();
        assert!(!again.report().new_key);
        assert_eq!(key_in_record(&again), key_in_record(&first));

        let renewed = prepare(&settings(1), &path, true).unwrap();
        assert!(renewed.report().new_key);
        assert_ne!(key_in_record(&renewed), key_in_record(&first));

        let other = prepare(&settings(2), &path, false).unwrap();
        assert_eq!(other.report().nodes_in_key_file, 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn leaves_the_key_file_alone_when_settings_are_refused() {
        let dir = std::env::temp_dir().join(format!("tgw-studio-prov-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("nodes.tgwkeys.json");
        let mut bad = settings(1);
        bad.sample_interval_secs = 0;
        assert!(matches!(
            prepare(&bad, &path, false),
            Err(ProvisionError::Config(_))
        ));
        assert!(!path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
