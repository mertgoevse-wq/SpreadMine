use spreadmine_cli::dashboard::{
    format_difficulty, format_hashrate, format_uptime, ClusterStrategy, DashboardState, MiningMode,
    ThreadMetric, ViewMode,
};

#[test]
fn test_format_hashrate() {
    assert_eq!(format_hashrate(500.0), "500.00 H/s");
    assert_eq!(format_hashrate(1_500.0), "1.50 kH/s");
    assert_eq!(format_hashrate(1_500_000.0), "1.50 MH/s");
    assert_eq!(format_hashrate(2_500_000_000.0), "2.50 GH/s");
}

#[test]
fn test_format_uptime() {
    assert_eq!(format_uptime(0), "00:00:00");
    assert_eq!(format_uptime(59), "00:00:59");
    assert_eq!(format_uptime(65), "00:01:05");
    assert_eq!(format_uptime(3661), "01:01:01");
}

#[test]
fn test_format_difficulty() {
    assert_eq!(format_difficulty(1.0), "1.00");
    assert_eq!(format_difficulty(1234.56), "1.23k");
    assert_eq!(format_difficulty(2_500_000.0), "2.50M");
}

#[test]
fn test_dashboard_render_contains_key_elements() {
    let state = DashboardState {
        total_hashes: 4_500_000,
        current_hashrate: 1_250_000.0,
        active_threads: 4,
        cpu_tier: "AVX2 + SHA-NI",
        stratum_connected: true,
        stratum_url: "127.0.0.1:3333".to_string(),
        current_job_id: "job_test_42".to_string(),
        shares_accepted: 12,
        shares_rejected: 0,
        thread_metrics: vec![
            ThreadMetric {
                id: 0,
                is_p_core: true,
                hashes: 1_200_000,
                hashrate: 312_500.0,
            },
            ThreadMetric {
                id: 1,
                is_p_core: true,
                hashes: 1_100_000,
                hashrate: 312_500.0,
            },
        ],
        ..Default::default()
    };

    let rendered = state.render_to_string();
    assert!(
        rendered.contains("SpreadMine"),
        "Should contain SpreadMine title"
    );
    assert!(
        rendered.contains("1.25 MH/s"),
        "Should contain current hashrate"
    );
    assert!(rendered.contains("job_test_42"), "Should contain job id");
    assert!(
        rendered.contains("AVX2 + SHA-NI"),
        "Should contain CPU tier"
    );
    assert!(
        rendered.contains("ONLINE"),
        "Should indicate stratum connected status"
    );
    assert!(
        rendered.contains("Shares: 12"),
        "Should contain accepted shares count"
    );
}

