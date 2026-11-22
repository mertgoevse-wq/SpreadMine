//! Asynchronous telemetry synchronization and stream manager for dual ESP32 miners.
//!
//! Manages concurrent serial telemetry streams for Worker A and Worker B, aggregates
//! metrics, dispatches real-time broadcast events, coordinates device provisioning pauses,
//! and handles automatic reconnection.

use crate::discovery::{DeviceDiscovery, WorkerRole};
use crate::parser::{LogLineBuffer, NerdMinerEvent, NerdMinerParser, NerdMinerStats};
use crate::provisioner::{flash_full_nerdminer, flash_spiffs_config, NerdMinerConfig};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, Mutex, Notify, RwLock};
use tracing::{debug, error, info, warn};

/// Maximum number of recent raw serial lines retained per device.
pub const RAW_LOG_TAIL_LIMIT: usize = 20;
/// Hide old mining rates after serial telemetry has gone quiet.
pub const TELEMETRY_STALE_SECS: u64 = 30;

/// Live telemetry state of an individual ESP32 mining device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceTelemetry {
    pub role: WorkerRole,
    pub port_name: String,
    pub mac_address: String,
    pub connected: bool,
    pub stats: NerdMinerStats,
    pub last_seen_secs: u64,
    #[serde(default)]
    pub last_telemetry_secs: u64,
    pub assigned_pool: String,
    pub assigned_port: u16,
    pub assigned_mode: String,
    pub btc_address: String,
    pub firmware_version: String,
    pub total_session_khashes: u64,
    pub total_session_shares: u32,
    pub raw_log_tail: Vec<String>,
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
            last_telemetry_secs: 0,
            assigned_pool: String::new(),
            assigned_port: 0,
            assigned_mode: String::new(),
            btc_address: String::new(),
            firmware_version: String::new(),
            total_session_khashes: 0,
            total_session_shares: 0,
            raw_log_tail: Vec::new(),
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
struct SessionTracker {
    last_khashes: u64,
    last_shares: u32,
}

struct ReaderControl {
    stop_flag: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    stopped_notify: Arc<Notify>,
}

#[derive(Default)]
struct ManagerInner {
    devices: HashMap<WorkerRole, DeviceTelemetry>,
    session_trackers: HashMap<WorkerRole, SessionTracker>,
    active_readers: HashMap<WorkerRole, ReaderControl>,
}

struct PauseGuard {
    paused_roles: Arc<RwLock<HashSet<WorkerRole>>>,
    role: WorkerRole,
    active: bool,
}

impl Drop for PauseGuard {
    fn drop(&mut self) {
        if self.active {
            if let Ok(mut paused) = self.paused_roles.try_write() {
                paused.remove(&self.role);
            }
        }
    }
}

