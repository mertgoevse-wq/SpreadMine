//! Asynchronous telemetry synchronization and stream manager for dual ESP32 miners.
//!
//! Manages concurrent serial telemetry streams for Worker A and Worker B, aggregates
//! metrics, dispatches real-time broadcast events, and handles automatic reconnection.

use crate::discovery::{DeviceDiscovery, WorkerRole};
use crate::parser::{LogLineBuffer, NerdMinerEvent, NerdMinerParser, NerdMinerStats};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, RwLock};
use tracing::{debug, error, info, warn};

/// Live telemetry state of an individual ESP32 mining device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceTelemetry {
    pub role: WorkerRole,
    pub port_name: String,
    pub mac_address: String,
    pub connected: bool,
    pub stats: NerdMinerStats,
    pub last_seen_secs: u64,
}

impl DeviceTelemetry {
    pub fn new(role: WorkerRole, port_name: String, mac_address: String) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        Self {
            role,
            port_name,
            mac_address,
            connected: true,
            stats: NerdMinerStats::new(),
            last_seen_secs: now,
        }
    }
}

/// Aggregated telemetry snapshot across both ESP32 hardware miners.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DualEsp32Snapshot {
    pub worker_a: Option<DeviceTelemetry>,
    pub worker_b: Option<DeviceTelemetry>,
    pub combined_hashrate_khs: f64,
    pub total_shares: u32,
    pub total_khashes: u64,
    pub any_connected: bool,
    pub both_connected: bool,
}

/// Events broadcast to UI, metrics sinks, or logging systems.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DeviceEvent {
    DeviceConnected {
        role: WorkerRole,
        port: String,
        mac: String,
    },
    DeviceDisconnected {
        role: WorkerRole,
        port: String,
    },
    TelemetryUpdated {
        role: WorkerRole,
        hashrate_khs: f64,
        shares: u32,
    },
    ShareFound {
        role: WorkerRole,
        diff: f64,
    },
    ValidBlockFound {
        role: WorkerRole,
    },
    RawLog {
        role: WorkerRole,
        line: String,
    },
}

#[derive(Default)]
struct ManagerInner {
    devices: HashMap<WorkerRole, DeviceTelemetry>,
}

/// Thread-safe manager coordinating dual ESP32-C3 mining devices.
#[derive(Clone)]
pub struct DualEsp32Manager {
    inner: Arc<RwLock<ManagerInner>>,
    tx: broadcast::Sender<DeviceEvent>,
}

impl Default for DualEsp32Manager {
    fn default() -> Self {
        Self::new()
    }
}

impl DualEsp32Manager {
    /// Capacity for the real-time event broadcast channel.
    pub const BROADCAST_CAPACITY: usize = 256;

