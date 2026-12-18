//! Writing to a node over USB, through espflash used as a library.
//!
//! A [`Session`] holds one connection to the chip's ROM loader (with espflash's RAM stub). Over it
//! the tool reads what the node holds, then does at most one job: flash a full image
//! (bootloader, partition table, app, and optionally the config record), write only the config
//! record, or erase it. Every write is checked with the stub's MD5 afterwards.
//!
//! espflash resets the chip at the end of every write, so a job takes the session by value and
//! leaves the node running its app. A session that only read ends with [`Session::finish`].

use std::borrow::Cow;
use std::time::Duration;

use espflash::command::{Command, CommandType};
use espflash::connection::{Connection, ResetAfterOperation, ResetBeforeOperation};
use espflash::flasher::Flasher;
use espflash::image_format::Segment;
use espflash::target::{Chip, ProgressCallbacks};
use md5::{Digest, Md5};
use serde::Serialize;
use serialport::{FlowControl, UsbPortInfo};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::apps::{self, Installed};
use crate::board::{Board, Layout, LayoutError, Partition, SECTOR};
use crate::config::{self, ConfigRecord, RECORD_LEN, RecordState};
use crate::package::VerifiedPackage;
use crate::ports::{self, USB_SERIAL_JTAG_PID};

/// The ROM loader's speed. The C3's USB-Serial-JTAG ignores it.
const BAUD: u32 = 115_200;

/// Why a job on the node failed.
#[derive(Debug, Error)]
pub enum FlashError {
    /// The port did not open.
    #[error("could not open {port}: {error}")]
    Open {
        /// Port name.
        port: String,
        /// Why.
        error: String,
    },
    /// The chip's ROM loader did not answer.
    #[error(
        "no answer from the chip on {port} ({error}). If the board has a BOOT button, hold it \
         while plugging the board in, then try again."
    )]
    Connect {
        /// Port name.
        port: String,
        /// espflash's message.
        error: String,
    },
    /// Another chip is connected.
    #[error("{board} needs an {expected}, but the connected chip is an {found}")]
    WrongChip {
        /// Board name.
        board: &'static str,
        /// Chip the board needs.
        expected: Chip,
        /// Chip found.
        found: Chip,
    },
    /// The chip's flash is too small for the layout.
    #[error("the chip has {found} bytes of flash; {board} needs {needed}")]
    FlashTooSmall {
        /// Board name.
        board: &'static str,
        /// Flash found, bytes.
        found: u32,
        /// Bytes needed.
        needed: u32,
    },
    /// Secure download mode is on: flash can't be read or verified.
    #[error("the chip is in secure download mode, which this tool does not support")]
    SecureDownloadMode,
    /// The package was checked for another board.
    #[error("the package was checked for {package}, not for {board}")]
    BoardMismatch {
        /// Board the package was checked for.
        package: &'static str,
        /// Board of this session.
        board: &'static str,
    },
    /// The board has no usable layout.
    #[error(transparent)]
    Layout(#[from] LayoutError),
    /// espflash failed mid-job.
    #[error("{0}")]
    Espflash(String),
}

impl From<espflash::Error> for FlashError {
    fn from(e: espflash::Error) -> Self {
        Self::Espflash(e.to_string())
    }
}

/// The chip and flash a session is connected to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceSummary {
    /// Port name.
    pub port: String,
    /// Chip, such as `esp32c3`.
    pub chip: String,
    /// Chip revision, `major.minor`.
    pub revision: Option<String>,
    /// Factory MAC address.
    pub mac: Option<String>,
    /// Flash size, bytes.
    pub flash_size: u32,
    /// Chip features reported by the ROM.
    pub features: Vec<String>,
    /// Connected through the chip's own USB-Serial-JTAG.
    pub usb_serial_jtag: bool,
}

/// A region the tool writes, named for progress reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// Second-stage bootloader.
    Bootloader,
    /// Partition table.
    PartitionTable,
    /// App image in `ota_0`.
    App,
    /// Config record in `tgwcfg`.
    Config,
    /// `otadata`, erased so the bootloader starts `ota_0`.
    OtaData,
}