/// Thread-safe manager coordinating dual ESP32-C3 mining devices.
#[derive(Clone)]
pub struct DualEsp32Manager {
    inner: Arc<RwLock<ManagerInner>>,
    paused_roles: Arc<RwLock<HashSet<WorkerRole>>>,
    provision_locks: Arc<RwLock<HashMap<WorkerRole, Arc<Mutex<()>>>>>,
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
            paused_roles: Arc::new(RwLock::new(HashSet::new())),
            provision_locks: Arc::new(RwLock::new(HashMap::new())),
            tx,
        }
    }

    /// Subscribes to the live event stream.
    pub fn subscribe(&self) -> broadcast::Receiver<DeviceEvent> {
        self.tx.subscribe()
    }

    /// Pauses serial monitoring for `role` and waits until any open serial handle is released.
    pub async fn pause_role(&self, role: WorkerRole) {
        {
            let mut paused = self.paused_roles.write().await;
            paused.insert(role);
        }

        let wait_handle = {
            let inner = self.inner.read().await;
            inner.active_readers.get(&role).map(|ctrl| {
                ctrl.stop_flag.store(true, Ordering::SeqCst);
                (Arc::clone(&ctrl.stopped), Arc::clone(&ctrl.stopped_notify))
            })
        };

        if let Some((stopped, notify)) = wait_handle {
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !stopped.load(Ordering::Acquire) {
                let _ = tokio::time::timeout(Duration::from_secs(3), notified).await;
            }
            // Brief grace period for the OS driver to release the COM handle cleanly.
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Resumes auto-discovery and serial monitoring for `role`.
    pub async fn resume_role(&self, role: WorkerRole) {
        let mut paused = self.paused_roles.write().await;
        paused.remove(&role);
    }

    /// Returns whether `role` is currently paused (e.g. during firmware provisioning).
    pub async fn is_role_paused(&self, role: WorkerRole) -> bool {
        let paused = self.paused_roles.read().await;
        paused.contains(&role)
    }

    /// Updates assignment metadata for a role without flashing.
    pub async fn set_device_assignment(
        &self,
        role: WorkerRole,
        pool: &str,
        port: u16,
        mode: &str,
        btc_address: &str,
    ) {
        let mut inner = self.inner.write().await;
        if let Some(dev) = inner.devices.get_mut(&role) {
            dev.assigned_pool = pool.to_string();
            dev.assigned_port = port;
            dev.assigned_mode = mode.to_string();
            dev.btc_address = btc_address.to_string();
        }
    }

    /// Registers a newly discovered or connected device, preserving session totals and
    /// provisioning metadata if the device reconnects after a reset or reflash.
    pub async fn register_device(&self, role: WorkerRole, port: &str, mac: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let mut inner = self.inner.write().await;
        if let Some(existing) = inner.devices.get_mut(&role) {
            existing.port_name = port.to_string();
            existing.mac_address = mac.to_string();
            existing.connected = true;
            existing.last_seen_secs = now;
            existing.stats = NerdMinerStats::new();
        } else {
            let telemetry = DeviceTelemetry::new(role, port.to_string(), mac.to_string());
            inner.devices.insert(role, telemetry);
        }
        // Retain the counter baseline across a USB reconnect; a reset is detected by lower counters.
        inner.session_trackers.entry(role).or_default();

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
            if dev.connected {
                dev.connected = false;
                let port = dev.port_name.clone();
                let event = DeviceEvent::DeviceDisconnected { role, port };
                let _ = self.tx.send(event);
            }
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
        if !inner.devices.contains_key(&role) {
            return;
        }

        // Compute monotonic/reset-resilient session deltas before updating device stats.
        if let NerdMinerEvent::MiningTelemetry {
            shares, khashes, ..
        } = &event
        {
            let tracker = inner.session_trackers.entry(role).or_default();
            let delta_khashes = if *khashes >= tracker.last_khashes {
                *khashes - tracker.last_khashes
            } else {
                *khashes
            };
            let delta_shares = if *shares >= tracker.last_shares {
                *shares - tracker.last_shares
            } else {
                *shares
            };
            tracker.last_khashes = *khashes;
            tracker.last_shares = *shares;

            if let Some(device) = inner.devices.get_mut(&role) {
                device.total_session_khashes =
                    device.total_session_khashes.saturating_add(delta_khashes);
                device.total_session_shares =
                    device.total_session_shares.saturating_add(delta_shares);
            }
        }

        if let Some(device) = inner.devices.get_mut(&role) {
            device.last_seen_secs = now;
            if matches!(&event, NerdMinerEvent::MiningTelemetry { .. }) {
                device.last_telemetry_secs = now;
            }
            device.stats.apply_event(&event);

            if !line.trim().is_empty() {
                if device.raw_log_tail.len() >= RAW_LOG_TAIL_LIMIT {
                    let excess = device.raw_log_tail.len() + 1 - RAW_LOG_TAIL_LIMIT;
                    device.raw_log_tail.drain(0..excess);
                }
                device.raw_log_tail.push(line.to_string());
                Self::sniff_boot_metadata(device, line);
            }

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
                NerdMinerEvent::Raw(_)
                | NerdMinerEvent::TxShare(_)
                | NerdMinerEvent::SubmitionRefused(_)
                    if !line.trim().is_empty() =>
                {
                    let _ = self.tx.send(DeviceEvent::RawLog {
                        role,
                        line: line.to_string(),
                    });
                }
                _ => {}
            }
        }
    }

    fn sniff_boot_metadata(device: &mut DeviceTelemetry, line: &str) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("PoolString:") {
            let val = rest.trim();
            if !val.is_empty() {
                device.assigned_pool = val.to_string();
            }
        } else if let Some(rest) = trimmed.strip_prefix("portNumber:") {
            if let Ok(port) = rest.trim().parse::<u16>() {
                device.assigned_port = port;
            }
        } else if let Some(rest) = trimmed.strip_prefix("btcString:") {
            let val = rest.trim();
            if !val.is_empty() {
                device.btc_address = val.to_string();
            }
        } else if let Some(idx) = trimmed.find("NerdMinerV2/") {
            let ver = trimmed[idx..].split(['"', ' ', ']']).next().unwrap_or("");
            if !ver.is_empty() {
                device.firmware_version = ver.to_string();
            }
        } else if trimmed.starts_with('V')
            && trimmed.len() <= 16
            && trimmed.contains('.')
            && trimmed[1..].chars().all(|c| c.is_ascii_digit() || c == '.')
        {
            device.firmware_version = trimmed.to_string();
        } else if trimmed.contains("NerdMiner v2 starting") && device.firmware_version.is_empty() {
            device.firmware_version = "NerdMiner V2".to_string();
        } else if trimmed.contains("waiting for download")
            || trimmed.contains("DOWNLOAD(USB/UART0")
            || trimmed.contains("boot:0x4")
            || trimmed.contains("boot:0x0")
        {
            // Bootloader / ROM download mode detected: clear firmware marker so auto-provision runs full flash.
            device.firmware_version.clear();
        }

        // Honest connectivity tracking for headless NerdMiner V2 serial logs
        if trimmed.contains("Parsing Method [MINING NOTIFY]")
            || trimmed.contains("\"method\":\"mining.notify\"")
            || trimmed.contains("mining.subscribe")
        {
            device.stats.is_wifi_connected = true;
            device.stats.is_connected = true;
            device.stats.is_subscribed = true;
        } else if trimmed.contains("WiFi connected") || trimmed.contains("IP address:") {
            device.stats.is_wifi_connected = true;
        } else if trimmed.contains("Pool connection failed") || trimmed.contains(" disconnected") {
            device.stats.is_connected = false;
            device.stats.is_subscribed = false;
        }
    }

    /// Provisions an ESP32 device for `role` with the given `NerdMinerConfig`.
    ///
    /// Cleanly pauses and closes any open serial handle for `role`, invokes `esptool`
    /// (SPIFFS sector patch or full 4MB firmware flash), updates assigned pool/mode/wallet
    /// metadata on success, and releases the pause so auto-discovery reopens the port with
    /// `DTR=0, RTS=0`.
    pub async fn provision_device(
        &self,
        role: WorkerRole,
        config: NerdMinerConfig,
        mode_label: &str,
        full_flash: bool,
        full_fw_path: Option<&Path>,
    ) -> anyhow::Result<String> {
        let fw_path = if full_flash {
            let resolved = match full_fw_path {
                Some(p) => p.to_path_buf(),
                None => {
                    let rel = PathBuf::from("firmware/nerdminer_esp32c3_full.bin");
                    if rel.exists() {
                        rel
                    } else {
                        Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join("../../../firmware/nerdminer_esp32c3_full.bin")
                    }
                }
            };
            if !resolved.exists() {
                anyhow::bail!("Full firmware image not found: {}", resolved.display());
            }
            Some(resolved)
        } else {
            None
        };

        let cfg_for_flash = config.clone();
        self.provision_with_flasher(
            role,
            config,
            mode_label,
            full_flash,
            move |port_name| async move {
                if let Some(path) = fw_path {
                    flash_full_nerdminer(&port_name, &cfg_for_flash, &path).await
                } else {
                    flash_spiffs_config(&port_name, &cfg_for_flash).await
                }
            },
        )
        .await
    }

    async fn resolve_port_for_role(&self, role: WorkerRole) -> anyhow::Result<(String, String)> {
        {
            let inner = self.inner.read().await;
            if let Some(dev) = inner.devices.get(&role) {
                if !dev.port_name.trim().is_empty() {
                    return Ok((dev.port_name.clone(), dev.mac_address.clone()));
                }
            }
        }

        let discovered = DeviceDiscovery::discover_connected_devices().map_err(|e| {
            anyhow::anyhow!("Device discovery failed while locating {:?}: {}", role, e)
        })?;

        if let Some(dev) = discovered.into_iter().find(|d| d.role == role) {
            return Ok((dev.port_name, dev.mac_address));
        }

        anyhow::bail!(
            "No ESP32 device registered or connected for role {:?}",
            role
        )
    }

    async fn provision_with_flasher<F, Fut>(
        &self,
        role: WorkerRole,
        config: NerdMinerConfig,
        mode_label: &str,
        full_flash: bool,
        flasher: F,
    ) -> anyhow::Result<String>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = anyhow::Result<String>>,
    {
        let role_lock = {
            let mut locks = self.provision_locks.write().await;
            Arc::clone(
                locks
                    .entry(role)
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        let _provision_guard = role_lock.lock().await;

        let (port_name, mac_address) = self.resolve_port_for_role(role).await?;

        self.pause_role(role).await;
        let mut pause_guard = PauseGuard {
            paused_roles: Arc::clone(&self.paused_roles),
            role,
            active: true,
        };

        let result = flasher(port_name.clone()).await;

        if result.is_ok() {
            let mut inner = self.inner.write().await;
            let dev = inner.devices.entry(role).or_insert_with(|| {
                let mut t = DeviceTelemetry::new(role, port_name.clone(), mac_address.clone());
                t.connected = false;
                t
            });
            dev.assigned_pool = config.pool_host.clone();
            dev.assigned_port = config.pool_port;
            dev.assigned_mode = mode_label.to_string();
            dev.btc_address = config.btc_address.clone();
            if full_flash || dev.firmware_version.is_empty() {
                dev.firmware_version = "NerdMiner V2".to_string();
            }
            dev.stats = NerdMinerStats::new();
            inner
                .session_trackers
                .insert(role, SessionTracker::default());
        }

        pause_guard.active = false;
        self.resume_role(role).await;

        result
    }

    /// Generates a live aggregated snapshot of the dual ESP32 cluster.
    pub async fn get_snapshot(&self) -> DualEsp32Snapshot {
        let inner = self.inner.read().await;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let fresh_snapshot = |device: &DeviceTelemetry| {
            let mut device = device.clone();
            if device.last_telemetry_secs == 0
                || now.saturating_sub(device.last_telemetry_secs) > TELEMETRY_STALE_SECS
            {
                device.stats.hashrate_khs = 0.0;
                device.stats.is_connected = false;
                device.stats.is_subscribed = false;
            }
            device
        };
        let worker_a = inner.devices.get(&WorkerRole::WorkerA).map(fresh_snapshot);
        let worker_b = inner.devices.get(&WorkerRole::WorkerB).map(fresh_snapshot);

        let a_connected = worker_a.as_ref().map(|w| w.connected).unwrap_or(false);
        let b_connected = worker_b.as_ref().map(|w| w.connected).unwrap_or(false);

        let hashrate_a = if a_connected {
            worker_a
                .as_ref()
                .map(|w| w.stats.hashrate_khs)
                .unwrap_or(0.0)
        } else {
            0.0
        };

        let hashrate_b = if b_connected {
            worker_b
                .as_ref()
                .map(|w| w.stats.hashrate_khs)
                .unwrap_or(0.0)
        } else {
            0.0
        };

        let shares_a = worker_a
            .as_ref()
            .map(|w| w.total_session_shares.max(w.stats.shares))
            .unwrap_or(0);
        let shares_b = worker_b
            .as_ref()
            .map(|w| w.total_session_shares.max(w.stats.shares))
            .unwrap_or(0);

        let khashes_a = worker_a
            .as_ref()
            .map(|w| w.total_session_khashes.max(w.stats.khashes))
            .unwrap_or(0);
        let khashes_b = worker_b
            .as_ref()
            .map(|w| w.total_session_khashes.max(w.stats.khashes))
            .unwrap_or(0);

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
                                if self.is_role_paused(dev.role).await {
                                    debug!(
                                        "Skipping paused role {:?} during auto-discovery",
                                        dev.role
                                    );
                                    continue;
                                }

                                let already_active = {
                                    let inner = self.inner.read().await;
                                    let reader_running =
                                        inner.active_readers.contains_key(&dev.role);
                                    let connected = inner
                                        .devices
                                        .get(&dev.role)
                                        .map(|w| w.connected)
                                        .unwrap_or(false);
                                    reader_running || connected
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

                // Avoid repeated open attempts and control-line churn on unavailable/busy ports.
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
    }

    /// Runs the continuous reader loop for a specific serial port.
    async fn run_device_loop(&self, role: WorkerRole, port_name: String, mac: String) {
        if self.is_role_paused(role).await {
            return;
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let stopped_notify = Arc::new(Notify::new());

        {
            let mut inner = self.inner.write().await;
            if inner.active_readers.contains_key(&role) {
                return;
            }
            inner.active_readers.insert(
                role,
                ReaderControl {
                    stop_flag: Arc::clone(&stop_flag),
                    stopped: Arc::clone(&stopped),
                    stopped_notify: Arc::clone(&stopped_notify),
                },
            );
        }

        // Re-check paused state after registering active_readers without nesting locks.
        if self.is_role_paused(role).await {
            let mut inner = self.inner.write().await;
            inner.active_readers.remove(&role);
            stopped.store(true, Ordering::Release);
            stopped_notify.notify_waiters();
            return;
        }

        let port_clone = port_name.clone();
        let thread_stop = Arc::clone(&stop_flag);
        let (tx_line, mut rx_line) = tokio::sync::mpsc::channel::<String>(128);
        let (opened_tx, opened_rx) = tokio::sync::oneshot::channel();

        // Spawn blocking serial port reader thread
        let handle = std::thread::spawn(move || {
            if thread_stop.load(Ordering::Acquire) {
                return;
            }

            let mut port = match serialport::new(&port_clone, 115200)
                .timeout(Duration::from_millis(200))
                .dtr_on_open(false)
                .open()
            {
                Ok(p) => p,
                Err(e) => {
                    error!("Failed to open port {}: {}", port_clone, e);
                    return;
                }
            };

            // Set DTR=0, RTS=0 to prevent unintentional reset on ESP32-C3 USB-Serial/JTAG
            if let Err(err) = port.write_request_to_send(false) {
                debug!("Could not clear RTS on {}: {}", port_clone, err);
            }
            let _ = opened_tx.send(());

            let mut buffer = LogLineBuffer::new();
            let mut buf = [0u8; 1024];

            while !thread_stop.load(Ordering::Acquire) {
                match port.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        let lines = buffer.push_bytes(&buf[..n]);
                        for line in lines {
                            if thread_stop.load(Ordering::Acquire) {
                                break;
                            }
                            if tx_line.blocking_send(line).is_err() {
                                drop(port);
                                return;
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(e) => {
                        debug!("Port {} closed or read error: {}", port_clone, e);
                        break;
                    }
                }
            }

            drop(port);
        });

        // Port enumeration alone is not an established telemetry connection.
        if opened_rx.await.is_ok() && !stop_flag.load(Ordering::Acquire) {
            self.register_device(role, &port_name, &mac).await;
        }

        // Async loop to process lines from the reader thread
        while let Some(line) = rx_line.recv().await {
            if stop_flag.load(Ordering::Acquire) {
                break;
            }
            self.feed_line(role, &line).await;
        }
        drop(rx_line);

        let _ = tokio::task::spawn_blocking(move || handle.join()).await;

        {
            let mut inner = self.inner.write().await;
            inner.active_readers.remove(&role);
        }
        self.mark_disconnected(role).await;

        stopped.store(true, Ordering::Release);
        stopped_notify.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stale_telemetry_does_not_report_an_active_mining_rate() {
        let manager = DualEsp32Manager::new();
        manager
            .register_device(WorkerRole::WorkerA, "COM_MOCK", "")
            .await;
        manager
            .feed_line(
                WorkerRole::WorkerA,
                ">>> Completed 1 share(s), 1000 Khashes, avg. hashrate 211.50 KH/s",
            )
            .await;
        {
            let mut inner = manager.inner.write().await;
            let device = inner.devices.get_mut(&WorkerRole::WorkerA).unwrap();
            device.last_telemetry_secs = device
                .last_telemetry_secs
                .saturating_sub(TELEMETRY_STALE_SECS + 1);
        }
        let snapshot = manager.get_snapshot().await;
        assert!(snapshot.any_connected); // USB availability is distinct from fresh mining telemetry.
        assert_eq!(snapshot.combined_hashrate_khs, 0.0);
        assert_eq!(snapshot.total_khashes, 1000);
    }

    #[tokio::test]
    async fn test_provision_with_mock_flasher_pauses_updates_and_resumes() {
        let manager = Arc::new(DualEsp32Manager::new());
        manager
            .register_device(WorkerRole::WorkerA, "COM_MOCK_99", "98:C3:77:46:10:60")
            .await;

        // Simulate an active reader entry so pause_role exercises stop_flag + notify
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let stopped_notify = Arc::new(Notify::new());
        {
            let mut inner = manager.inner.write().await;
            inner.active_readers.insert(
                WorkerRole::WorkerA,
                ReaderControl {
                    stop_flag: Arc::clone(&stop_flag),
                    stopped: Arc::clone(&stopped),
                    stopped_notify: Arc::clone(&stopped_notify),
                },
            );
        }

        // Spawn helper that completes reader stop once stop_flag is raised
        let mgr_bg = Arc::clone(&manager);
        let sf = Arc::clone(&stop_flag);
        let sd = Arc::clone(&stopped);
        let sn = Arc::clone(&stopped_notify);
        tokio::spawn(async move {
            while !sf.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            {
                let mut inner = mgr_bg.inner.write().await;
                inner.active_readers.remove(&WorkerRole::WorkerA);
            }
            mgr_bg.mark_disconnected(WorkerRole::WorkerA).await;
            sd.store(true, Ordering::Release);
            sn.notify_waiters();
        });

        let cfg = NerdMinerConfig {
            pool_host: "eusolo.ckpool.org".to_string(),
            pool_port: 3333,
            pool_password: "x".to_string(),
            btc_address: "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa".to_string(),
            gmt_zone: 1,
            save_stats_to_nvs: true,
        };

        let mgr_check = Arc::clone(&manager);
        let out = manager
            .provision_with_flasher(
                WorkerRole::WorkerA,
                cfg.clone(),
                "Solo",
                false,
                move |port| {
                    let mgr_inner = Arc::clone(&mgr_check);
                    async move {
                        assert_eq!(port, "COM_MOCK_99");
                        assert!(mgr_inner.is_role_paused(WorkerRole::WorkerA).await);
                        Ok("mock flash ok".to_string())
                    }
                },
            )
            .await
            .expect("Mock provision should succeed");

        assert_eq!(out, "mock flash ok");
        assert!(!manager.is_role_paused(WorkerRole::WorkerA).await);
        assert!(stop_flag.load(Ordering::Acquire));

        let snap = manager.get_snapshot().await;
        let worker_a = snap.worker_a.expect("Worker A telemetry exists");
        assert_eq!(worker_a.assigned_pool, "eusolo.ckpool.org");
        assert_eq!(worker_a.assigned_port, 3333);
        assert_eq!(worker_a.assigned_mode, "Solo");
        assert_eq!(worker_a.btc_address, "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa");
        assert_eq!(worker_a.firmware_version, "NerdMiner V2");
    }

    #[tokio::test]
    async fn test_provision_with_mock_flasher_releases_pause_on_error() {
        let manager = DualEsp32Manager::new();
        manager
            .register_device(WorkerRole::WorkerB, "COM_MOCK_98", "98:C3:77:45:B3:C0")
            .await;

        let err = manager
            .provision_with_flasher(
                WorkerRole::WorkerB,
                NerdMinerConfig::default(),
                "Pool",
                false,
                |_| async { anyhow::bail!("simulated flash failure") },
            )
            .await
            .unwrap_err();

        assert!(err.to_string().contains("simulated flash failure"));
        assert!(!manager.is_role_paused(WorkerRole::WorkerB).await);
    }
}
