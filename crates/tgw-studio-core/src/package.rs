//! Signed firmware packages: `TGWPKG01 || OtaOffer frame || app image`, written by
//! `tgw-ota-cli sign --out` and relayed over the air by `telemetry-gateway`.
//!
//! Before anything is written over USB, a package goes through the checks the node itself runs on
//! an OTA offer: the Ed25519 signature over the offer, the SHA-256 of the image and the hardware
//! revision. Two more make sure the image suits the board: it is an ESP app image for the board's
//! chip, and it fits in the app slot. Only a [`VerifiedPackage`] can be flashed.
//!
//! The anti-rollback check stays on the node: over USB the tool can't know what version it runs.

use ed25519_dalek::{Signature, VerifyingKey};
use serde::Serialize;
use tgw2_proto::{FramePayload, OTA_FLAG_REQUIRE_CONFIRM, OTA_OFFER_FRAME_LEN, OtaOfferPayload};
use thiserror::Error;

use crate::board::{Board, LayoutError};
use crate::hex::{self, HexError};

/// First bytes of every package.
pub const MAGIC: [u8; 8] = *b"TGWPKG01";
const IMAGE_START: usize = MAGIC.len() + OTA_OFFER_FRAME_LEN;

/// ESP app image header: magic byte, and where the chip ID sits.
pub(crate) const IMAGE_MAGIC: u8 = 0xE9;
const IMAGE_CHIP_ID: usize = 12;
/// The app descriptor (`esp_app_desc_t`) opens the first segment, after the 24-byte image header
/// and the 8-byte segment header.
const APP_DESC: usize = 32;
const APP_DESC_MAGIC: u32 = 0xABCD_5432;

/// The Ed25519 public key release packages must be signed with: the key the firmware was built
/// with (`TGW_OTA_PUBKEY`), from `tgw-ota-cli keygen`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TrustedKey(VerifyingKey);

/// Text that is not a usable public key.
#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
pub enum TrustedKeyError {
    /// Not 64 hex digits, or not hex at all.
    #[error("bad OTA public key: {0}")]
    Hex(HexError),
    /// 32 bytes that are not an Ed25519 public key.
    #[error("the OTA public key is not a valid Ed25519 key")]
    NotAKey,
}

impl TrustedKey {
    /// Reads 64 hex digits, also accepted as `tgw-ota-cli keygen` prints them
    /// (`verifying_key_hex=...`).
    pub fn from_hex(text: &str) -> Result<Self, TrustedKeyError> {
        let text = text.trim();
        let text = text.strip_prefix("verifying_key_hex=").unwrap_or(text);
        let bytes = hex::decode::<32>(text).map_err(TrustedKeyError::Hex)?;
        VerifyingKey::from_bytes(&bytes)
            .map(Self)
            .map_err(|_| TrustedKeyError::NotAKey)
    }

    /// The key as 64 hex digits.
    #[must_use]
    pub fn to_hex(&self) -> String {
        hex::encode(self.0.as_bytes())
    }

    /// The first 8 bytes in hex, enough to tell keys apart on screen.
    #[must_use]
    pub fn short_id(&self) -> String {
        hex::encode(&self.0.as_bytes()[..8])
    }
}

impl std::fmt::Debug for TrustedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TrustedKey({})", self.short_id())
    }
}

/// Why a package was refused.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum PackageError {
    /// The file does not start with `TGWPKG01`.
    #[error("not a firmware package: it does not start with TGWPKG01")]
    NotAPackage,
    /// The file ends before the image starts.
    #[error("the package ends after {0} bytes, before the image")]
    Truncated(usize),
    /// The offer frame does not decode.
    #[error("the package's offer frame is damaged: {0}")]
    Offer(String),
    /// The image length is not what the offer declares.
    #[error("the offer declares {declared} image bytes but the package carries {actual}")]
    SizeMismatch {
        /// Bytes the offer declares.
        declared: u32,
        /// Bytes after the offer.
        actual: usize,
    },
    /// The offer was not signed by the trusted key.
    #[error("the package is not signed by the trusted OTA key {key}")]
    BadSignature {
        /// Short ID of the trusted key.
        key: String,
    },
    /// The image is not the one the signed offer describes.
    #[error("the image's SHA-256 does not match the signed offer")]
    DigestMismatch,
    /// The offer is for other hardware.
    #[error("the package is for hardware revision {package}; this board is revision {board}")]
    HardwareMismatch {
        /// Revision in the offer.
        package: u16,
        /// Revision of the board.
        board: u16,
    },
    /// The image is not an ESP app image.
    #[error("the image is not an ESP app image")]
    NotAnAppImage,
    /// The image is for another chip.
    #[error("the image is for chip ID {image}; {board} needs chip ID {expected}")]
    WrongChip {
        /// Chip ID in the image header.
        image: u16,
        /// Board name.
        board: &'static str,
        /// Chip ID the board needs.
        expected: u16,
    },
    /// The image does not fit in the app slot.
    #[error("the image is {size} bytes; the app slot holds {slot}")]
    TooLarge {
        /// Image bytes.
        size: usize,
        /// Slot bytes.
        slot: u32,
    },
    /// The board's partition table is unusable.
    #[error(transparent)]
    Layout(#[from] LayoutError),
}

