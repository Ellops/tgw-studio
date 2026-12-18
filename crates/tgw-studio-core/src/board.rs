//! The boards the tool can flash, and the boot files it writes in front of the app.
//!
//! A firmware package carries only the app image, which is all an OTA update needs. A board
//! flashed over USB also needs the second-stage bootloader and the partition table; they come
//! from here, so they never travel in a package. See `assets/esp32c3-4mb/README.md`.

use esp_idf_part::PartitionTable;
use thiserror::Error;

/// Bytes in one flash sector, the smallest region the chip erases.
pub const SECTOR: u32 = 0x1000;

/// A board the tool knows how to flash.
#[derive(Debug, PartialEq, Eq)]
pub struct Board {
    /// Short name used on the command line and in settings.
    pub id: &'static str,
    /// Name for people.
    pub name: &'static str,
    /// Chip ID in an ESP app image header (`esp_chip_id_t`).
    pub chip_id: u16,
    /// Smallest flash size the layout fits in, bytes.
    pub flash_size: u32,
    /// Hardware revision the firmware reports in OTA offers (`OTA_HW_REV`).
    pub hw_rev: u16,
    /// Second-stage bootloader, written at [`Board::bootloader_offset`].
    pub bootloader: &'static [u8],
    /// Flash offset of the bootloader.
    pub bootloader_offset: u32,
    /// Binary partition table, written at [`Board::partition_table_offset`].
    pub partition_table: &'static [u8],
    /// Flash offset of the partition table.
    pub partition_table_offset: u32,
}

/// An ESP32-C3 with 4 MB of flash, such as the C3 `SuperMini`, laid out for A/B OTA.
pub const ESP32C3_4MB: Board = Board {
    id: "esp32c3-4mb",
    name: "ESP32-C3, 4 MB flash",
    chip_id: 5,
    flash_size: 4 * 1024 * 1024,
    hw_rev: 1,
    bootloader: include_bytes!("../assets/esp32c3-4mb/bootloader.bin"),
    bootloader_offset: 0x0,
    partition_table: include_bytes!("../assets/esp32c3-4mb/partition-table.bin"),
    partition_table_offset: 0x8000,
};

/// Every supported board.
pub const BOARDS: &[&Board] = &[&ESP32C3_4MB];

/// Looks a board up by [`Board::id`].
#[must_use]
pub fn find(id: &str) -> Option<&'static Board> {
    BOARDS.iter().copied().find(|board| board.id == id)
}

/// A region of flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Region {
    /// Start, bytes from the beginning of flash.
    pub offset: u32,
    /// Length, bytes.
    pub size: u32,
}

/// Where the tool writes on a board, read from the board's own partition table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Layout {
    /// `otadata`: erased on a USB flash, so the bootloader starts `ota_0`.
    pub otadata: Region,
    /// `ota_0`: the app slot a USB flash writes.
    pub app: Region,
    /// `ota_1`: the other app slot, which a USB flash leaves alone.
    pub other_app: Region,
    /// `tgwcfg`: the node config record.
    pub config: Region,
}

/// A named region of flash, for drawing a board's layout.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Partition {
    /// Name in the partition table, or `bootloader` and `partition table` for what precedes it.
    pub name: String,
    /// Where it is.
    #[serde(flatten)]
    pub region: Region,
}

/// The partition table lacks a partition the tool needs.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum LayoutError {
    /// The table does not parse.
    #[error("the partition table does not parse: {0}")]
    Table(String),
    /// A partition is missing.
    #[error("the partition table has no `{0}` partition")]
    Missing(&'static str),
}

impl Board {
    fn table(&self) -> Result<PartitionTable, LayoutError> {
        // On flash the table is followed by erased bytes, which the parser looks for.
        let mut sector = self.partition_table.to_vec();
        sector.resize(SECTOR as usize, 0xFF);
        PartitionTable::try_from_bytes(sector).map_err(|e| LayoutError::Table(e.to_string()))
    }

