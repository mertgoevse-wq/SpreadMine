use spreadmine_device::parser::{
    LogLineBuffer, NerdMinerEvent, NerdMinerParser, NerdMinerStats, StatusFlags,
};

#[test]
fn test_parse_mining_telemetry_line() {
    let line = ">>> Completed 4 share(s), 12500 Khashes, avg. hashrate 58.32 KH/s";
    let event = NerdMinerParser::parse_line(line);
    match event {
        NerdMinerEvent::MiningTelemetry {
            shares,
            khashes,
            hashrate_khs,
        } => {
            assert_eq!(shares, 4);
            assert_eq!(khashes, 12500);
            assert!((hashrate_khs - 58.32).abs() < 1e-4);
        }
        other => panic!("Unexpected event: {:?}", other),
    }
}

#[test]
fn test_parse_extended_telemetry_lines() {
    assert_eq!(
        NerdMinerParser::parse_line(">>> Valid blocks: 0"),
        NerdMinerEvent::ValidBlocks(0)
    );
    assert_eq!(
        NerdMinerParser::parse_line(">>> Block templates: 42"),
        NerdMinerEvent::BlockTemplates(42)
    );
    assert_eq!(
        NerdMinerParser::parse_line(">>> Best difficulty: 1.25k"),
        NerdMinerEvent::BestDifficulty("1.25k".to_string())
    );
    assert_eq!(
        NerdMinerParser::parse_line(">>> 32Bit shares: 7"),
        NerdMinerEvent::Shares32Bit(7)
    );
    match NerdMinerParser::parse_line(">>> Temperature: 49") {
        NerdMinerEvent::Temperature(temp) => assert!((temp - 49.0).abs() < 1e-2),
        other => panic!("Unexpected event: {:?}", other),
    }
    assert_eq!(
        NerdMinerParser::parse_line(">>> Total MHashes: 15"),
        NerdMinerEvent::TotalMHashes(15)
    );
    assert_eq!(
        NerdMinerParser::parse_line(">>> Time mining: 1  04:12:30"),
        NerdMinerEvent::TimeMining("1  04:12:30".to_string())
    );
}

#[test]
fn test_parse_miner_status_line() {
    let line = ">>> [i] Miner: newJob>true / inRun>true) - Client: connected>true / subscribed>true / wificonnected>true";
    let event = NerdMinerParser::parse_line(line);
    match event {
        NerdMinerEvent::MinerStatus(StatusFlags {
            new_job,
            in_run,
            connected,
            subscribed,
            wifi_connected,
        }) => {
            assert!(new_job);
            assert!(in_run);
            assert!(connected);
            assert!(subscribed);
            assert!(wifi_connected);
        }
        other => panic!("Unexpected event: {:?}", other),
    }

    let line_disconnected = ">>> [i] Miner: newJob>false / inRun>false) - Client: connected>false / subscribed>false / wificonnected>true";
    let event_disc = NerdMinerParser::parse_line(line_disconnected);
    match event_disc {
        NerdMinerEvent::MinerStatus(flags) => {
            assert!(!flags.new_job);
            assert!(!flags.in_run);
            assert!(!flags.connected);
            assert!(!flags.subscribed);
            assert!(flags.wifi_connected);
        }
        other => panic!("Unexpected event: {:?}", other),
    }
}

#[test]
fn test_parse_share_submission_lines() {
    let diff_line = "   - Current diff share: 0.000412356789";
    match NerdMinerParser::parse_line(diff_line) {
        NerdMinerEvent::CurrentDiffShare(diff) => {
            assert!((diff - 0.000412356789).abs() < 1e-9);
        }
        other => panic!("Unexpected event: {:?}", other),
    }

    let pool_diff_line = "   - Current pool diff : 0.000100000000";
    match NerdMinerParser::parse_line(pool_diff_line) {
        NerdMinerEvent::CurrentPoolDiff(diff) => {
            assert!((diff - 0.0001).abs() < 1e-9);
        }
        other => panic!("Unexpected event: {:?}", other),
    }

    let tx_line = "   - TX SHARE: 0000000000000000000123456789abcdef";
    assert_eq!(
        NerdMinerParser::parse_line(tx_line),
        NerdMinerEvent::TxShare("0000000000000000000123456789abcdef".to_string())
    );
}

#[test]
fn test_parse_special_events() {
    assert_eq!(
        NerdMinerParser::parse_line("CONGRATULATIONS! Valid block found"),
        NerdMinerEvent::ValidBlockFound
    );

    assert_eq!(
        NerdMinerParser::parse_line("Refuse submition 21"),
        NerdMinerEvent::SubmitionRefused(21)
    );
}

#[test]
fn test_stats_aggregation() {
    let mut stats = NerdMinerStats::default();

    stats.apply_event(&NerdMinerEvent::MiningTelemetry {
        shares: 5,
        khashes: 20000,
        hashrate_khs: 55.4,
    });
    stats.apply_event(&NerdMinerEvent::Temperature(51.0));
    stats.apply_event(&NerdMinerEvent::BestDifficulty("3.4k".to_string()));
    stats.apply_event(&NerdMinerEvent::MinerStatus(StatusFlags {
        new_job: true,
        in_run: true,
        connected: true,
        subscribed: true,
        wifi_connected: true,
    }));
    stats.apply_event(&NerdMinerEvent::CurrentDiffShare(0.0005));

    assert_eq!(stats.shares, 5);
    assert_eq!(stats.khashes, 20000);
    assert!((stats.hashrate_khs - 55.4).abs() < 1e-4);
    assert_eq!(stats.temperature, Some(51.0));
    assert_eq!(stats.best_difficulty, "3.4k");
    assert!(stats.is_connected);
    assert!(stats.is_subscribed);
    assert!(stats.is_wifi_connected);
    assert_eq!(stats.last_diff_share, Some(0.0005));
}

#[test]
fn test_log_line_buffer_chunks() {
    let mut buffer = LogLineBuffer::new();

    // Push partial chunk
    let lines1 = buffer.push_bytes(b">>> Completed 1 share(s), 500");
    assert!(lines1.is_empty());

    // Push remainder of first line and start of second
    let lines2 = buffer.push_bytes(b" Khashes, avg. hashrate 50.00 KH/s\r\n>>> Valid ");
    assert_eq!(lines2.len(), 1);
    assert_eq!(
        lines2[0],
        ">>> Completed 1 share(s), 500 Khashes, avg. hashrate 50.00 KH/s"
    );

    // Push end of second line
    let lines3 = buffer.push_bytes(b"blocks: 0\n");
    assert_eq!(lines3.len(), 1);
    assert_eq!(lines3[0], ">>> Valid blocks: 0");
}

#[test]
fn noisy_serial_line_is_bounded_and_parsing_recovers() {
    let mut buffer = LogLineBuffer::new();
    assert!(buffer
        .push_bytes(&vec![b'x'; LogLineBuffer::MAX_LINE_BYTES + 1])
        .is_empty());
    assert_eq!(
        buffer.push_bytes(b"next line\n"),
        vec!["next line".to_string()]
    );
}