/// What a package says about itself. Before [`Package::verify`] none of it is trusted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PackageInfo {
    /// Version code the node compares against its anti-rollback floor.
    pub version_code: u32,
    /// Hardware revision the image is for.
    pub hw_rev: u16,
    /// Image length, bytes.
    pub image_size: u32,
    /// Chunk size the gateway uses over the air.
    pub chunk_size: u16,
    /// The node must confirm a trial boot before the image is kept.
    pub requires_confirm: bool,
    /// SHA-256 of the image, hex.
    pub sha256: String,
    /// The app descriptor inside the image, when it has one.
    pub app: Option<AppDescriptor>,
}

/// The app descriptor (`esp_app_desc_t`) a firmware build puts at the start of its image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppDescriptor {
    /// Project name.
    pub project: String,
    /// Version string, such as the crate version.
    pub version: String,
    /// Build date.
    pub date: String,
    /// Build time.
    pub time: String,
}

/// A package read from disk, not yet checked.
#[derive(Debug, Clone)]
pub struct Package {
    offer: OtaOfferPayload,
    bytes: Vec<u8>,
}

impl Package {
    /// Splits a package into its offer and image, checking only the framing.
    pub fn parse(bytes: Vec<u8>) -> Result<Self, PackageError> {
        if bytes.len() < MAGIC.len() || bytes[..MAGIC.len()] != MAGIC {
            return Err(PackageError::NotAPackage);
        }
        if bytes.len() < IMAGE_START {
            return Err(PackageError::Truncated(bytes.len()));
        }
        let frame = tgw2_proto::Frame::decode_slice(&bytes[MAGIC.len()..IMAGE_START])
            .map_err(|e| PackageError::Offer(e.to_string()))?;
        let FramePayload::OtaOffer(offer) = frame.payload else {
            return Err(PackageError::Offer("the frame is not an OtaOffer".into()));
        };
        let actual = bytes.len() - IMAGE_START;
        if usize::try_from(offer.image_size).ok() != Some(actual) {
            return Err(PackageError::SizeMismatch {
                declared: offer.image_size,
                actual,
            });
        }
        if offer.chunk_size == 0 {
            return Err(PackageError::Offer("the offer's chunk size is 0".into()));
        }
        Ok(Self { offer, bytes })
    }

    /// The app image.
    #[must_use]
    pub fn image(&self) -> &[u8] {
        &self.bytes[IMAGE_START..]
    }

    /// What the package says about itself.
    #[must_use]
    pub fn info(&self) -> PackageInfo {
        PackageInfo {
            version_code: self.offer.version_code,
            hw_rev: self.offer.hw_rev,
            image_size: self.offer.image_size,
            chunk_size: self.offer.chunk_size,
            requires_confirm: self.offer.flags & OTA_FLAG_REQUIRE_CONFIRM != 0,
            sha256: hex::encode(&self.offer.sha256),
            app: app_descriptor(self.image()),
        }
    }