    /// Everything on the board's flash in address order: the bootloader, the partition table and
    /// the partitions it lists.
    pub fn partitions(&self) -> Result<Vec<Partition>, LayoutError> {
        let before = [
            (
                "bootloader",
                self.bootloader_offset,
                self.partition_table_offset - self.bootloader_offset,
            ),
            ("partition table", self.partition_table_offset, SECTOR),
        ];
        let mut all: Vec<Partition> = before
            .into_iter()
            .map(|(name, offset, size)| Partition {
                name: name.to_owned(),
                region: Region { offset, size },
            })
            .collect();
        all.extend(self.table()?.partitions().iter().map(|p| Partition {
            name: p.name(),
            region: Region {
                offset: p.offset(),
                size: p.size(),
            },
        }));
        all.sort_by_key(|p| p.region.offset);
        Ok(all)
    }

    /// Reads the partitions the tool writes from [`Board::partition_table`].
    pub fn layout(&self) -> Result<Layout, LayoutError> {
        let table = self.table()?;
        let region = |name: &'static str| {
            table
                .find(name)
                .map(|p| Region {
                    offset: p.offset(),
                    size: p.size(),
                })
                .ok_or(LayoutError::Missing(name))
        };
        Ok(Layout {
            otadata: region("otadata")?,
            app: region("ota_0")?,
            other_app: region("ota_1")?,
            config: region("tgwcfg")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tgw2_proto::crypto::Sha256;

    const fn region(offset: u32, size: u32) -> Region {
        Region { offset, size }
    }

    #[test]
    fn layout_matches_the_firmware() {
        let layout = ESP32C3_4MB.layout().unwrap();
        assert_eq!(layout.otadata, region(0xD000, 0x2000));
        assert_eq!(layout.app, region(0x1_0000, 0x1E_0000));
        assert_eq!(layout.other_app, region(0x1F_0000, 0x1E_0000));
        assert_eq!(layout.config, region(0x3D_1000, SECTOR));
    }

    #[test]
    fn partitions_cover_the_flash_in_order() {
        let all = ESP32C3_4MB.partitions().unwrap();
        let names: Vec<_> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "bootloader",
                "partition table",
                "nvs",
                "otadata",
                "phy_init",
                "ota_0",
                "ota_1",
                "tgwstate",
                "tgwcfg"
            ]
        );
        let mut end = 0;
        for p in &all {
            assert_eq!(
                p.region.offset, end,
                "{} starts where the last ends",
                p.name
            );
            end += p.region.size;
        }
        assert!(end <= ESP32C3_4MB.flash_size);
    }

    #[test]
    fn embedded_table_is_the_compiled_csv() {
        let csv = include_str!("../assets/esp32c3-4mb/partitions.csv");
        let bin = PartitionTable::try_from_str(csv).unwrap().to_bin().unwrap();
        let table = ESP32C3_4MB.partition_table;
        assert_eq!(&bin[..table.len()], table);
        assert!(bin[table.len()..].iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn bootloader_is_a_complete_esp32c3_image() {
        let boot = ESP32C3_4MB.bootloader;
        assert_eq!(boot[0], 0xE9, "image magic");
        assert_eq!(
            u16::from_le_bytes([boot[12], boot[13]]),
            ESP32C3_4MB.chip_id
        );
        // Header, segments, checksum padded to 16 bytes, then a SHA-256 of all of it.
        let mut end = 24;
        for _ in 0..boot[1] {
            let len = u32::from_le_bytes(boot[end + 4..end + 8].try_into().unwrap());
            end += 8 + len as usize;
        }
        end = (end + 1).next_multiple_of(16);
        assert_eq!(boot.len(), end + 32);
        assert_eq!(Sha256::digest(&boot[..end]), boot[end..]);
    }

    #[test]
    fn everything_fits_before_the_first_partition() {
        let b = &ESP32C3_4MB;
        let boot_end = b.bootloader_offset as usize + b.bootloader.len();
        assert!(boot_end <= b.partition_table_offset as usize);
        assert!(b.partition_table.len() <= SECTOR as usize);
        assert_eq!(find("esp32c3-4mb"), Some(&ESP32C3_4MB));
        assert_eq!(find("esp32s3"), None);
    }
}
