use spreadmine_device::discovery::WorkerRole;
use spreadmine_device::manager::{
    DeviceEvent, DeviceTelemetry, DualEsp32Manager, RAW_LOG_TAIL_LIMIT,
};
use spreadmine_device::provisioner::NerdMinerConfig;
use std::path::Path;

#[tokio::test]
async fn test_manager_initial_state() {
    let manager = DualEsp32Manager::new();
    let snapshot = manager.get_snapshot().await;

    assert_eq!(snapshot.combined_hashrate_khs, 0.0);
    assert_eq!(snapshot.total_shares, 0);
    assert_eq!(snapshot.total_khashes, 0);
    assert!(!snapshot.any_connected);
    assert!(!snapshot.both_connected);
    assert!(snapshot.worker_a.is_none());
    assert!(snapshot.worker_b.is_none());
}

#[tokio::test]
async fn test_usb_reconnect_does_not_count_the_same_hashes_twice() {
    let manager = DualEsp32Manager::new();
    manager
        .register_device(WorkerRole::WorkerA, "COM_MOCK", "")
        .await;
    manager
        .feed_line(
            WorkerRole::WorkerA,
            ">>> Completed 3 share(s), 1000 Khashes, avg. hashrate 211.50 KH/s",
        )
        .await;
    manager.mark_disconnected(WorkerRole::WorkerA).await;
    manager
        .register_device(WorkerRole::WorkerA, "COM_MOCK", "")
        .await;
    manager
        .feed_line(
            WorkerRole::WorkerA,
            ">>> Completed 4 share(s), 1500 Khashes, avg. hashrate 211.50 KH/s",
        )
        .await;
    let snapshot = manager.get_snapshot().await;
    assert_eq!(snapshot.total_khashes, 1500);
    assert_eq!(snapshot.total_shares, 4);
}

#[tokio::test]
async fn test_manager_feed_worker_a_telemetry() {
    let manager = DualEsp32Manager::new();
    let mut rx = manager.subscribe();

    manager
        .register_device(WorkerRole::WorkerA, "COM5", "98:C3:77:46:10:60")
        .await;

    manager
        .feed_line(
            WorkerRole::WorkerA,
            ">>> Completed 4 share(s), 12500 Khashes, avg. hashrate 211.50 KH/s",
        )
        .await;

    let snapshot = manager.get_snapshot().await;
    assert!(snapshot.any_connected);
    assert!(!snapshot.both_connected);

    let worker_a = snapshot.worker_a.expect("Worker A should be present");
    assert_eq!(worker_a.role, WorkerRole::WorkerA);
    assert_eq!(worker_a.port_name, "COM5");
    assert_eq!(worker_a.mac_address, "98:C3:77:46:10:60");
    assert!(worker_a.connected);
    assert_eq!(worker_a.stats.shares, 4);
    assert_eq!(worker_a.stats.khashes, 12500);
    assert_eq!(worker_a.stats.hashrate_khs, 211.50);
    assert_eq!(snapshot.combined_hashrate_khs, 211.50);
    assert_eq!(snapshot.total_shares, 4);
    assert_eq!(snapshot.total_khashes, 12500);

    // Verify broadcast event
    let event = rx.try_recv().expect("Should have received event");
    match event {
        DeviceEvent::DeviceConnected { role, port, mac } => {
            assert_eq!(role, WorkerRole::WorkerA);
            assert_eq!(port, "COM5");
            assert_eq!(mac, "98:C3:77:46:10:60");
        }
        _ => panic!("Expected DeviceConnected event, got {:?}", event),
    }

    let event2 = rx.try_recv().expect("Should have received telemetry event");
    match event2 {
        DeviceEvent::TelemetryUpdated {
            role,
            hashrate_khs,
            shares,
        } => {
            assert_eq!(role, WorkerRole::WorkerA);
            assert_eq!(hashrate_khs, 211.50);
            assert_eq!(shares, 4);
        }
        _ => panic!("Expected TelemetryUpdated event, got {:?}", event2),
    }
}