/// A partition, and what a full flash job writes to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MapEntry {
    /// The partition.
    #[serde(flatten)]
    pub partition: Partition,
    /// The part of a job that touches it; `None` when every job leaves it alone.
    pub part: Option<Part>,
    /// Bytes a job writes to it. `None` for the app, whose size depends on the package, and for
    /// what is not written.
    pub writes: Option<usize>,
}

/// The board's flash, with the parts of a full flash job marked on it.
pub fn flash_map(board: &Board) -> Result<Vec<MapEntry>, LayoutError> {
    let layout = board.layout()?;
    let jobs = [
        (
            board.bootloader_offset,
            Part::Bootloader,
            Some(board.bootloader.len()),
        ),
        (
            board.partition_table_offset,
            Part::PartitionTable,
            Some(board.partition_table.len()),
        ),
        (layout.otadata.offset, Part::OtaData, None),
        (layout.app.offset, Part::App, None),
        (layout.config.offset, Part::Config, Some(RECORD_LEN)),
    ];
    Ok(board
        .partitions()?
        .into_iter()
        .map(|partition| {
            let job = jobs.iter().find(|(at, ..)| *at == partition.region.offset);
            MapEntry {
                part: job.map(|&(_, part, _)| part),
                writes: job.and_then(|&(_, _, writes)| writes),
                partition,
            }
        })
        .collect())
}

/// Progress of a job, for a progress bar or a log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum FlashEvent {
    /// The writes are about to start.
    Planned {
        /// Bytes all of them will write.
        total: usize,
    },
    /// Writing a part.
    Writing {
        /// The part.
        part: Part,
        /// Bytes written so far, counted in whole chunks.
        done: usize,
        /// Bytes to write.
        total: usize,
    },
    /// Checking a written part against its MD5.
    Verifying {
        /// The part.
        part: Part,
    },
    /// A part is written and checked.
    Written {
        /// The part.
        part: Part,
        /// Its flash offset.
        offset: u32,
        /// Its size, bytes.
        size: usize,
        /// The flash already held it, so it was skipped.
        skipped: bool,
    },
    /// Erasing a part.
    Erasing {
        /// The part.
        part: Part,
    },
    /// Resetting the chip into its app.
    Resetting,
}

/// The part being written: where, what, how many bytes, and in how many chunks.
#[derive(Debug, Clone, Copy)]
struct Current {
    addr: u32,
    part: Part,
    size: usize,
    chunks: usize,
}

/// Turns espflash's progress callbacks, which count chunks, into [`FlashEvent`]s in bytes.
struct Reporter<'a> {
    parts: Vec<(u32, Part, usize)>,
    current: Option<Current>,
    on_event: &'a mut dyn FnMut(FlashEvent),
}

impl Reporter<'_> {
    fn writing(&mut self, chunks_done: usize) {
        if let Some(c) = self.current {
            let done = (c.size * chunks_done.min(c.chunks))
                .checked_div(c.chunks)
                .unwrap_or(0);
            (self.on_event)(FlashEvent::Writing {
                part: c.part,
                done,
                total: c.size,
            });
        }
    }
}

impl ProgressCallbacks for Reporter<'_> {
    fn init(&mut self, addr: u32, chunks: usize) {
        self.current = self
            .parts
            .iter()
            .find(|(a, ..)| *a == addr)
            .map(|&(addr, part, size)| Current {
                addr,
                part,
                size,
                chunks,
            });
        self.writing(0);
    }

    fn update(&mut self, chunks_done: usize) {
        self.writing(chunks_done);
    }

    fn verifying(&mut self) {
        if let Some(c) = self.current {
            (self.on_event)(FlashEvent::Verifying { part: c.part });
        }
    }

    fn finish(&mut self, skipped: bool) {
        if let Some(Current {
            addr: offset,
            part,
            size,
            ..
        }) = self.current.take()
        {
            (self.on_event)(FlashEvent::Written {
                part,
                offset,
                size,
                skipped,
            });
        }
    }
}

/// The espflash chip for a board.
fn chip_of(board: &Board) -> Option<Chip> {
    match board.chip_id {
        5 => Some(Chip::Esp32c3),
        _ => None,
    }
}

