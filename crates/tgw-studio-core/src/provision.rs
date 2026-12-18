//! Getting a node's config record ready, and keeping the key file in step with it.
//!
//! [`prepare`] checks the settings and picks the key, writing nothing. [`Prepared::save_key`]
//! then saves a new key to the key file, and only then hands over the record. If the write to the
//! node fails after that, the file already holds the key and a retry reuses it: the file never
//! misses a key that a node holds.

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

/// A checked record whose key may not be saved yet.
#[derive(Debug)]
pub struct Prepared {
    ready: Ready,
    /// The key file with the new key in it, if the key is new.
    unsaved: Option<KeyFile>,
}

/// A record ready to write, whose key is in the key file.
#[derive(Debug)]
pub struct Ready {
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
    /// What the record holds and where its key goes.
    #[must_use]
    pub fn report(&self) -> &ProvisionReport {
        &self.ready.report
    }

    /// Saves a new key to the key file, and hands over the record to write.
    pub fn save_key(self) -> Result<Ready, ProvisionError> {
        if let Some(keys) = &self.unsaved {
            keys.write(&self.ready.report.key_file)?;
        }
        Ok(self.ready)
    }
}

impl Ready {
    /// The record to write.
    #[must_use]
    pub fn record(&self) -> &ConfigRecord {
        &self.record
    }

    /// What the record holds and where its key is.
    #[must_use]
    pub fn report(&self) -> &ProvisionReport {
        &self.report
    }
}

/// Checks the settings and builds the node's record, writing nothing. The key is the one the key
/// file has for this UID, or a new one if it has none or `renew_key` is set.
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
    }
    let report = ProvisionReport {
        config: record.summary().clone(),
        key_file: key_file.to_owned(),
        new_key,
        nodes_in_key_file: keys.len(),
    };
    Ok(Prepared {
        ready: Ready { record, report },
        unsaved: new_key.then_some(keys),
    })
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

    fn key_in_record(ready: &Ready) -> [u8; 32] {
        *tgw_devcfg::DeviceConfig::decode(ready.record().as_bytes())
            .unwrap()
            .command_key()
    }

    fn ready(uid: u32, path: &Path, renew: bool) -> Ready {
        prepare(&settings(uid), path, renew)
            .unwrap()
            .save_key()
            .unwrap()
    }

    #[test]
    fn saves_new_keys_before_handing_over_the_record_and_reuses_them() {
        let dir = std::env::temp_dir().join(format!("tgw-studio-prov-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("nodes.tgwkeys.json");

        let unsaved = prepare(&settings(1), &path, false).unwrap();
        assert!(unsaved.report().new_key);
        assert!(!path.exists(), "prepare writes nothing");
        let first = unsaved.save_key().unwrap();
        let file = KeyFile::read_or_new(&path).unwrap();
        assert_eq!(file.get(1).unwrap().as_bytes(), &key_in_record(&first));

        let again = ready(1, &path, false);
        assert!(!again.report().new_key);
        assert_eq!(key_in_record(&again), key_in_record(&first));

        let renewed = ready(1, &path, true);
        assert!(renewed.report().new_key);
        assert_ne!(key_in_record(&renewed), key_in_record(&first));
        let file = KeyFile::read_or_new(&path).unwrap();
        assert_eq!(file.get(1).unwrap().as_bytes(), &key_in_record(&renewed));

        let other = ready(2, &path, false);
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
