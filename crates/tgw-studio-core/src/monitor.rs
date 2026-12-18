//! The serial monitor: log lines and `TGW:TEL` reports from a running node.
//!
//! The node prints one report every 200 ms (see `tgw-sensors/src/report.rs` in
//! `telemetry-node-esp32`):
//!
//! ```text
//! TGW:TEL {"v":1,"uid":"0x32000001","n":42,"up_ms":8400,"imu":"MPU-6500","vib_peak_g":0.0123,...}
//! ```
//!
//! Other lines are its log. A reading the node lacks is `null`, and keys this version does not
//! know are ignored, as the format asks of readers.

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle, sleep};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serialport::SerialPort;
use thiserror::Error;

use crate::ports::{self, USB_SERIAL_JTAG_PID};

/// Starts every report line.
pub const TEL_PREFIX: &str = "TGW:TEL ";
/// The node's console speed. The C3's USB-Serial-JTAG ignores it.
pub const DEFAULT_BAUD: u32 = 115_200;
/// Longer lines are cut, so a stream without newlines can't grow memory.
const MAX_LINE: usize = 4096;
/// How long to keep trying when the port disappears, as it does while a USB-Serial-JTAG chip
/// resets.
const REOPEN_FOR: Duration = Duration::from_secs(5);

/// One monitor report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Telemetry {
    /// Report format version.
    pub v: u32,
    /// Device UID, `0x32000001`.
    pub uid: String,
    /// Report counter since boot.
    pub n: u64,
    /// Uptime, ms.
    pub up_ms: u64,
    /// Accelerometer part, if the node found one.
    #[serde(default)]
    pub imu: Option<String>,
    /// Peak dynamic acceleration since the previous report, g.
    #[serde(default)]
    pub vib_peak_g: Option<f64>,
    /// RMS dynamic acceleration since the previous report, g.
    #[serde(default)]
    pub vib_rms_g: Option<f64>,
    /// Part the temperature comes from.
    #[serde(default)]
    pub temp_src: Option<String>,
    /// Temperature, °C.
    #[serde(default)]
    pub temp_c: Option<f64>,
    /// Pressure, hPa.
    #[serde(default)]
    pub press_hpa: Option<f64>,
}

/// Something the monitor saw.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MonitorEvent {
    /// A log line, without colour codes.
    Log {
        /// The line.
        text: String,
    },
    /// A report.
    Telemetry {
        /// The reading.
        #[serde(flatten)]
        report: Telemetry,
        /// The line as the node sent it, prefix included.
        #[serde(skip)]
        line: String,
    },
    /// A line with the report prefix that does not parse.
    BadReport {
        /// The line.
        text: String,
        /// Why it does not parse.
        error: String,
    },
    /// The port went away (the chip reset or the cable came out) and was opened again.
    Reconnected,
    /// The monitor stopped.
    Closed {
        /// Why, if it was not asked to.
        error: Option<String>,
    },
}

/// Turns one line of serial output into an event.
///
/// A report is read from the last prefix on the line: the C3's USB-Serial-JTAG drops output
/// while no host reads it, so the first line after opening the port can start with a fragment.
/// A reset can also cut a report short, leaving its prefix in front of the ROM's first log line;
/// what follows a prefix without a JSON object is kept as log text.
#[must_use]
pub fn parse_line(raw: &str) -> MonitorEvent {
    let text = strip_ansi(raw.trim_end_matches(['\r', '\n']));
    let Some(at) = text.rfind(TEL_PREFIX) else {
        return MonitorEvent::Log { text };
    };
    let rest = &text[at + TEL_PREFIX.len()..];
    if !rest.starts_with('{') {
        return MonitorEvent::Log {
            text: rest.to_owned(),
        };
    }
    match serde_json::from_str::<Telemetry>(rest) {
        Ok(report) => MonitorEvent::Telemetry {
            report,
            line: text[at..].to_owned(),
        },
        Err(e) => MonitorEvent::BadReport {
            error: e.to_string(),
            text,
        },
    }
}

/// Removes terminal colour codes (`ESC [ ... letter`).
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Splits a byte stream into lines.
#[derive(Debug, Default)]
struct Lines {
    buf: Vec<u8>,
}