/// A segment padded to a multiple of 4 bytes, as the loader needs.
fn segment(addr: u32, data: &[u8]) -> Segment<'_> {
    let mut data = Cow::Borrowed(data);
    while data.len() % 4 != 0 {
        data.to_mut().push(0xFF);
    }
    Segment { addr, data }
}

/// An open connection to a node's ROM loader.
pub struct Session {
    flasher: Flasher,
    board: &'static Board,
    chip: Chip,
    layout: Layout,
    device: DeviceSummary,
}

impl Session {
    /// Connects to the chip on `port`, which must suit `board`.
    pub fn connect(port: &str, board: &'static Board) -> Result<Self, FlashError> {
        let layout = board.layout()?;
        let chip = chip_of(board).ok_or_else(|| {
            FlashError::Espflash(format!("no espflash chip for chip ID {}", board.chip_id))
        })?;
        let usb = ports::usb_info(port).unwrap_or(UsbPortInfo {
            vid: 0,
            pid: 0,
            serial_number: None,
            manufacturer: None,
            product: None,
        });
        let usb_serial_jtag = usb.pid == USB_SERIAL_JTAG_PID;
        // The C3's USB-Serial-JTAG can come back from a line-driven reset in download mode,
        // so reset it with the RTC watchdog, which leaves the boot pin alone.
        let after = if usb_serial_jtag && chip == Chip::Esp32c3 {
            ResetAfterOperation::WatchdogReset
        } else {
            ResetAfterOperation::HardReset
        };
        let serial = serialport::new(port, BAUD)
            .flow_control(FlowControl::None)
            .open_native()
            .map_err(|e| FlashError::Open {
                port: port.to_owned(),
                error: e.to_string(),
            })?;
        let connection =
            Connection::new(serial, usb, after, ResetBeforeOperation::DefaultReset, BAUD);
        let mut flasher = Flasher::connect(connection, true, true, false, Some(chip), None)
            .map_err(|e| FlashError::Connect {
                port: port.to_owned(),
                error: e.to_string(),
            })?;
        if flasher.secure_download_mode() {
            return Err(FlashError::SecureDownloadMode);
        }
        let info = flasher.device_info()?;
        if info.chip != chip {
            return Err(FlashError::WrongChip {
                board: board.name,
                expected: chip,
                found: info.chip,
            });
        }
        if info.flash_size.size() < board.flash_size {
            return Err(FlashError::FlashTooSmall {
                board: board.name,
                found: info.flash_size.size(),
                needed: board.flash_size,
            });
        }
        let device = DeviceSummary {
            port: port.to_owned(),
            chip: info.chip.to_string(),
            revision: info
                .revision
                .map(|(major, minor)| format!("{major}.{minor}")),
            mac: info.mac_address,
            flash_size: info.flash_size.size(),
            features: info.features,
            usb_serial_jtag,
        };
        Ok(Self {
            flasher,
            board,
            chip,
            layout,
            device,
        })
    }

    /// The connected chip.
    #[must_use]
    pub fn device(&self) -> &DeviceSummary {
        &self.device
    }

    /// The layout this session writes.
    #[must_use]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Writes and checks `parts`. espflash then resets the chip, which ends the session.
    fn write(
        mut self,
        parts: &[(Part, u32, &[u8])],
        on_event: &mut dyn FnMut(FlashEvent),
    ) -> Result<(), FlashError> {
        let segments: Vec<Segment<'_>> = parts
            .iter()
            .map(|&(_, addr, data)| segment(addr, data))
            .collect();
        on_event(FlashEvent::Planned {
            total: segments.iter().map(|s| s.data.len()).sum(),
        });
        let mut reporter = Reporter {
            parts: parts
                .iter()
                .zip(&segments)
                .map(|(&(part, addr, _), seg)| (addr, part, seg.data.len()))
                .collect(),
            current: None,
            on_event,
        };
        self.flasher.write_bins_to_flash(&segments, &mut reporter)?;
        on_event(FlashEvent::Resetting);
        // Let the port close before anyone opens it again.
        drop(self);
        std::thread::sleep(Duration::from_millis(100));
        Ok(())
    }

