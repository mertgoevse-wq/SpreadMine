use spreadmine_cli::coordinator::{CoordinatorConfig, MiningCoordinator};
use spreadmine_engine::sha256d::WorkUnit;
use spreadmine_engine::target::Target;
use spreadmine_stratum::client::StratumEvent;
use std::time::Duration;

#[test]
fn test_coordinator_initialization() {
    let config = CoordinatorConfig {
        num_threads: 2,
        chunk_size: 10_000,
        ..Default::default()
    };
    let coordinator = MiningCoordinator::new(config);
    let state = coordinator.dashboard_state();

    assert_eq!(state.active_threads, 2);
    assert_eq!(state.thread_metrics.len(), 2);
    assert_eq!(state.total_hashes, 0);
    assert!(!state.stratum_connected);
}

#[test]
fn test_coordinator_stratum_event_handling() {
    let config = CoordinatorConfig {
        num_threads: 1,
        chunk_size: 10_000,
        ..Default::default()
    };
    let mut coordinator = MiningCoordinator::new(config);

    coordinator.handle_stratum_event(StratumEvent::Connected);
    assert!(coordinator.dashboard_state().stratum_connected);

    coordinator.handle_stratum_event(StratumEvent::ShareAccepted {
        job_id: "job1".to_string(),
        nonce: "00000001".to_string(),
    });
    assert_eq!(coordinator.dashboard_state().shares_accepted, 1);

    coordinator.handle_stratum_event(StratumEvent::ShareRejected {
        job_id: "job1".to_string(),
        nonce: "00000002".to_string(),
        reason: "Low difficulty".to_string(),
    });
    assert_eq!(coordinator.dashboard_state().shares_rejected, 1);

    coordinator.handle_stratum_event(StratumEvent::Disconnected("Connection reset".to_string()));
    assert!(!coordinator.dashboard_state().stratum_connected);
}

#[test]
fn test_coordinator_mining_and_share_finding() {
    let config = CoordinatorConfig {
        num_threads: 2,
        chunk_size: 5_000,
        ..Default::default()
    };
    let mut coordinator = MiningCoordinator::new(config);

    // Header with all-ones target so any calculated hash meets target for testing
    let header = [0u8; 80];
    let work = WorkUnit::new(&header, Target::from_bytes([0xff; 32]));

    coordinator.set_work(work, "test_job_1".to_string());
    coordinator.start();

    // Wait a brief moment for workers to mine
    std::thread::sleep(Duration::from_millis(150));

    // Poll for found shares
    let shares = coordinator.drain_found_shares();
    assert!(!shares.is_empty(), "Expected at least one share found with Target::max()");
    assert_eq!(shares[0].job_id, "test_job_1");

    coordinator.update_metrics(0.15);
    let state = coordinator.dashboard_state();
    assert!(state.total_hashes > 0);
    assert!(state.current_hashrate > 0.0);

    coordinator.stop();
}