#[tokio::test]
async fn test_manager_combined_cluster_snapshot() {
    let manager = DualEsp32Manager::new();

    manager
        .register_device(WorkerRole::WorkerA, "COM5", "98:C3:77:46:10:60")
        .await;
    manager
        .register_device(WorkerRole::WorkerB, "COM6", "98:C3:77:45:B3:C0")
        .await;

    manager
        .feed_line(
            WorkerRole::WorkerA,
            ">>> Completed 10 share(s), 20000 Khashes, avg. hashrate 211.00 KH/s",
        )
        .await;
    manager
        .feed_line(
            WorkerRole::WorkerB,
            ">>> Completed 15 share(s), 30000 Khashes, avg. hashrate 262.50 KH/s",
        )
        .await;

    let snapshot = manager.get_snapshot().await;
    assert!(snapshot.any_connected);
    assert!(snapshot.both_connected);
    assert!((snapshot.combined_hashrate_khs - 473.50).abs() < 0.001);
    assert_eq!(snapshot.total_shares, 25);
    assert_eq!(snapshot.total_khashes, 50000);
}

#[tokio::test]
async fn test_manager_disconnect_handling() {
    let manager = DualEsp32Manager::new();
    let mut rx = manager.subscribe();

    manager
        .register_device(WorkerRole::WorkerA, "COM5", "98:C3:77:46:10:60")
        .await;
    manager
        .feed_line(
            WorkerRole::WorkerA,
            ">>> Completed 5 share(s), 10000 Khashes, avg. hashrate 200.00 KH/s",
        )
        .await;

    let _ = rx.try_recv(); // DeviceConnected
    let _ = rx.try_recv(); // TelemetryUpdated

    manager.mark_disconnected(WorkerRole::WorkerA).await;

    let snapshot = manager.get_snapshot().await;
    let worker_a = snapshot.worker_a.expect("Worker A present");
    assert!(!worker_a.connected);
    assert_eq!(snapshot.combined_hashrate_khs, 0.0);
    assert!(!snapshot.any_connected);

    let event = rx
        .try_recv()
        .expect("Should have received disconnect event");
    match event {
        DeviceEvent::DeviceDisconnected { role, port } => {
            assert_eq!(role, WorkerRole::WorkerA);
            assert_eq!(port, "COM5");
        }
        _ => panic!("Expected DeviceDisconnected, got {:?}", event),
    }
}

#[tokio::test]
async fn test_manager_special_events() {
    let manager = DualEsp32Manager::new();
    let mut rx = manager.subscribe();

    manager
        .register_device(WorkerRole::WorkerB, "COM6", "98:C3:77:45:B3:C0")
        .await;
    let _ = rx.try_recv(); // DeviceConnected

    // Feed diff share
    manager
        .feed_line(WorkerRole::WorkerB, "   - Current diff share: 0.00041235")
        .await;
    let event = rx.try_recv().expect("Should receive share found event");
    match event {
        DeviceEvent::ShareFound { role, diff } => {
            assert_eq!(role, WorkerRole::WorkerB);
            assert!((diff - 0.00041235).abs() < 1e-7);
        }
        _ => panic!("Expected ShareFound, got {:?}", event),
    }

    // Feed block found
    manager
        .feed_line(WorkerRole::WorkerB, "CONGRATULATIONS! Valid block found")
        .await;
    let event2 = rx.try_recv().expect("Should receive block found event");
    match event2 {
        DeviceEvent::ValidBlockFound { role } => {
            assert_eq!(role, WorkerRole::WorkerB);
        }
        _ => panic!("Expected ValidBlockFound, got {:?}", event2),
    }
}

#[tokio::test]
async fn test_manager_raw_log_tail_and_broadcast() {
    let manager = DualEsp32Manager::new();
    let mut rx = manager.subscribe();

    manager
        .register_device(WorkerRole::WorkerA, "COM_MOCK_1", "98:C3:77:46:10:60")
        .await;
    let _ = rx.try_recv(); // DeviceConnected

    for i in 1..=25 {
        let line = format!("Boot log line {}", i);
        manager.feed_line(WorkerRole::WorkerA, &line).await;

        let ev = rx.try_recv().expect("Expected RawLog broadcast");
        assert_eq!(
            ev,
            DeviceEvent::RawLog {
                role: WorkerRole::WorkerA,
                line
            }
        );
    }

    let snap = manager.get_snapshot().await;
    let worker_a = snap.worker_a.expect("Worker A exists");
    assert_eq!(worker_a.raw_log_tail.len(), RAW_LOG_TAIL_LIMIT);
    assert_eq!(worker_a.raw_log_tail[0], "Boot log line 6");
    assert_eq!(worker_a.raw_log_tail[19], "Boot log line 25");
}