impl Lines {
    fn push(&mut self, bytes: &[u8], mut line: impl FnMut(&str)) {
        for &b in bytes {
            if b == b'\n' || self.buf.len() >= MAX_LINE {
                line(&String::from_utf8_lossy(&self.buf));
                self.buf.clear();
                if b == b'\n' {
                    continue;
                }
            }
            self.buf.push(b);
        }
    }
}

/// The monitor could not start.
#[derive(Debug, Error)]
pub enum MonitorError {
    /// The port did not open.
    #[error("could not open {port}: {source}")]
    Open {
        /// Port name.
        port: String,
        /// Why.
        source: serialport::Error,
    },
}

enum Request {
    Reset,
}

/// A running monitor. It reads on its own thread until stopped or dropped.
pub struct Monitor {
    port: String,
    stop: Arc<AtomicBool>,
    requests: Sender<Request>,
    thread: Option<JoinHandle<()>>,
}

fn open(port: &str, baud: u32) -> Result<Box<dyn SerialPort>, serialport::Error> {
    // DTR low and RTS low: on the C3's USB-Serial-JTAG, DTR drives the boot pin and RTS the
    // reset line, so the chip keeps running its app.
    let mut serial = serialport::new(port, baud)
        .timeout(Duration::from_millis(100))
        .dtr_on_open(false)
        .open()?;
    serial.write_request_to_send(false)?;
    Ok(serial)
}

/// Resets the chip into its app with the reset line, leaving the boot pin alone.
fn reset(serial: &mut dyn SerialPort, pid: Option<u16>) -> serialport::Result<()> {
    serial.write_data_terminal_ready(false)?;
    sleep(Duration::from_millis(100));
    serial.write_request_to_send(true)?;
    if pid == Some(USB_SERIAL_JTAG_PID) {
        // Windows passes DTR to the device only when RTS is set.
        serial.write_data_terminal_ready(false)?;
        serial.write_request_to_send(true)?;
    }
    sleep(Duration::from_millis(100));
    serial.write_request_to_send(false)
}

impl Monitor {
    /// Opens `port` and sends every event to `on_event` from the monitor's thread.
    ///
    /// Right after a flash job the port may be missing for a moment, while a USB-Serial-JTAG
    /// chip comes back on the bus, so opening is retried for a few seconds.
    pub fn start(
        port: &str,
        baud: u32,
        mut on_event: impl FnMut(MonitorEvent) + Send + 'static,
    ) -> Result<Self, MonitorError> {
        let deadline = Instant::now() + REOPEN_FOR;
        let serial = loop {
            match open(port, baud) {
                Ok(serial) => break serial,
                Err(_) if Instant::now() < deadline => sleep(Duration::from_millis(200)),
                Err(source) => {
                    return Err(MonitorError::Open {
                        port: port.to_owned(),
                        source,
                    });
                }
            }
        };
        let pid = ports::usb_info(port).map(|usb| usb.pid);
        let stop = Arc::new(AtomicBool::new(false));
        let (requests, inbox) = mpsc::channel();
        let name = port.to_owned();
        let flag = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name(format!("monitor {port}"))
            .spawn(move || {
                let error = run(serial, &name, baud, pid, &flag, &inbox, &mut on_event);
                on_event(MonitorEvent::Closed { error });
            })
            .expect("spawning the monitor thread");
        Ok(Self {
            port: port.to_owned(),
            stop,
            requests,
            thread: Some(thread),
        })
    }

    /// The port being monitored.
    #[must_use]
    pub fn port(&self) -> &str {
        &self.port
    }

    /// Resets the node into its app. Its boot log follows.
    pub fn reset(&self) {
        let _ = self.requests.send(Request::Reset);
    }

