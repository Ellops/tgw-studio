//! Serial ports, and which of them look like a node.

use serde::Serialize;
use serialport::{SerialPortType, UsbPortInfo};

/// Espressif's USB vendor ID.
pub const ESPRESSIF_VID: u16 = 0x303A;
/// The USB-Serial-JTAG peripheral built into the ESP32-C3, -S3, -C6 and -H2.
pub const USB_SERIAL_JTAG_PID: u16 = 0x1001;

/// How a port reaches its chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PortKind {
    /// The chip's own USB-Serial-JTAG, as on the ESP32-C3 `SuperMini`.
    UsbSerialJtag,
    /// A USB-to-UART bridge often found on ESP boards (CH340, `CP210x`, FTDI).
    UsbUartBridge,
    /// Another USB serial device.
    OtherUsb,
    /// Not USB, or unknown.
    Other,
}

/// A serial port on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PortInfo {
    /// Name to open, such as `COM4` or `/dev/ttyACM0`.
    pub name: String,
    /// How it reaches its chip.
    pub kind: PortKind,
    /// The port probably has an ESP chip behind it: a USB-Serial-JTAG or a USB-UART bridge.
    pub likely_node: bool,
    /// USB vendor ID.
    pub vid: Option<u16>,
    /// USB product ID.
    pub pid: Option<u16>,
    /// USB product name.
    pub product: Option<String>,
    /// USB manufacturer.
    pub manufacturer: Option<String>,
    /// USB serial number. On the C3's USB-Serial-JTAG it is the chip's MAC address.
    pub serial_number: Option<String>,
}

/// Classifies a USB serial device by vendor and product ID.
#[must_use]
pub fn kind_of(vid: u16, pid: u16) -> PortKind {
    match (vid, pid) {
        (ESPRESSIF_VID, USB_SERIAL_JTAG_PID) => PortKind::UsbSerialJtag,
        // WCH CH340/CH343/CH9102, Silicon Labs CP210x, FTDI.
        (0x1A86, 0x7523 | 0x55D3 | 0x55D4) | (0x10C4, 0xEA60) | (0x0403, _) => {
            PortKind::UsbUartBridge
        }
        _ => PortKind::OtherUsb,
    }
}

fn info(name: String, ty: &SerialPortType) -> PortInfo {
    match ty {
        SerialPortType::UsbPort(usb) => {
            let kind = kind_of(usb.vid, usb.pid);
            PortInfo {
                kind,
                likely_node: matches!(kind, PortKind::UsbSerialJtag | PortKind::UsbUartBridge),
                vid: Some(usb.vid),
                pid: Some(usb.pid),
                product: usb.product.clone(),
                manufacturer: usb.manufacturer.clone(),
                serial_number: usb.serial_number.clone(),
                name,
            }
        }
        _ => PortInfo {
            name,
            kind: PortKind::Other,
            likely_node: false,
            vid: None,
            pid: None,
            product: None,
            manufacturer: None,
            serial_number: None,
        },
    }
}

/// Lists the serial ports, likely nodes first.
pub fn list() -> Result<Vec<PortInfo>, serialport::Error> {
    let mut ports: Vec<PortInfo> = serialport::available_ports()?
        .into_iter()
        .map(|p| info(p.port_name, &p.port_type))
        .collect();
    ports.sort_by(|a, b| {
        b.likely_node
            .cmp(&a.likely_node)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(ports)
}

/// The USB details of a port, which the flasher needs to pick a reset sequence.
pub(crate) fn usb_info(name: &str) -> Option<UsbPortInfo> {
    serialport::available_ports()
        .ok()?
        .into_iter()
        .find_map(
            |p| match (p.port_name.eq_ignore_ascii_case(name), p.port_type) {
                (true, SerialPortType::UsbPort(usb)) => Some(usb),
                _ => None,
            },
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_esp_boards() {
        assert_eq!(kind_of(0x303A, 0x1001), PortKind::UsbSerialJtag);
        assert_eq!(kind_of(0x1A86, 0x7523), PortKind::UsbUartBridge);
        assert_eq!(kind_of(0x10C4, 0xEA60), PortKind::UsbUartBridge);
        assert_eq!(kind_of(0x0403, 0x6001), PortKind::UsbUartBridge);
        assert_eq!(kind_of(0x046D, 0xC52B), PortKind::OtherUsb);
    }

    #[test]
    fn listing_ports_does_not_fail() {
        // Whatever is plugged in, listing must work and put likely nodes first.
        let ports = list().unwrap();
        let first_other = ports.iter().position(|p| !p.likely_node);
        if let Some(i) = first_other {
            assert!(ports[i..].iter().all(|p| !p.likely_node));
        }
    }
}