    /// Runs every check for `board` and returns a package that can be flashed to it.
    pub fn verify(
        self,
        key: &TrustedKey,
        board: &'static Board,
    ) -> Result<VerifiedPackage, PackageError> {
        let signature = Signature::from_bytes(&self.offer.ed25519_sig);
        if key
            .0
            .verify_strict(&self.offer.signed_message(), &signature)
            .is_err()
        {
            return Err(PackageError::BadSignature {
                key: key.short_id(),
            });
        }
        let image = self.image();
        if tgw2_proto::crypto::Sha256::digest(image) != self.offer.sha256 {
            return Err(PackageError::DigestMismatch);
        }
        if self.offer.hw_rev != board.hw_rev {
            return Err(PackageError::HardwareMismatch {
                package: self.offer.hw_rev,
                board: board.hw_rev,
            });
        }
        if image.len() < APP_DESC || image[0] != IMAGE_MAGIC {
            return Err(PackageError::NotAnAppImage);
        }
        let chip = u16::from_le_bytes([image[IMAGE_CHIP_ID], image[IMAGE_CHIP_ID + 1]]);
        if chip != board.chip_id {
            return Err(PackageError::WrongChip {
                image: chip,
                board: board.name,
                expected: board.chip_id,
            });
        }
        let slot = board.layout()?.app.size;
        if image.len() > slot as usize {
            return Err(PackageError::TooLarge {
                size: image.len(),
                slot,
            });
        }
        let info = self.info();
        Ok(VerifiedPackage {
            package: self,
            info,
            board,
        })
    }
}

/// A package whose signature, digest, hardware revision, chip and size all passed for one board.
#[derive(Debug, Clone)]
pub struct VerifiedPackage {
    package: Package,
    info: PackageInfo,
    board: &'static Board,
}

impl VerifiedPackage {
    /// The app image, as it goes into the app slot.
    #[must_use]
    pub fn image(&self) -> &[u8] {
        self.package.image()
    }

    /// What the package says about itself, now checked.
    #[must_use]
    pub fn info(&self) -> &PackageInfo {
        &self.info
    }

    /// The board the package was checked for.
    #[must_use]
    pub fn board(&self) -> &'static Board {
        self.board
    }
}

