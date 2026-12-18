//! The node config record the firmware reads from its `tgwcfg` partition at boot: UID, Wi-Fi,
//! gateway address, timing and command key, encoded by the same `tgw-devcfg` crate the firmware
//! decodes it with.

use std::net::SocketAddrV4;

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::keys::{CommandKey, format_uid, parse_uid};

pub use tgw_devcfg::RECORD_LEN;

/// Gateway TCP port when none is given.
pub const DEFAULT_GATEWAY_PORT: u16 = 9000;
/// Seconds between samples when none is given (the firmware's build-time default).
pub const DEFAULT_SAMPLE_INTERVAL_SECS: u16 = 5;
/// Heartbeat every N samples when none is given (the firmware's build-time default).
pub const DEFAULT_HEARTBEAT_EVERY: u16 = 6;

/// What one node should be set up with.
#[derive(Clone, Deserialize)]
pub struct NodeSettings {
    /// Node UID, as a number or as text such as `"0x32000001"`.
    #[serde(deserialize_with = "uid_from_json")]
    pub device_uid: u32,
    /// Wi-Fi network name.
    pub wifi_ssid: String,
    /// Wi-Fi password; empty for an open network. Wiped from memory when dropped.
    pub wifi_password: Zeroizing<String>,
    /// Gateway address and TCP port.
    pub gateway: SocketAddrV4,
    /// Seconds between samples.
    #[serde(default = "default_interval")]
    pub sample_interval_secs: u16,
    /// Heartbeat in place of every Nth sample; `0` turns heartbeats off.
    #[serde(default = "default_heartbeat")]
    pub heartbeat_every: u16,
}

const fn default_interval() -> u16 {
    DEFAULT_SAMPLE_INTERVAL_SECS
}

const fn default_heartbeat() -> u16 {
    DEFAULT_HEARTBEAT_EVERY
}

fn uid_from_json<'de, D: Deserializer<'de>>(de: D) -> Result<u32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Uid {
        Number(u32),
        Text(String),
    }
    match Uid::deserialize(de)? {
        Uid::Number(uid) => Ok(uid),
        Uid::Text(text) => parse_uid(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("{text:?} is not a device UID"))),
    }
}

impl std::fmt::Debug for NodeSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeSettings")
            .field("device_uid", &format_uid(self.device_uid))
            .field("wifi_ssid", &self.wifi_ssid)
            .field("wifi_password", &"<redacted>")
            .field("gateway", &self.gateway)
            .field("sample_interval_secs", &self.sample_interval_secs)
            .field("heartbeat_every", &self.heartbeat_every)
            .finish()
    }
}

/// Settings the firmware would refuse.
#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
#[error("{0}")]
pub struct ConfigError(pub tgw_devcfg::ConfigError);

/// What a record holds, without the password or the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigSummary {
    /// Node UID, `0x32000001`.
    pub device_uid: String,
    /// Wi-Fi network name.
    pub wifi_ssid: String,
    /// The network has a password (`false`: open network).
    pub wifi_password_set: bool,
    /// Gateway address and port.
    pub gateway: String,
    /// Seconds between samples.
    pub sample_interval_secs: u16,
    /// Heartbeat every N samples.
    pub heartbeat_every: u16,
}

impl ConfigSummary {
    fn of(config: &tgw_devcfg::DeviceConfig) -> Self {
        Self {
            device_uid: format_uid(config.device_uid()),
            wifi_ssid: config.wifi_ssid().to_owned(),
            wifi_password_set: !config.wifi_password().is_empty(),
            gateway: SocketAddrV4::new(config.gateway_ip().into(), config.gateway_port())
                .to_string(),
            sample_interval_secs: config.sample_interval_secs(),
            heartbeat_every: config.heartbeat_every(),
        }
    }
}

/// An encoded record, ready to write. The bytes hold the password and the key, so they are wiped
/// from memory when dropped.
pub struct ConfigRecord {
    bytes: Zeroizing<[u8; RECORD_LEN]>,
    summary: ConfigSummary,
}

impl ConfigRecord {
    /// Checks the settings the way the firmware will and encodes them with `key`.
    pub fn build(settings: &NodeSettings, key: &CommandKey) -> Result<Self, ConfigError> {
        let config = tgw_devcfg::DeviceConfig::new(&tgw_devcfg::Settings {
            device_uid: settings.device_uid,
            wifi_ssid: &settings.wifi_ssid,
            wifi_password: &settings.wifi_password,
            gateway_ip: settings.gateway.ip().octets(),
            gateway_port: settings.gateway.port(),
            command_key: *key.as_bytes(),
            sample_interval_secs: settings.sample_interval_secs,
            heartbeat_every: settings.heartbeat_every,
        })
        .map_err(ConfigError)?;
        Ok(Self {
            bytes: Zeroizing::new(config.encode()),
            summary: ConfigSummary::of(&config),
        })
    }