    /// Stops reading and waits for the thread to end.
    pub fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// The read loop. Returns an error message if it ended on its own.
fn run(
    mut serial: Box<dyn SerialPort>,
    port: &str,
    baud: u32,
    pid: Option<u16>,
    stop: &AtomicBool,
    inbox: &Receiver<Request>,
    on_event: &mut impl FnMut(MonitorEvent),
) -> Option<String> {
    let mut lines = Lines::default();
    let mut buf = [0u8; 1024];
    while !stop.load(Ordering::Relaxed) {
        match inbox.try_recv() {
            Ok(Request::Reset) => {
                if let Err(e) = reset(serial.as_mut(), pid) {
                    on_event(MonitorEvent::Log {
                        text: format!("[tgw-studio] reset failed: {e}"),
                    });
                }
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
        }
        match serial.read(&mut buf) {
            Ok(0) => {}
            Ok(n) => lines.push(&buf[..n], |line| on_event(parse_line(line))),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
            Err(e) => {
                // A USB-Serial-JTAG chip drops off the bus while it resets: wait for it.
                let deadline = Instant::now() + REOPEN_FOR;
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return None;
                    }
                    if Instant::now() > deadline {
                        return Some(format!("{port} went away: {e}"));
                    }
                    sleep(Duration::from_millis(200));
                    if let Ok(reopened) = open(port, baud) {
                        serial = reopened;
                        on_event(MonitorEvent::Reconnected);
                        break;
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"TGW:TEL {"v":1,"uid":"0x32000001","n":42,"up_ms":8400,"imu":"MPU-6500","vib_peak_g":0.0123,"vib_rms_g":0.0040,"temp_src":"BMP280","temp_c":27.31,"press_hpa":1008.21}"#;

    #[test]
    fn parses_the_documented_report() {
        let MonitorEvent::Telemetry { report: t, line } = parse_line(&format!("{REPORT}\r\n"))
        else {
            panic!("not a report");
        };
        assert_eq!(line, REPORT, "the node's own line, not a re-encoded one");
        assert_eq!(t.uid, "0x32000001");
        assert_eq!((t.n, t.up_ms), (42, 8400));
        assert_eq!(t.imu.as_deref(), Some("MPU-6500"));
        assert_eq!(t.vib_peak_g, Some(0.0123));
        assert_eq!(t.press_hpa, Some(1008.21));
    }

    #[test]
    fn reads_nulls_missing_and_unknown_keys() {
        let line = r#"TGW:TEL {"v":2,"uid":"0x32000001","n":1,"up_ms":200,"imu":null,"vib_peak_g":null,"temp_c":21.5,"humidity":40}"#;
        let MonitorEvent::Telemetry { report: t, .. } = parse_line(line) else {
            panic!("not a report");
        };
        assert_eq!(t.imu, None);
        assert_eq!(t.vib_rms_g, None);
        assert_eq!(t.temp_c, Some(21.5));
    }

    #[test]
    fn reads_a_report_after_a_fragment() {
        // Seen on a C3 SuperMini when the monitor opened mid-stream.
        for fragment in ["TGW:TEL ", "TGW:TEL {\"v\":1,\"ui"] {
            let MonitorEvent::Telemetry { line, .. } = parse_line(&format!("{fragment}{REPORT}"))
            else {
                panic!("not a report after {fragment:?}");
            };
            assert_eq!(line, REPORT, "without the fragment");
        }
        // Seen after a reset from the monitor: a cut report, then the ROM's first line.
        assert_eq!(
            parse_line("TGW:TEL ESP-ROM:esp32c3-api1-20210207\r"),
            MonitorEvent::Log {
                text: "ESP-ROM:esp32c3-api1-20210207".into()
            }
        );
    }

    #[test]
    fn keeps_logs_and_flags_broken_reports() {
        let log = "\u{1b}[0;32mINFO - config source: BuildTime\u{1b}[0m\r";
        assert_eq!(
            parse_line(log),
            MonitorEvent::Log {
                text: "INFO - config source: BuildTime".into()
            }
        );
        assert!(matches!(
            parse_line("TGW:TEL {\"v\":1,"),
            MonitorEvent::BadReport { .. }
        ));
    }

    #[test]
    fn splits_a_stream_into_lines() {
        let mut lines = Lines::default();
        let mut out = Vec::new();
        lines.push(b"first\r\nsec", |l| out.push(l.to_owned()));
        lines.push(b"ond\n\xffthird", |l| out.push(l.to_owned()));
        assert_eq!(out, ["first\r", "second"]);
        lines.push(&vec![b'x'; MAX_LINE + 10], |l| out.push(l.to_owned()));
        assert_eq!(out.len(), 3);
        assert!(out[2].starts_with("\u{fffd}third"));
        assert_eq!(out[2].len(), MAX_LINE + 2);
    }

    #[test]
    fn events_serialize_with_a_kind_tag() {
        let json = serde_json::to_value(parse_line(REPORT)).unwrap();
        assert_eq!(json["kind"], "telemetry");
        assert_eq!(json["uid"], "0x32000001");
        assert_eq!(json.get("line"), None);
        let json = serde_json::to_value(MonitorEvent::Closed { error: None }).unwrap();
        assert_eq!(json["kind"], "closed");
    }
}