    fn erase(
        &mut self,
        part: Part,
        offset: u32,
        size: u32,
        on_event: &mut dyn FnMut(FlashEvent),
    ) -> Result<(), FlashError> {
        on_event(FlashEvent::Erasing { part });
        self.flasher.erase_region(offset, size)?;
        Ok(())
    }

    /// Erases `otadata`, so the bootloader starts `ota_0`, then writes a full image: bootloader,
    /// partition table, the package's app into `ota_0`, and `record` into `tgwcfg` if given.
    ///
    /// Without a record the node keeps the config it has.
    pub fn flash_firmware(
        mut self,
        package: &VerifiedPackage,
        record: Option<&ConfigRecord>,
        on_event: &mut dyn FnMut(FlashEvent),
    ) -> Result<(), FlashError> {
        if !std::ptr::eq(package.board(), self.board) {
            return Err(FlashError::BoardMismatch {
                package: package.board().name,
                board: self.board.name,
            });
        }
        let board = self.board;
        let layout = self.layout;
        let mut parts = vec![
            (Part::Bootloader, board.bootloader_offset, board.bootloader),
            (
                Part::PartitionTable,
                board.partition_table_offset,
                board.partition_table,
            ),
            (Part::App, layout.app.offset, package.image()),
        ];
        if let Some(record) = record {
            parts.push((Part::Config, layout.config.offset, record.as_bytes()));
        }
        self.erase(
            Part::OtaData,
            layout.otadata.offset,
            layout.otadata.size,
            on_event,
        )?;
        self.write(&parts, on_event)
    }

    /// Writes only the config record. The node reads it as it boots, right after.
    pub fn write_config(
        self,
        record: &ConfigRecord,
        on_event: &mut dyn FnMut(FlashEvent),
    ) -> Result<(), FlashError> {
        let offset = self.layout.config.offset;
        self.write(&[(Part::Config, offset, record.as_bytes())], on_event)
    }

    /// Erases the config record and resets the node, which falls back to its build-time
    /// settings.
    pub fn erase_config(mut self, on_event: &mut dyn FnMut(FlashEvent)) -> Result<(), FlashError> {
        let config = self.layout.config;
        self.erase(Part::Config, config.offset, config.size, on_event)?;
        self.finish(on_event)
    }

    /// Reads the config record back, without the password or the key.
    pub fn read_config(&mut self) -> Result<RecordState, FlashError> {
        let bytes = self.read(self.layout.config.offset, RECORD_LEN)?;
        Ok(config::inspect(&bytes))
    }

    /// Reads which app each OTA slot holds, which slot starts, and the bootloader's flash mode.
    pub fn read_apps(&mut self) -> Result<Installed, FlashError> {
        let Layout {
            otadata,
            app,
            other_app,
            ..
        } = self.layout;
        let boot = self.read(self.board.bootloader_offset, 4)?;
        let first = self.read(otadata.offset, apps::OTA_ENTRY_LEN)?;
        let second = self.read(otadata.offset + SECTOR, apps::OTA_ENTRY_LEN)?;
        let starts = apps::starting_slot([&first, &second]);
        let mut read = |offset, len| self.read(offset, len).map(|bytes| bytes.to_vec());
        Ok(Installed {
            bootloader: apps::flash_mode(&boot),
            slots: [
                apps::read_slot("ota_0", app, starts == 0, &mut read)?,
                apps::read_slot("ota_1", other_app, starts == 1, &mut read)?,
            ],
        })
    }

