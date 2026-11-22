use spreadmine_cli::coordinator::{
    reconstruct_stratum_header, sha256d_bytes, CoordinatorConfig, MiningCoordinator,
};
use spreadmine_engine::sha256d::WorkUnit;
use spreadmine_engine::target::Target;
use spreadmine_stratum::client::StratumEvent;
use spreadmine_stratum::protocol::MiningNotify;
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
    assert!(
        !shares.is_empty(),
        "Expected at least one share found with Target::max()"
    );
    assert_eq!(shares[0].job_id, "test_job_1");
    assert!(!shares[0].extranonce2.is_empty());
    assert_eq!(shares[0].ntime, "00000000");

    coordinator.update_metrics(0.15);
    let state = coordinator.dashboard_state();
    assert!(state.total_hashes > 0);
    assert!(state.current_hashrate > 0.0);
    assert!(state.best_difficulty > 0.0);

    coordinator.stop();
}

#[test]
fn test_stratum_header_reconstruction_word_swap_and_merkle() {
    let notify = MiningNotify {
        job_id: "job_vec_1".to_string(),
        // 8 words of 4 bytes each
        prev_hash: "00112233445566778899aabbccddeeff0123456789abcdef00000000ffffffff"
            .to_string(),
        coinbase1: "010000000100".to_string(),
        coinbase2: "ffffffff".to_string(),
        merkle_branch: vec![
            "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
        ],
        version: "20000000".to_string(),
        nbits: "1d00ffff".to_string(),
        ntime: "65432100".to_string(),
        clean_jobs: true,
    };

    let header = reconstruct_stratum_header(&notify, "deadbeef", "00000001").unwrap();

    // Version LE: 0x20000000 -> [0x00, 0x00, 0x00, 0x20]
    assert_eq!(&header[0..4], &[0x00, 0x00, 0x00, 0x20]);
    // prev_hash first two 4-byte word swaps
    assert_eq!(&header[4..8], &[0x33, 0x22, 0x11, 0x00]);
    assert_eq!(&header[8..12], &[0x77, 0x66, 0x55, 0x44]);
    assert_eq!(&header[32..36], &[0xff, 0xff, 0xff, 0xff]);
    // Expected merkle root: sha256d(sha256d(coinbase) || branch[0])
    let cb = hex::decode("010000000100deadbeef00000001ffffffff").unwrap();
    let cb_hash = sha256d_bytes(&cb);
    let mut pair = [0u8; 64];
    pair[..32].copy_from_slice(&cb_hash);
    pair[32..].copy_from_slice(&[0x11u8; 32]);
    let expected_merkle = sha256d_bytes(&pair);
    assert_eq!(&header[36..68], &expected_merkle);
    // ntime LE: 0x65432100 -> [0x00, 0x21, 0x43, 0x65]
    assert_eq!(&header[68..72], &[0x00, 0x21, 0x43, 0x65]);
    // nbits LE: 0x1d00ffff -> [0xff, 0xff, 0x00, 0x1d]
    assert_eq!(&header[72..76], &[0xff, 0xff, 0x00, 0x1d]);
    // nonce placeholder
    assert_eq!(&header[76..80], &[0, 0, 0, 0]);
}

#[test]
fn test_coordinator_stratum_job_end_to_end_mining() {
    let config = CoordinatorConfig {
        num_threads: 4,
        chunk_size: 10_000,
        ..Default::default()
    };
    let mut coordinator = MiningCoordinator::new(config);

    coordinator.handle_stratum_event(StratumEvent::Subscribed {
        extranonce1: "08000001".to_string(),
        extranonce2_size: 4,
    });
    // Low difficulty so CPU finds a share quickly
    coordinator.handle_stratum_event(StratumEvent::DifficultyChanged(0.0001));
    assert!((coordinator.dashboard_state().target_difficulty - 0.0001).abs() < 1e-12);

    let notify = MiningNotify {
        job_id: "real_stratum_job".to_string(),
        prev_hash: "0000000000000000000000000000000000000000000000000000000000000000"
            .to_string(),
        coinbase1: "01000000010000000000000000000000000000000000000000000000000000000000000000ffffffff0403010000".to_string(),
        coinbase2: "ffffffff0100f2052a010000001976a914000000000000000000000000000000000000000088ac00000000".to_string(),
        merkle_branch: vec![],
        version: "20000000".to_string(),
        nbits: "1d00ffff".to_string(),
        ntime: "673f1234".to_string(),
        clean_jobs: true,
    };

    coordinator.handle_stratum_event(StratumEvent::NewJob(notify.clone()));
    coordinator.start();

    let mut shares = Vec::new();
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(50));
        shares = coordinator.drain_found_shares();
        if !shares.is_empty() {
            break;
        }
    }
    coordinator.stop();

    assert!(
        !shares.is_empty(),
        "Expected CPU worker to find at least one share at diff 0.0001"
    );
    let share = &shares[0];
    assert_eq!(share.job_id, "real_stratum_job");
    assert_eq!(share.extranonce2.len(), 8);
    assert_eq!(share.ntime, "673f1234");
    assert!(share.difficulty >= 0.0001);

    // Independently reconstruct header + nonce and confirm double-SHA256 matches share.hash!
    let mut header = reconstruct_stratum_header(&notify, "08000001", &share.extranonce2).unwrap();
    header[76..80].copy_from_slice(&share.nonce.to_le_bytes());
    let mut expected_be = sha256d_bytes(&header);
    expected_be.reverse();
    assert_eq!(share.hash, expected_be);
}