/// Reads the app descriptor at the start of an image, if there is one.
pub(crate) fn app_descriptor(image: &[u8]) -> Option<AppDescriptor> {
    let desc = image.get(APP_DESC..APP_DESC + 112)?;
    if u32::from_le_bytes(desc[..4].try_into().ok()?) != APP_DESC_MAGIC {
        return None;
    }
    let text = |range: std::ops::Range<usize>| {
        let field = &desc[range];
        let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
        String::from_utf8_lossy(&field[..end]).into_owned()
    };
    Some(AppDescriptor {
        version: text(16..48),
        project: text(48..80),
        time: text(80..96),
        date: text(96..112),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::ESP32C3_4MB;
    use ed25519_dalek::SigningKey;
    use tgw2_proto::Frame;

    fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&[0x42; 32])
    }

    fn trusted() -> TrustedKey {
        TrustedKey(signing_key().verifying_key())
    }

    /// A small fake ESP32-C3 app image with an app descriptor.
    fn app_image(chip_id: u16) -> Vec<u8> {
        let mut image = vec![0u8; 256];
        image[0] = IMAGE_MAGIC;
        image[IMAGE_CHIP_ID..IMAGE_CHIP_ID + 2].copy_from_slice(&chip_id.to_le_bytes());
        image[APP_DESC..APP_DESC + 4].copy_from_slice(&APP_DESC_MAGIC.to_le_bytes());
        image[APP_DESC + 16..APP_DESC + 21].copy_from_slice(b"0.2.0");
        image[APP_DESC + 48..APP_DESC + 56].copy_from_slice(b"firmware");
        image[APP_DESC + 80..APP_DESC + 88].copy_from_slice(b"10:00:00");
        image[APP_DESC + 96..APP_DESC + 107].copy_from_slice(b"Dec 18 2026");
        image
    }

    /// Builds a package the way `tgw-ota-cli sign --out` does.
    fn package(key: &SigningKey, version: u32, hw_rev: u16, image: &[u8]) -> Vec<u8> {
        let offer = tgw_ota_core::sign_ota_offer(key, version, hw_rev, 256, 1, image);
        let frame = Frame::ota_offer(0, 1, 0, offer);
        let mut header = vec![0u8; frame.wire_len()];
        let len = frame.encode_to_slice(&mut header).unwrap();
        assert_eq!(len, OTA_OFFER_FRAME_LEN);
        [&MAGIC[..], &header[..len], image].concat()
    }

    fn verify(bytes: Vec<u8>) -> Result<VerifiedPackage, PackageError> {
        Package::parse(bytes)?.verify(&trusted(), &ESP32C3_4MB)
    }

    #[test]
    fn accepts_a_signed_package_and_reads_its_descriptor() {
        let image = app_image(5);
        let verified = verify(package(&signing_key(), 7, 1, &image)).unwrap();
        assert_eq!(verified.image(), &image[..]);
        let info = verified.info();
        assert_eq!(info.version_code, 7);
        assert_eq!(info.image_size, 256);
        assert!(info.requires_confirm);
        assert_eq!(
            info.sha256,
            hex::encode(&tgw2_proto::crypto::Sha256::digest(&image))
        );
        let app = info.app.as_ref().unwrap();
        assert_eq!(
            (app.project.as_str(), app.version.as_str()),
            ("firmware", "0.2.0")
        );
        assert_eq!(app.date, "Dec 18 2026");
    }

    #[test]
    fn refuses_another_signer() {
        let other = SigningKey::from_bytes(&[0x43; 32]);
        let err = verify(package(&other, 7, 1, &app_image(5))).unwrap_err();
        assert!(matches!(err, PackageError::BadSignature { .. }));
    }

    #[test]
    fn refuses_a_changed_image() {
        let mut bytes = package(&signing_key(), 7, 1, &app_image(5));
        *bytes.last_mut().unwrap() ^= 1;
        assert_eq!(verify(bytes).unwrap_err(), PackageError::DigestMismatch);
    }

    #[test]
    fn refuses_a_changed_offer() {
        let mut bytes = package(&signing_key(), 7, 1, &app_image(5));
        // Raise the version code and fix the frame CRC: only the signature catches it.
        bytes[MAGIC.len() + 23 + 3] = 8;
        let frame_end = IMAGE_START;
        let crc = tgw2_proto::crc16_ccitt(&bytes[MAGIC.len() + 2..frame_end - 2]);
        bytes[frame_end - 2..frame_end].copy_from_slice(&crc.to_be_bytes());
        assert_eq!(
            Package::parse(bytes.clone()).unwrap().info().version_code,
            8
        );
        assert!(matches!(
            verify(bytes).unwrap_err(),
            PackageError::BadSignature { .. }
        ));
    }

    #[test]
    fn refuses_other_hardware_and_chips() {
        let err = verify(package(&signing_key(), 7, 2, &app_image(5))).unwrap_err();
        assert_eq!(
            err,
            PackageError::HardwareMismatch {
                package: 2,
                board: 1
            }
        );
        let err = verify(package(&signing_key(), 7, 1, &app_image(9))).unwrap_err();
        assert!(matches!(
            err,
            PackageError::WrongChip {
                image: 9,
                expected: 5,
                ..
            }
        ));
        let mut not_app = app_image(5);
        not_app[0] = 0;
        let err = verify(package(&signing_key(), 7, 1, &not_app)).unwrap_err();
        assert_eq!(err, PackageError::NotAnAppImage);
    }

    #[test]
    fn refuses_an_image_larger_than_the_slot() {
        let slot = ESP32C3_4MB.layout().unwrap().app.size;
        let mut image = app_image(5);
        image.resize(slot as usize + 1, 0);
        let err = verify(package(&signing_key(), 7, 1, &image)).unwrap_err();
        assert_eq!(
            err,
            PackageError::TooLarge {
                size: slot as usize + 1,
                slot
            }
        );
    }

    #[test]
    fn refuses_bad_framing() {
        let good = package(&signing_key(), 7, 1, &app_image(5));
        let parse = |bytes: &[u8]| Package::parse(bytes.to_vec()).unwrap_err();
        assert_eq!(parse(b"TGWPKG02"), PackageError::NotAPackage);
        assert_eq!(parse(&good[..40]), PackageError::Truncated(40));
        assert!(matches!(
            parse(&good[..good.len() - 1]),
            PackageError::SizeMismatch {
                declared: 256,
                actual: 255
            }
        ));
        let mut damaged = good.clone();
        damaged[MAGIC.len() + 30] ^= 0xFF;
        assert!(matches!(parse(&damaged), PackageError::Offer(_)));
    }

    #[test]
    fn reads_keys_as_keygen_prints_them() {
        let hex = trusted().to_hex();
        assert_eq!(TrustedKey::from_hex(&hex).unwrap(), trusted());
        let line = format!("verifying_key_hex={}\n", hex.to_uppercase());
        assert_eq!(TrustedKey::from_hex(&line).unwrap(), trusted());
        assert_eq!(trusted().short_id(), &hex[..16]);
        assert!(matches!(
            TrustedKey::from_hex("abcd"),
            Err(TrustedKeyError::Hex(_))
        ));
    }
}
