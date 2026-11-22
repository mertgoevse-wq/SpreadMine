use spreadmine_cli::dashboard::{format_difficulty, format_hashrate, format_uptime, DashboardState, ThreadMetric};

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
    assert!(rendered.contains("SpreadMine"), "Should contain SpreadMine title");
    assert!(rendered.contains("1.25 MH/s"), "Should contain current hashrate");
    assert!(rendered.contains("job_test_42"), "Should contain job id");
    assert!(rendered.contains("AVX2 + SHA-NI"), "Should contain CPU tier");
    assert!(rendered.contains("ONLINE"), "Should indicate stratum connected status");
    assert!(rendered.contains("Shares: 12"), "Should contain accepted shares count");
}