    /// Reads flash into memory with the stub's read command, checking its MD5. Unlike espflash's
    /// own read functions it does not go through a file, since the config record holds secrets.
    fn read(&mut self, offset: u32, len: usize) -> Result<Zeroizing<Vec<u8>>, FlashError> {
        const BLOCK: u32 = 0x1000;
        let size = u32::try_from(len).map_err(|_| FlashError::Espflash("read too long".into()))?;
        let connection = self.flasher.connection();
        connection.with_timeout(CommandType::ReadFlash.timeout(), |c| {
            c.command(Command::ReadFlash {
                offset,
                size,
                block_size: BLOCK,
                max_in_flight: 64,
            })
        })?;
        let mut data = Zeroizing::new(Vec::with_capacity(len));
        while data.len() < len {
            let chunk: Vec<u8> = Self::response(connection)?;
            data.extend_from_slice(&chunk);
            if data.len() < len && chunk.len() < BLOCK as usize {
                return Err(FlashError::Espflash("short read from flash".into()));
            }
            connection.write_raw(u32::try_from(data.len()).unwrap_or(u32::MAX))?;
        }
        let digest: Vec<u8> = Self::response(connection)?;
        if data.len() != len || digest[..] != Md5::digest(&data[..])[..] {
            return Err(FlashError::Espflash(
                "the data read from flash does not match its MD5".into(),
            ));
        }
        Ok(data)
    }

    fn response(connection: &mut Connection) -> Result<Vec<u8>, FlashError> {
        let response = connection
            .read_flash_response()?
            .ok_or_else(|| FlashError::Espflash("no answer to a flash read".into()))?;
        response.value.try_into().map_err(FlashError::from)
    }

    /// Ends a session that did no write: resets the chip into its app and closes the port.
    pub fn finish(self, on_event: &mut dyn FnMut(FlashEvent)) -> Result<(), FlashError> {
        on_event(FlashEvent::Resetting);
        let mut connection = self.flasher.into_connection();
        connection.reset_after(true, self.chip)?;
        // Let the port close before anyone opens it again.
        std::thread::sleep(Duration::from_millis(100));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::ESP32C3_4MB;

    #[test]
    fn pads_segments_to_words() {
        assert_eq!(segment(0, &[1, 2, 3]).data.as_ref(), &[1, 2, 3, 0xFF]);
        assert!(matches!(segment(0, &[1, 2, 3, 4]).data, Cow::Borrowed(_)));
    }

    #[test]
    fn knows_the_chip_of_every_board() {
        for board in crate::board::BOARDS {
            assert!(chip_of(board).is_some(), "{}", board.id);
        }
        assert_eq!(chip_of(&ESP32C3_4MB), Some(Chip::Esp32c3));
    }

    #[test]
    fn the_map_marks_what_a_job_touches() {
        let map = flash_map(&ESP32C3_4MB).unwrap();
        let marked: Vec<_> = map
            .iter()
            .filter_map(|e| Some((e.partition.name.as_str(), e.part?, e.writes)))
            .collect();
        assert_eq!(
            marked,
            [
                ("bootloader", Part::Bootloader, Some(20_560)),
                ("partition table", Part::PartitionTable, Some(256)),
                ("otadata", Part::OtaData, None),
                ("ota_0", Part::App, None),
                ("tgwcfg", Part::Config, Some(RECORD_LEN)),
            ]
        );
        let json = serde_json::to_value(&map[0]).unwrap();
        assert_eq!(json["name"], "bootloader");
        assert_eq!(json["offset"], 0);
        assert_eq!(json["part"], "bootloader");
    }

    #[test]
    fn reports_progress_per_part() {
        let mut events = Vec::new();
        let mut on_event = |e: FlashEvent| events.push(e);
        let mut reporter = Reporter {
            parts: vec![(0x0, Part::Bootloader, 8), (0x1_0000, Part::App, 16)],
            current: None,
            on_event: &mut on_event,
        };
        reporter.init(0x1_0000, 4);
        reporter.update(2);
        reporter.update(5);
        reporter.verifying();
        reporter.finish(false);
        reporter.init(0x9999, 4);
        reporter.update(4);
        assert_eq!(
            events,
            [
                FlashEvent::Writing {
                    part: Part::App,
                    done: 0,
                    total: 16
                },
                FlashEvent::Writing {
                    part: Part::App,
                    done: 8,
                    total: 16
                },
                FlashEvent::Writing {
                    part: Part::App,
                    done: 16,
                    total: 16
                },
                FlashEvent::Verifying { part: Part::App },
                FlashEvent::Written {
                    part: Part::App,
                    offset: 0x1_0000,
                    size: 16,
                    skipped: false
                },
            ]
        );
    }
}
