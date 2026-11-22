//! SpreadMine Device Crate
//!
//! Handles ESP32 CDC-ACM device discovery, hardware profile management,
//! and serial protocol communication for NerdMiner V2 devices.

pub mod discovery;
pub mod manager;
pub mod parser;
pub mod provisioner;

pub use discovery::{DeviceDiscovery, DiscoveredEsp32, WorkerRole};
pub use manager::{DeviceEvent, DeviceTelemetry, DualEsp32Manager, DualEsp32Snapshot};
pub use parser::{LogLineBuffer, NerdMinerEvent, NerdMinerParser, NerdMinerStats, StatusFlags};
pub use provisioner::{
    build_full_firmware, build_spiffs_sector, embed_spiffs_template, flash_full_nerdminer,
    flash_spiffs_config, NerdMinerConfig,
};
