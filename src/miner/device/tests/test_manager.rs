use spreadmine_device::discovery::WorkerRole;
use spreadmine_device::manager::{DeviceEvent, DualEsp32Manager};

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

    let event = rx.try_recv().expect("Should have received disconnect event");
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