    /// Creates a new `DualEsp32Manager`.
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(Self::BROADCAST_CAPACITY);
        Self {
            inner: Arc::new(RwLock::new(ManagerInner::default())),
            tx,
        }
    }

    /// Subscribes to the live event stream.
    pub fn subscribe(&self) -> broadcast::Receiver<DeviceEvent> {
        self.tx.subscribe()
    }

    /// Registers a newly discovered or connected device.
    pub async fn register_device(&self, role: WorkerRole, port: &str, mac: &str) {
        let mut inner = self.inner.write().await;
        let telemetry = DeviceTelemetry::new(role, port.to_string(), mac.to_string());
        inner.devices.insert(role, telemetry);

        let event = DeviceEvent::DeviceConnected {
            role,
            port: port.to_string(),
            mac: mac.to_string(),
        };
        let _ = self.tx.send(event);
    }

    /// Marks a device as disconnected and updates its status.
    pub async fn mark_disconnected(&self, role: WorkerRole) {
        let mut inner = self.inner.write().await;
        if let Some(dev) = inner.devices.get_mut(&role) {
            dev.connected = false;
            let port = dev.port_name.clone();
            let event = DeviceEvent::DeviceDisconnected { role, port };
            let _ = self.tx.send(event);
        }
    }

    /// Feeds a raw text line received from an ESP32 serial interface.
    pub async fn feed_line(&self, role: WorkerRole, line: &str) {
        let event = NerdMinerParser::parse_line(line);

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let mut inner = self.inner.write().await;
        if let Some(device) = inner.devices.get_mut(&role) {
            device.last_seen_secs = now;
            device.stats.apply_event(&event);

            match event {
                NerdMinerEvent::MiningTelemetry {
                    shares,
                    hashrate_khs,
                    ..
                } => {
                    let _ = self.tx.send(DeviceEvent::TelemetryUpdated {
                        role,
                        hashrate_khs,
                        shares,
                    });
                }
                NerdMinerEvent::CurrentDiffShare(diff) => {
                    let _ = self.tx.send(DeviceEvent::ShareFound { role, diff });
                }
                NerdMinerEvent::ValidBlockFound => {
                    let _ = self.tx.send(DeviceEvent::ValidBlockFound { role });
                }
                _ => {}
            }
        }
    }

    /// Generates a live aggregated snapshot of the dual ESP32 cluster.
    pub async fn get_snapshot(&self) -> DualEsp32Snapshot {
        let inner = self.inner.read().await;

        let worker_a = inner.devices.get(&WorkerRole::WorkerA).cloned();
        let worker_b = inner.devices.get(&WorkerRole::WorkerB).cloned();

        let a_connected = worker_a.as_ref().map(|w| w.connected).unwrap_or(false);
        let b_connected = worker_b.as_ref().map(|w| w.connected).unwrap_or(false);

        let hashrate_a = if a_connected {
            worker_a.as_ref().map(|w| w.stats.hashrate_khs).unwrap_or(0.0)
        } else {
            0.0
        };

        let hashrate_b = if b_connected {
            worker_b.as_ref().map(|w| w.stats.hashrate_khs).unwrap_or(0.0)
        } else {
            0.0
        };

        let shares_a = worker_a.as_ref().map(|w| w.stats.shares).unwrap_or(0);
        let shares_b = worker_b.as_ref().map(|w| w.stats.shares).unwrap_or(0);

        let khashes_a = worker_a.as_ref().map(|w| w.stats.khashes).unwrap_or(0);
        let khashes_b = worker_b.as_ref().map(|w| w.stats.khashes).unwrap_or(0);

        DualEsp32Snapshot {
            worker_a,
            worker_b,
            combined_hashrate_khs: hashrate_a + hashrate_b,
            total_shares: shares_a + shares_b,
            total_khashes: khashes_a + khashes_b,
            any_connected: a_connected || b_connected,
            both_connected: a_connected && b_connected,
        }
    }

    /// Discovers connected ESP32 devices and starts listener tasks for Worker A and Worker B.
    pub async fn start_auto_discovery(self: Arc<Self>) {
        tokio::spawn(async move {
            info!("Starting ESP32 auto-discovery loop...");
            loop {
                match DeviceDiscovery::discover_connected_devices() {
                    Ok(devices) => {
                        for dev in devices {
                            if dev.role == WorkerRole::WorkerA || dev.role == WorkerRole::WorkerB {
                                let snapshot = self.get_snapshot().await;
                                let already_active = match dev.role {
                                    WorkerRole::WorkerA => {
                                        snapshot.worker_a.map(|w| w.connected).unwrap_or(false)
                                    }
                                    WorkerRole::WorkerB => {
                                        snapshot.worker_b.map(|w| w.connected).unwrap_or(false)
                                    }
                                    _ => false,
                                };

                                if !already_active {
                                    info!(
                                        "Discovered {:?} at port {} (MAC: {})",
                                        dev.role, dev.port_name, dev.mac_address
                                    );
                                    let mgr = Arc::clone(&self);
                                    let role = dev.role;
                                    let port = dev.port_name.clone();
                                    let mac = dev.mac_address.clone();

                                    tokio::spawn(async move {
                                        mgr.run_device_loop(role, port, mac).await;
                                    });
                                }
                            }
                        }
                    }
                    Err(e) => {
                        warn!("Device discovery error: {}", e);
                    }
                }

                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
    }

    /// Runs the continuous reader loop for a specific serial port.
    async fn run_device_loop(&self, role: WorkerRole, port_name: String, mac: String) {
        self.register_device(role, &port_name, &mac).await;

        let port_clone = port_name.clone();
        let (tx_line, mut rx_line) = tokio::sync::mpsc::channel::<String>(128);

        // Spawn blocking serial port reader thread
        let handle = std::thread::spawn(move || {
            let mut port = match serialport::new(&port_clone, 115200)
                .timeout(Duration::from_millis(200))
                .open()
            {
                Ok(p) => p,
                Err(e) => {
                    error!("Failed to open port {}: {}", port_clone, e);
                    return;
                }
            };

            // Set DTR=0, RTS=0 to prevent unintentional reset on ESP32-C3 USB-Serial/JTAG
            let _ = port.write_data_terminal_ready(false);
            let _ = port.write_request_to_send(false);

            let mut buffer = LogLineBuffer::new();
            let mut buf = [0u8; 1024];

            loop {
                match port.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        let lines = buffer.push_bytes(&buf[..n]);
                        for line in lines {
                            if tx_line.blocking_send(line).is_err() {
                                return;
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(e) => {
                        debug!("Port {} closed or read error: {}", port_clone, e);
                        return;
                    }
                }
            }
        });

        // Async loop to process lines from the reader thread
        while let Some(line) = rx_line.recv().await {
            self.feed_line(role, &line).await;
        }

        let _ = handle.join();
        self.mark_disconnected(role).await;
    }
}