#[tokio::test]
async fn test_manager_session_totals_and_metadata_across_reconnect() {
    let manager = DualEsp32Manager::new();
    manager
        .register_device(WorkerRole::WorkerA, "COM_MOCK_1", "98:C3:77:46:10:60")
        .await;

    manager
        .feed_line(WorkerRole::WorkerA, "NerdMiner v2 starting......")
        .await;
    manager.feed_line(WorkerRole::WorkerA, "V1.8.3").await;
    manager
        .feed_line(WorkerRole::WorkerA, "PoolString: pool.nerdminer.io")
        .await;
    manager
        .feed_line(WorkerRole::WorkerA, "portNumber: 3333")
        .await;
    manager
        .feed_line(
            WorkerRole::WorkerA,
            "btcString: 1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69",
        )
        .await;

    manager
        .feed_line(
            WorkerRole::WorkerA,
            ">>> Completed 3 share(s), 1000 Khashes, avg. hashrate 200.00 KH/s",
        )
        .await;
    manager
        .feed_line(
            WorkerRole::WorkerA,
            ">>> Completed 5 share(s), 2500 Khashes, avg. hashrate 210.00 KH/s",
        )
        .await;

    manager
        .set_device_assignment(
            WorkerRole::WorkerA,
            "eusolo.ckpool.org",
            3333,
            "Solo",
            "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa",
        )
        .await;

    // Simulate disconnect and reconnect after reset
    manager.mark_disconnected(WorkerRole::WorkerA).await;
    manager
        .register_device(WorkerRole::WorkerA, "COM_MOCK_1", "98:C3:77:46:10:60")
        .await;
    manager
        .feed_line(
            WorkerRole::WorkerA,
            ">>> Completed 2 share(s), 600 Khashes, avg. hashrate 205.00 KH/s",
        )
        .await;

    let snap = manager.get_snapshot().await;
    let worker_a = snap.worker_a.expect("Worker A exists");
    assert_eq!(worker_a.total_session_shares, 7);
    assert_eq!(worker_a.total_session_khashes, 3100);
    assert_eq!(worker_a.stats.shares, 2);
    assert_eq!(worker_a.stats.khashes, 600);
    assert_eq!(worker_a.assigned_pool, "eusolo.ckpool.org");
    assert_eq!(worker_a.assigned_port, 3333);
    assert_eq!(worker_a.assigned_mode, "Solo");
    assert_eq!(worker_a.btc_address, "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa");
    assert_eq!(worker_a.firmware_version, "V1.8.3");
    assert_eq!(snap.total_shares, 7);
    assert_eq!(snap.total_khashes, 3100);
}

#[tokio::test]
async fn test_manager_pause_resume_and_telemetry_constructor() {
    let telemetry = DeviceTelemetry::new(
        WorkerRole::WorkerB,
        "COM_MOCK_2".to_string(),
        "98:C3:77:45:B3:C0".to_string(),
    );
    assert_eq!(telemetry.assigned_pool, "");
    assert_eq!(telemetry.assigned_port, 0);
    assert_eq!(telemetry.assigned_mode, "");
    assert_eq!(telemetry.btc_address, "");
    assert_eq!(telemetry.firmware_version, "");
    assert_eq!(telemetry.total_session_khashes, 0);
    assert_eq!(telemetry.total_session_shares, 0);
    assert!(telemetry.raw_log_tail.is_empty());

    let manager = DualEsp32Manager::new();
    assert!(!manager.is_role_paused(WorkerRole::WorkerA).await);
    manager.pause_role(WorkerRole::WorkerA).await;
    assert!(manager.is_role_paused(WorkerRole::WorkerA).await);
    manager.resume_role(WorkerRole::WorkerA).await;
    assert!(!manager.is_role_paused(WorkerRole::WorkerA).await);

    // Reject missing firmware path cleanly without touching any serial port
    let err = manager
        .provision_device(
            WorkerRole::WorkerA,
            NerdMinerConfig::default(),
            "Solo",
            true,
            Some(Path::new("nonexistent_nerdminer_image_12345.bin")),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not found"));
}