#[test]
fn test_dashboard_render_with_esp32_telemetry() {
    use spreadmine_device::{DeviceTelemetry, DualEsp32Snapshot, NerdMinerStats, WorkerRole};

    let mut worker_a = DeviceTelemetry::new(
        WorkerRole::WorkerA,
        "COM5".to_string(),
        "98:C3:77:46:10:60".to_string(),
    );
    worker_a.stats = NerdMinerStats {
        shares: 12,
        khashes: 1840,
        hashrate_khs: 55.40,
        temperature: Some(42.5),
        total_mhashes: 1840,
        time_mining: "01:23:45".to_string(),
        ..Default::default()
    };
    worker_a.assigned_mode = "Solo".to_string();
    worker_a.assigned_pool = "pool.nerdminer.io".to_string();
    worker_a.assigned_port = 3333;

    let mut worker_b = DeviceTelemetry::new(
        WorkerRole::WorkerB,
        "COM6".to_string(),
        "98:C3:77:45:B3:C0".to_string(),
    );
    worker_b.stats = NerdMinerStats {
        shares: 8,
        khashes: 1220,
        hashrate_khs: 56.10,
        temperature: Some(41.8),
        total_mhashes: 1220,
        time_mining: "00:54:12".to_string(),
        ..Default::default()
    };
    worker_b.assigned_mode = "Pool".to_string();
    worker_b.assigned_pool = "public-pool.io".to_string();
    worker_b.assigned_port = 21496;

    let snapshot = DualEsp32Snapshot {
        worker_a: Some(worker_a),
        worker_b: Some(worker_b),
        combined_hashrate_khs: 111.50,
        total_shares: 20,
        total_khashes: 3060,
        any_connected: true,
        both_connected: true,
    };

    let state = DashboardState {
        esp32_snapshot: Some(snapshot),
        ..Default::default()
    };

    let rendered = state.render_to_string();
    assert!(
        rendered.contains("ESP32-C3 Hardware Accelerators"),
        "Should contain ESP32 section"
    );
    assert!(
        rendered.contains("Worker A (COM5)"),
        "Should contain Worker A info"
    );
    assert!(
        rendered.contains("Worker B (COM6)"),
        "Should contain Worker B info"
    );
    assert!(
        rendered.contains("55.40 kH/s"),
        "Should contain Worker A hashrate"
    );
    assert!(
        rendered.contains("56.10 kH/s"),
        "Should contain Worker B hashrate"
    );
    assert!(
        rendered.contains("111.50 kH/s"),
        "Should contain combined hashrate"
    );
    assert!(
        rendered.contains("42.5°C"),
        "Should contain Worker A temperature"
    );
    assert!(
        rendered.contains("NerdMiner v2"),
        "Should indicate NerdMiner firmware"
    );
    assert!(
        rendered.contains("Solo"),
        "Should display Worker A mode tag"
    );
    assert!(
        rendered.contains("Pool"),
        "Should display Worker B mode tag"
    );
}

#[test]
fn test_view_mode_and_mining_mode_toggle() {
    let mut state = DashboardState::default();
    assert_eq!(state.view_mode, ViewMode::Simple);
    assert_eq!(state.mining_mode, MiningMode::Pool);

    state.toggle_view_mode();
    assert_eq!(state.view_mode, ViewMode::Professional);

    state.toggle_view_mode();
    assert_eq!(state.view_mode, ViewMode::Simple);

    state.toggle_mining_mode();
    assert_eq!(state.mining_mode, MiningMode::Solo);

    state.toggle_mining_mode();
    assert_eq!(state.mining_mode, MiningMode::Pool);
}

#[test]
fn test_simple_view_rendering() {
    let state = DashboardState {
        view_mode: ViewMode::Simple,
        mining_mode: MiningMode::Pool,
        wallet_address: "1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69".to_string(),
        current_hashrate: 1_250_000.0,
        shares_accepted: 42,
        stratum_connected: true,
        ..Default::default()
    };

    let rendered = state.render_to_string();
    assert!(
        rendered.contains("EINFACHE ANSICHT"),
        "Should indicate Simple View in header"
    );
    assert!(
        rendered.contains("1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69"),
        "Should display Bitcoin wallet address"
    );
    assert!(
        rendered.contains("POOL-MINING"),
        "Should display current mining mode"
    );
    assert!(rendered.contains("1.25 MH/s"), "Should show total hashrate");
    assert!(rendered.contains("42"), "Should show accepted shares");
    assert!(
        rendered.contains("[V]"),
        "Should show view toggle shortcut hint"
    );
    assert!(
        rendered.contains("[M]"),
        "Should show mining mode shortcut hint"
    );
}

