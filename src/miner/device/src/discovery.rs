//! ESP32 Device Discovery via Windows PnP and Serial enumeration.
//!
//! Provides deterministic identification and role assignment for ESP32-C3 mining devices
//! based on hardware MAC addresses and USB descriptors.

use serialport::{SerialPortInfo, SerialPortType};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Specific errors that can occur during ESP32 device discovery.
#[derive(Debug, Error)]
pub enum DiscoveryError {
    #[error("Failed to enumerate serial ports: {0}")]
    SerialPortError(#[from] serialport::Error),
}

/// Identifies the designated role of an ESP32 mining device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkerRole {
    /// Worker A: ESP32-C3 Super Mini #1 (COM5, MAC: 98:C3:77:46:10:60)
    WorkerA,
    /// Worker B: ESP32-C3 Super Mini #2 (COM6, MAC: 98:C3:77:45:B3:C0)
    WorkerB,
    /// Any other connected ESP32 device not bound to Worker A or Worker B
    Unknown,
}

/// A discovered ESP32 device with validated hardware descriptors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredEsp32 {
    pub port_name: String,
    pub mac_address: String,
    pub vid: u16,
    pub pid: u16,
    pub role: WorkerRole,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
}

/// Discovery service for scanning and identifying connected ESP32 miners.
pub struct DeviceDiscovery;

impl DeviceDiscovery {
    /// Espressif USB Vendor ID
    pub const ESPRESSIF_VID: u16 = 0x303a;
    /// ESP32-C3 built-in USB-Serial/JTAG CDC Product ID
    pub const ESP32_C3_JTAG_PID: u16 = 0x1001;

    /// Silicon Labs CP210x USB to UART bridge (used by many ESP32 dev boards)
    pub const CP210X_VID: u16 = 0x10c4;
    pub const CP2102_PID: u16 = 0xea60;

    /// WCH CH340 / CH9102 USB to UART bridge (used by many ESP32 dev boards)
    pub const WCH_VID: u16 = 0x1a86;
    pub const CH340_PID: u16 = 0x7523;
    pub const CH9102_PID: u16 = 0x55d4;

    /// FTDI USB to UART bridge
    pub const FTDI_VID: u16 = 0x0403;

    /// Canonical MAC address for Worker A (ESP32-C3 Super Mini #1)
    pub const WORKER_A_MAC: &'static str = "98:C3:77:46:10:60";
    /// Canonical MAC address for Worker B (ESP32-C3 Super Mini #2)
    pub const WORKER_B_MAC: &'static str = "98:C3:77:45:B3:C0";

    /// Normalizes a MAC address string to upper-case standard format.
    pub fn normalize_mac(mac: &str) -> String {
        mac.trim().to_uppercase()
    }

    /// Determines the assigned WorkerRole based on hardware MAC address.
    pub fn assign_role(mac: &str) -> WorkerRole {
        let normalized = Self::normalize_mac(mac);
        if normalized == Self::WORKER_A_MAC {
            WorkerRole::WorkerA
        } else if normalized == Self::WORKER_B_MAC {
            WorkerRole::WorkerB
        } else {
            WorkerRole::Unknown
        }
    }

    /// Checks whether the given USB VID/PID pair corresponds to an ESP32 device or bridge.
    pub fn is_esp32_device(vid: u16, _pid: u16) -> bool {
        matches!(
            vid,
            Self::ESPRESSIF_VID | Self::CP210X_VID | Self::WCH_VID | Self::FTDI_VID
        )
    }

    /// Parses a `SerialPortInfo` entry and returns `DiscoveredEsp32` if it matches an ESP32 device.
    pub fn parse_port_info(port: &SerialPortInfo) -> Option<DiscoveredEsp32> {
        match &port.port_type {
            SerialPortType::UsbPort(usb) => {
                if !Self::is_esp32_device(usb.vid, usb.pid) {
                    return None;
                }

                let mac = usb
                    .serial_number
                    .as_deref()
                    .map(Self::normalize_mac)
                    .unwrap_or_default();

                let role = Self::assign_role(&mac);

                Some(DiscoveredEsp32 {
                    port_name: port.port_name.clone(),
                    mac_address: mac,
                    vid: usb.vid,
                    pid: usb.pid,
                    role,
                    manufacturer: usb.manufacturer.clone(),
                    product: usb.product.clone(),
                })
            }
            _ => None,
        }
    }

    /// Filters and maps a list of serial ports to discovered ESP32 devices.
    ///
    /// Preserves deterministic MAC-based assignments for known Worker A/B boards and
    /// dynamically assigns any remaining `Unknown` ESP32 devices to unassigned `WorkerA`
    /// then `WorkerB` slots.
    pub fn discover_from_ports(ports: Vec<SerialPortInfo>) -> Vec<DiscoveredEsp32> {
        let mut devices: Vec<DiscoveredEsp32> =
            ports.iter().filter_map(Self::parse_port_info).collect();

        let mut has_worker_a = devices.iter().any(|d| d.role == WorkerRole::WorkerA);
        let mut has_worker_b = devices.iter().any(|d| d.role == WorkerRole::WorkerB);

        for dev in &mut devices {
            if dev.role == WorkerRole::Unknown {
                if !has_worker_a {
                    dev.role = WorkerRole::WorkerA;
                    has_worker_a = true;
                } else if !has_worker_b {
                    dev.role = WorkerRole::WorkerB;
                    has_worker_b = true;
                }
            }
        }

        devices
    }

    /// Scans available system serial ports and returns all detected ESP32 devices.
    pub fn discover_connected_devices() -> Result<Vec<DiscoveredEsp32>, DiscoveryError> {
        let ports = serialport::available_ports()?;
        Ok(Self::discover_from_ports(ports))
    }
}
