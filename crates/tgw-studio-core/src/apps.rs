//! What a node's flash holds: the bootloader's flash settings, the app in each OTA slot, and
//! which of the two the bootloader starts.

use serde::Serialize;

use crate::board::Region;
use crate::package::{self, AppDescriptor, IMAGE_MAGIC};

/// Bytes of one `otadata` entry (`esp_ota_select_entry_t`). There are two, a sector apart.
pub(crate) const OTA_ENTRY_LEN: usize = 32;
/// Start of an image that holds its header, first segment header and app descriptor.
pub(crate) const IMAGE_HEAD_LEN: usize = 144;

const IMAGE_HEADER_LEN: u32 = 24;
const SEGMENT_HEADER_LEN: u32 = 8;
/// The most segments the bootloader accepts (`ESP_IMAGE_MAX_SEGMENTS`).
const MAX_SEGMENTS: u8 = 16;

/// How the bootloader drives the flash chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FlashMode {
    /// SPI mode, such as `DIO`.
    pub spi: &'static str,
    /// SPI clock, MHz.
    pub mhz: u8,
}

/// An OTA slot and the app in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Slot {
    /// Partition name, `ota_0` or `ota_1`.
    pub name: &'static str,
    /// Slot size, bytes.
    pub size: u32,
    /// The bootloader starts this slot.
    pub starts: bool,
    /// Bytes the image takes; `None` when the slot holds no app image.
    pub used: Option<u32>,
    /// The app descriptor, when the image has one.
    pub app: Option<AppDescriptor>,
}

/// What a node's flash holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Installed {
    /// The bootloader's flash settings; `None` when there is no bootloader.
    pub bootloader: Option<FlashMode>,
    /// `ota_0` and `ota_1`.
    pub slots: [Slot; 2],
}

/// Reads the flash settings out of a bootloader image header on an ESP32-C3.
pub(crate) fn flash_mode(head: &[u8]) -> Option<FlashMode> {
    let &[IMAGE_MAGIC, _, mode, size_and_speed, ..] = head else {
        return None;
    };
    let spi = match mode {
        0 => "QIO",
        1 => "QOUT",
        2 => "DIO",
        3 => "DOUT",
        _ => return None,
    };
    let mhz = match size_and_speed & 0x0F {
        0x0 => 40,
        0x1 => 26,
        0x2 => 20,
        0xF => 80,
        _ => return None,
    };
    Some(FlashMode { spi, mhz })
}

/// Which slot the bootloader starts, from the two `otadata` entries: the valid entry with the
/// highest sequence number wins, and `ota_0` starts when neither is valid.
pub(crate) fn starting_slot(entries: [&[u8]; 2]) -> usize {
    let newest = entries.into_iter().filter_map(sequence).max();
    newest.map_or(0, |seq| usize::from((seq - 1) % 2 == 1))
}