    /// The record, as it goes at the start of the `tgwcfg` partition.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..]
    }

    /// What the record holds, without secrets.
    #[must_use]
    pub fn summary(&self) -> &ConfigSummary {
        &self.summary
    }
}

impl std::fmt::Debug for ConfigRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigRecord")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

/// What a node's `tgwcfg` partition holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RecordState {
    /// Erased: the node runs on its build-time settings.
    Blank,
    /// A valid record.
    Provisioned(ConfigSummary),
    /// Something that is not a valid record; the node falls back to build-time settings.
    Damaged {
        /// What is wrong with it.
        reason: String,
    },
}

/// Reads the start of a `tgwcfg` partition.
#[must_use]
pub fn inspect(bytes: &[u8]) -> RecordState {
    match tgw_devcfg::DeviceConfig::decode(bytes) {
        Ok(config) => RecordState::Provisioned(ConfigSummary::of(&config)),
        Err(tgw_devcfg::DecodeError::Blank) => RecordState::Blank,
        Err(e) => RecordState::Damaged {
            reason: e.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> NodeSettings {
        serde_json::from_str(
            r#"{"device_uid":"0x32000001","wifi_ssid":"bench","wifi_password":"correct horse",
                "gateway":"192.168.1.50:9000"}"#,
        )
        .unwrap()
    }

    #[test]
    fn builds_a_record_the_firmware_decodes() {
        let key = CommandKey::generate().unwrap();
        let record = ConfigRecord::build(&settings(), &key).unwrap();
        assert_eq!(record.as_bytes().len(), RECORD_LEN);
        assert_eq!(&record.as_bytes()[..4], b"TGWC");
        let decoded = tgw_devcfg::DeviceConfig::decode(record.as_bytes()).unwrap();
        assert_eq!(decoded.device_uid(), 0x3200_0001);
        assert_eq!(decoded.wifi_password(), "correct horse");
        assert_eq!(decoded.command_key(), key.as_bytes());
        assert_eq!(decoded.sample_interval_secs(), DEFAULT_SAMPLE_INTERVAL_SECS);
        assert_eq!(decoded.heartbeat_every(), DEFAULT_HEARTBEAT_EVERY);
        let summary = record.summary();
        assert_eq!(summary.device_uid, "0x32000001");
        assert_eq!(summary.gateway, "192.168.1.50:9000");
        assert!(summary.wifi_password_set);
        assert_eq!(
            inspect(record.as_bytes()),
            RecordState::Provisioned(summary.clone())
        );
    }

    #[test]
    fn refuses_what_the_firmware_refuses() {
        let key = CommandKey::generate().unwrap();
        let mut short = settings();
        short.wifi_password = Zeroizing::new("1234567".into());
        let err = ConfigRecord::build(&short, &key).unwrap_err();
        assert_eq!(err.0, tgw_devcfg::ConfigError::PasswordLength(7));
        let mut zero = settings();
        zero.sample_interval_secs = 0;
        assert!(ConfigRecord::build(&zero, &key).is_err());
    }

    #[test]
    fn reads_blank_and_damaged_partitions() {
        assert_eq!(inspect(&[0xFF; 4096]), RecordState::Blank);
        let record = ConfigRecord::build(&settings(), &CommandKey::generate().unwrap()).unwrap();
        let mut bytes = record.as_bytes().to_vec();
        bytes[30] ^= 1;
        assert!(matches!(inspect(&bytes), RecordState::Damaged { .. }));
    }

    #[test]
    fn never_prints_the_password() {
        let s = settings();
        let record = ConfigRecord::build(&s, &CommandKey::generate().unwrap()).unwrap();
        for text in [format!("{s:?}"), format!("{record:?}")] {
            assert!(!text.contains("correct horse"), "{text}");
        }
        let json = serde_json::to_string(&inspect(record.as_bytes())).unwrap();
        assert!(json.contains(r#""state":"provisioned""#), "{json}");
        assert!(!json.contains("correct horse"));
    }

    #[test]
    fn accepts_decimal_uids_and_refuses_others() {
        let json = r#"{"device_uid":838860801,"wifi_ssid":"a","wifi_password":"",
                       "gateway":"10.0.0.2:9000"}"#;
        assert_eq!(
            serde_json::from_str::<NodeSettings>(json)
                .unwrap()
                .device_uid,
            0x3200_0001
        );
        let bad = json.replace("838860801", r#""node-1""#);
        assert!(serde_json::from_str::<NodeSettings>(&bad).is_err());
    }
}
