//! Read-only, bounded telemetry sample. Never writes firmware or mining configuration.
use spreadmine_device::DualEsp32Manager;
use std::{sync::Arc, time::Duration};

#[tokio::main]
async fn main() {
    let manager = Arc::new(DualEsp32Manager::new());
    Arc::clone(&manager).start_auto_discovery().await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    let snapshot = manager.get_snapshot().await;
    for device in [snapshot.worker_a, snapshot.worker_b].into_iter().flatten() {
        // Do not print raw boot output: it may contain Wi-Fi credentials.
        println!("{:?} {} connected={} rate={:.2}kH/s shares={} jobs={} pool_connected={} wifi={} temperature={:?} pool={}:{}",
            device.role, device.port_name, device.connected, device.stats.hashrate_khs,
            device.stats.shares, device.stats.block_templates, device.stats.is_connected,
            device.stats.is_wifi_connected, device.stats.temperature,
            device.assigned_pool, device.assigned_port);
    }
}
