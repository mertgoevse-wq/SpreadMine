//! SpreadMine Device Crate
//!
//! Handles ESP32 CDC-ACM device discovery, hardware profile management,
//! and serial protocol communication for NerdMiner V2 devices.

pub mod discovery;
pub mod manager;
pub mod parser;

pub use discovery::{DeviceDiscovery, DiscoveredEsp32, WorkerRole};
pub use manager::{DeviceEvent, DeviceTelemetry, DualEsp32Manager, DualEsp32Snapshot};
pub use parser::{LogLineBuffer, NerdMinerEvent, NerdMinerParser, NerdMinerStats, StatusFlags};