#[test]
fn test_professional_view_rendering() {
    let state = DashboardState {
        view_mode: ViewMode::Professional,
        mining_mode: MiningMode::Solo,
        wallet_address: "1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69".to_string(),
        current_hashrate: 2_500_000.0,
        cpu_tier: "Intel SHA-NI",
        target_difficulty: 1.0,
        best_difficulty: 1337.0,
        ..Default::default()
    };

    let rendered = state.render_to_string();
    assert!(
        rendered.contains("PROFI-ANSICHT"),
        "Should indicate Professional View in header"
    );
    assert!(
        rendered.contains("SOLO-MINING (Lotterie)"),
        "Should display Solo Mining mode"
    );
    assert!(rendered.contains("Intel SHA-NI"), "Should display CPU tier");
    assert!(rendered.contains("1.34k"), "Should format best difficulty");
    assert!(
        rendered.contains("Block-Chance"),
        "Should display solo block chance metric"
    );
}

#[test]
fn test_cluster_strategy_and_earnings_calculations() {
    assert_eq!(
        ClusterStrategy::HybridSplit.label_de(),
        "1 im Pool + 1 Solo"
    );
    assert_eq!(ClusterStrategy::BothSolo.label_de(), "Beide Solo");
    assert_eq!(ClusterStrategy::BothPool.label_de(), "Beide im Pool");
    assert_eq!(ClusterStrategy::AutoOptimal.label_de(), "Auto-Smart");

    assert_eq!(
        ClusterStrategy::from_str_opt("hybrid"),
        Some(ClusterStrategy::HybridSplit)
    );
    assert_eq!(
        ClusterStrategy::from_str_opt("both_solo"),
        Some(ClusterStrategy::BothSolo)
    );
    assert_eq!(
        ClusterStrategy::from_str_opt("both_pool"),
        Some(ClusterStrategy::BothPool)
    );
    assert_eq!(
        ClusterStrategy::from_str_opt("auto"),
        Some(ClusterStrategy::AutoOptimal)
    );
    assert_eq!(ClusterStrategy::from_str_opt("invalid"), None);

    let mut state = DashboardState {
        current_hashrate: 10_000_000.0, // 10 MH/s
        estimated_earnings_sats: 1_000,
        btc_price_eur: 80_000.0,
        network_hashrate_ehs: 650.0,
        active_solo_endpoint: "eusolo.ckpool.org:3333".to_string(),
        active_pool_endpoint: "public-pool.io:21496".to_string(),
        ..Default::default()
    };

    state.set_cluster_strategy(ClusterStrategy::HybridSplit);
    assert_eq!(state.cluster_strategy, ClusterStrategy::HybridSplit);
    assert_eq!(state.mining_mode, MiningMode::Pool);
    assert_eq!(state.calculate_solo_block_chance_annual(), 0.0);

    state.set_cluster_strategy(ClusterStrategy::BothSolo);
    assert_eq!(state.mining_mode, MiningMode::Solo);
    // A selected Solo strategy alone does not establish active Solo work.
    assert_eq!(state.calculate_solo_block_chance_annual(), 0.0);
    state.stratum_connected = true;

    let summary = state.earnings_summary();
    assert!((summary.estimated_earnings_btc - 0.00001).abs() < 1e-12);
    assert!((summary.estimated_earnings_eur - 0.8).abs() < 1e-9);
    assert!(summary.daily_projection_sats > 0.0);
    let expected_daily_sats = 10_000_000.0 / (650.0 * 1e18) * 144.0 * 3.125 * 100_000_000.0;
    assert!((summary.daily_projection_sats / expected_daily_sats - 1.0).abs() < 1e-12);
    let expected_solo_chance_pct = 10_000_000.0 / (650.0 * 1e18) * 52_560.0 * 100.0;
    assert!((summary.solo_block_chance_annual_pct / expected_solo_chance_pct - 1.0).abs() < 1e-12);
    assert!(summary.solo_expected_value_btc_year > 0.0);
    assert!(summary.solo_expected_value_eur_year > 0.0);
    assert!(summary.solo_odds_one_in_n_year.is_some());
    assert_eq!(summary.estimate_kind, "theoretical_gross");
    assert!(summary.pool_credit_sats.is_none());
    assert!(summary.paid_out_sats.is_none());
    assert!(summary.net_profit_eur.is_none());
}
