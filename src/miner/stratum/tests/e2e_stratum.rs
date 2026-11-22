use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::time::sleep;

use bitcoin::hashes::Hash;
use bitcoin::{BlockHash, CompactTarget, Target};
use spreadmine_stratum::client::{StratumClient, StratumClientConfig, StratumEvent};
use spreadmine_stratum::server::{
    MiningJob, StratumServer, StratumServerConfig, StratumServerEvent,
};

#[tokio::test]
async fn test_stratum_e2e_connection_and_share_submission() {
    // 1. Setup TCP listener on dynamic port
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind TCP listener");
    let local_addr = listener.local_addr().expect("Failed to get local addr");
    let port = local_addr.port();

    // 2. Initialize StratumServer
    let server_config = StratumServerConfig {
        listen_addr: format!("127.0.0.1:{}", port),
        job_broadcast_interval: 1,
        default_difficulty: 1e-12,
        min_difficulty: 1e-12,
        max_difficulty: 1e-12,
        ..Default::default()
    };
    let (server, mut server_rx) = StratumServer::new(server_config);
    let server = std::sync::Arc::new(server);

    // Set a test mining job on the server
    let test_job = MiningJob {
        job_id: "job_alpha_01".to_string(),
        prev_hash: BlockHash::all_zeros(),
        coinbase1:
            "01000000010000000000000000000000000000000000000000000000000000000000000000ffffffff"
                .to_string(),
        coinbase2: "ffffffff0100f2052a01000000434104".to_string(),
        merkle_branch: vec![],
        version: 2,
        nbits: CompactTarget::from_consensus(0x1d00ffff),
        ntime: 0x495fab29,
        clean_jobs: true,
        target: Target::MAX,
        created_at: Instant::now(),
    };
    server.set_job(test_job).await;

    // Run server in background task
    let server_handle = {
        let server = server.clone();
        tokio::spawn(async move {
            let _ = server.start_with_listener(listener).await;
        })
    };

    // 3. Initialize StratumClient
    let client_config = StratumClientConfig {
        host: "127.0.0.1".to_string(),
        port,
        worker: "test_miner.worker1".to_string(),
        password: "x".to_string(),
        read_timeout_secs: 5,
        ..Default::default()
    };
    let (client, mut client_rx) = StratumClient::new(client_config);
    let client = std::sync::Arc::new(client);

    let client_handle = {
        let client = client.clone();
        tokio::spawn(async move {
            let _ = client.start().await;
        })
    };

    // 4. Verify client connection and job receipt
    let mut connected = false;
    let mut job_received = false;

    let timeout_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < timeout_deadline {
        tokio::select! {
            event = client_rx.recv() => {
                match event {
                    Some(StratumEvent::Connected) => {
                        connected = true;
                    }
                    Some(StratumEvent::NewJob(job)) => {
                        assert_eq!(job.job_id, "job_alpha_01");
                        job_received = true;
                    }
                    None => {
                        break;
                    }
                    _ => {}
                }
                if connected && job_received {
                    break;
                }
            }
            _ = sleep(Duration::from_millis(50)) => {}
        }
    }

    assert!(
        connected,
        "Client should successfully connect and authorize"
    );
    assert!(job_received, "Client should receive the mining job");

    // Verify extranonce assignments
    let extranonce1 = client.extranonce1().await;
    assert!(
        extranonce1.is_some(),
        "Extranonce1 should be set after subscription"
    );
    let extranonce2_size = client.extranonce2_size().await;
    assert_eq!(
        extranonce2_size,
        Some(4),
        "Extranonce2 size should be 4 bytes"
    );

    // 5. Submit valid share
    let submit_res = client
        .submit_share(
            "job_alpha_01".to_string(),
            "00000001".to_string(),
            "495fab29".to_string(),
            "00001337".to_string(),
        )
        .await;

    assert!(
        submit_res.is_ok(),
        "Share submission should succeed: {:?}",
        submit_res.err()
    );

    // 6. Verify server received and validated the share
    let mut server_share_received = false;
    let server_timeout = Instant::now() + Duration::from_secs(2);
    while Instant::now() < server_timeout {
        if let Ok(Some(StratumServerEvent::ShareSubmitted { job_id, valid, .. })) =
            tokio::time::timeout(Duration::from_millis(100), server_rx.recv()).await
        {
            assert_eq!(job_id, "job_alpha_01");
            assert!(valid, "Submitted share should be valid");
            server_share_received = true;
            break;
        }
    }
    assert!(
        server_share_received,
        "Server should have emitted ShareSubmitted event"
    );

    // 7. Graceful shutdown
    client.stop().await;
    server.stop().await;

    client_handle.abort();
    server_handle.abort();
}