/// The sequence number of an `otadata` entry the bootloader would accept.
fn sequence(entry: &[u8]) -> Option<u32> {
    const INVALID: u32 = 3;
    const ABORTED: u32 = 4;
    let word = |at: usize| {
        let bytes = entry.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let (seq, state, crc) = (word(0)?, word(24)?, word(28)?);
    let accepted = seq != 0
        && seq != u32::MAX
        && state != INVALID
        && state != ABORTED
        && crc == sequence_crc(seq);
    accepted.then_some(seq)
}

/// The CRC-32 an `otadata` entry keeps of its sequence number: the usual polynomial, but started
/// from 0, as `esp_rom_crc32_le(UINT32_MAX, ...)` does.
fn sequence_crc(seq: u32) -> u32 {
    let mut crc = 0u32;
    for byte in seq.to_le_bytes() {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Reads one slot with `read(offset, len)`.
pub(crate) fn read_slot<E>(
    name: &'static str,
    region: Region,
    starts: bool,
    mut read: impl FnMut(u32, usize) -> Result<Vec<u8>, E>,
) -> Result<Slot, E> {
    let head = read(region.offset, IMAGE_HEAD_LEN)?;
    let used = image_len(&head, region.size, |at| {
        read(region.offset + at, SEGMENT_HEADER_LEN as usize)
    })?;
    Ok(Slot {
        name,
        size: region.size,
        starts,
        used,
        app: used.and_then(|_| package::app_descriptor(&head)),
    })
}

/// The length of the image that starts with `head`, by walking its segment headers. `None` when
/// it is not an app image or does not fit in `limit` bytes.
fn image_len<E>(
    head: &[u8],
    limit: u32,
    mut segment_header: impl FnMut(u32) -> Result<Vec<u8>, E>,
) -> Result<Option<u32>, E> {
    let (Some(&IMAGE_MAGIC), Some(&segments), Some(&hashed)) =
        (head.first(), head.get(1), head.get(23))
    else {
        return Ok(None);
    };
    if segments == 0 || segments > MAX_SEGMENTS {
        return Ok(None);
    }
    let mut end = IMAGE_HEADER_LEN;
    for _ in 0..segments {
        if end + SEGMENT_HEADER_LEN > limit {
            return Ok(None);
        }
        let header = segment_header(end)?;
        let Some(len) = header
            .get(4..8)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
        else {
            return Ok(None);
        };
        end = match end
            .checked_add(SEGMENT_HEADER_LEN)
            .and_then(|e| e.checked_add(len))
        {
            Some(end) if end <= limit => end,
            _ => return Ok(None),
        };
    }
    // A checksum byte closes the last 16-byte block, then an optional SHA-256.
    end = (end + 1).next_multiple_of(16);
    if hashed == 1 {
        end += 32;
    }
    Ok((end <= limit).then_some(end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::ESP32C3_4MB;
    use std::convert::Infallible;

    fn entry(seq: u32, state: u32) -> Vec<u8> {
        let mut e = vec![0xFF; OTA_ENTRY_LEN];
        e[..4].copy_from_slice(&seq.to_le_bytes());
        e[24..28].copy_from_slice(&state.to_le_bytes());
        e[28..].copy_from_slice(&sequence_crc(seq).to_le_bytes());
        e
    }

    const UNDEFINED: u32 = u32::MAX;
    const VALID: u32 = 2;

    #[test]
    fn otadata_crc_matches_esp_idf() {
        // From the otadata ESP-IDF's own tools write for the first two sequence numbers.
        assert_eq!(sequence_crc(1), 0x4743_989A);
        assert_eq!(sequence_crc(2), 0x55F6_3774);
    }

    #[test]
    fn the_newest_valid_entry_picks_the_slot() {
        let blank = vec![0xFF; OTA_ENTRY_LEN];
        assert_eq!(starting_slot([&blank, &blank]), 0);
        assert_eq!(starting_slot([&entry(1, UNDEFINED), &blank]), 0);
        assert_eq!(starting_slot([&entry(1, VALID), &entry(2, VALID)]), 1);
        assert_eq!(starting_slot([&entry(3, VALID), &entry(2, VALID)]), 0);
        // A rolled-back update: the newer entry is marked aborted.
        assert_eq!(starting_slot([&entry(1, VALID), &entry(2, 4)]), 0);
        let mut damaged = entry(2, VALID);
        damaged[28] ^= 1;
        assert_eq!(starting_slot([&entry(1, VALID), &damaged]), 0);
        assert_eq!(starting_slot([&[], &[]]), 0);
    }

    #[test]
    fn measures_an_image_by_its_segments() {
        // The bundled bootloader is an ESP image too, with a known length.
        let image = ESP32C3_4MB.bootloader;
        let read = |at: u32, len: usize| {
            let at = at as usize;
            Ok::<_, Infallible>(image[at..at + len].to_vec())
        };
        let region = Region {
            offset: 0,
            size: 0x8000,
        };
        let slot = read_slot("ota_0", region, true, read).unwrap();
        assert_eq!(slot.used, Some(u32::try_from(image.len()).unwrap()));
        assert_eq!(slot.app, None, "a bootloader has no app descriptor");
        // In a region too small for it, it is not a usable image.
        let region = Region {
            offset: 0,
            size: 0x2000,
        };
        assert_eq!(read_slot("ota_0", region, true, read).unwrap().used, None);
    }

    #[test]
    fn an_erased_slot_is_empty() {
        let region = Region {
            offset: 0x1F_0000,
            size: 0x1E_0000,
        };
        let slot = read_slot("ota_1", region, false, |_, len| {
            Ok::<_, Infallible>(vec![0xFF; len])
        })
        .unwrap();
        assert_eq!((slot.used, slot.app), (None, None));
    }

    #[test]
    fn reads_the_bootloader_flash_mode() {
        let mode = flash_mode(ESP32C3_4MB.bootloader).unwrap();
        assert_eq!((mode.spi, mode.mhz), ("DIO", 40));
        assert_eq!(flash_mode(&[0xFF; 4]), None);
        assert_eq!(flash_mode(&[]), None);
    }
}
