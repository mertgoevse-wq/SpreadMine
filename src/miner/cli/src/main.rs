//! SpreadMine CLI - Main Entry Point
//!
//! High-performance Bitcoin mining CLI with dual ESP32-C3 support,
//! Stratum V1 pool/solo mining, live Pool Optimizer, persistent work logging,
//! Web Control Center, and interactive terminal dashboard.

use anyhow::{bail, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use spreadmine_cli::coordinator::{CoordinatorConfig, MiningCoordinator};
use spreadmine_cli::dashboard::ClusterStrategy;
use spreadmine_cli::logger::{SessionWorkDelta, WorkLogger};
use spreadmine_cli::web::{
    start_web_server, ControlCenterState, DEFAULT_BITCOIN_ADDRESS, FALLBACK_POOL_ENDPOINT,
};
use spreadmine_device::{
    discovery::{DeviceDiscovery, WorkerRole},
    manager::{DeviceEvent, DualEsp32Manager},
    provisioner::{flash_full_nerdminer, flash_spiffs_config, NerdMinerConfig},
};
use spreadmine_stratum::client::{StratumClient, StratumClientConfig};
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tracing::{error, info, warn};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

/// CLI argument parser
#[derive(Parser, Debug)]
#[command(
    name = "spreadmine",
    version,
    about = "SpreadMine - High Performance Bitcoin Miner & Dual ESP32 Control Center",
    long_about = None
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

/// Arguments for running the miner and Control Center.
#[derive(Args, Debug, Clone)]
struct RunArgs {
    /// CPU backend: auto supervises configured CPU profiles; sha256 enables legacy Bitcoin hashing
    #[arg(long, value_enum, default_value_t = CpuMode::Auto)]
    cpu_mode: CpuMode,
    /// Legacy SHA-256 worker count (default: half the logical processors, leaving at least two free)
    #[arg(long)]
    threads: Option<usize>,
    /// Stratum pool URL override (omit or pass "auto" for automatic benchmark selection)
    #[arg(short, long)]
    pool: Option<String>,
    /// Worker name suffix for Stratum authorization
    #[arg(short, long, default_value = "spreadmine")]
    worker: String,
    /// Worker password
    #[arg(long, default_value = "x")]
    password: String,
    /// Bitcoin address for solo/pool mining and ESP32 NerdMiner provisioning
    #[arg(long, default_value = DEFAULT_BITCOIN_ADDRESS)]
    address: String,
    /// Force solo mining strategy
    #[arg(long)]
    solo: bool,
    /// Device filter (auto, worker_a, worker_b, both)
    #[arg(short, long, default_value = "both")]
    device: String,
    /// Benchmark mode - run firmware/CPU benchmark
    #[arg(long)]
    benchmark: bool,
    /// Benchmark duration in seconds
    #[arg(long, default_value = "60")]
    bench_duration: u64,
    /// Local HTTP port for the interactive German Web Control Center
    #[arg(long, default_value_t = 8080)]
    web_port: u16,
    /// Cluster mining strategy: auto, hybrid, both_solo, both_pool
    #[arg(long, default_value = "auto")]
    strategy: String,
    /// Auto-configure newly plugged ESP32-C3 devices via NerdMiner SPIFFS/wallet sync
    #[arg(long, default_value_t = false, action = clap::ArgAction::Set)]
    auto_provision: bool,
    /// Optional run duration in seconds (0 = run indefinitely until Ctrl+C)
    #[arg(long, default_value_t = 0)]
    duration: u64,
}

impl Default for RunArgs {
    fn default() -> Self {
        Self {
            cpu_mode: CpuMode::Auto,
            threads: None,
            pool: None,
            worker: "spreadmine".to_string(),
            password: "x".to_string(),
            address: DEFAULT_BITCOIN_ADDRESS.to_string(),
            solo: false,
            device: "both".to_string(),
            benchmark: false,
            bench_duration: 60,
            web_port: 8080,
            strategy: "auto".to_string(),
            auto_provision: false,
            duration: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CpuMode {
    Auto,
    Sha256,
    Off,
}

#[cfg(test)]
mod runtime_tests {
    use super::*;

    #[test]
    fn defaults_keep_native_hashing_and_flashing_disabled() {
        let cli = Cli::try_parse_from(["spreadmine", "run"]).unwrap();
        let Some(Commands::Run(args)) = cli.command else {
            panic!("run arguments missing")
        };
        assert_eq!(args.cpu_mode, CpuMode::Auto);
        assert!(!args.auto_provision);
        assert_eq!(args.threads, None);
        assert_eq!(conservative_thread_count(12), 6);
        assert_eq!(conservative_thread_count(2), 1);
    }
}

fn conservative_thread_count(logical: usize) -> usize {
    (logical / 2).min(logical.saturating_sub(2)).max(1)
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run CPU + Dual ESP32 mining with Web Control Center and live dashboard
    Run(RunArgs),
    /// Discover connected ESP32 devices
    Discover,
    /// Flash NerdMiner V2 SPIFFS config or full firmware to ESP32 device
    Flash {
        /// Target device (worker_a, worker_b, both)
        #[arg(short, long, default_value = "both")]
        device: String,
        /// Firmware mode (spiffs, nerdminer)
        #[arg(short, long, default_value = "spiffs")]
        firmware: String,
        /// Optional firmware binary path (defaults to firmware/nerdminer_esp32c3_full.bin for nerdminer)
        #[arg(short, long)]
        file: Option<String>,
        /// Pool host for NerdMiner config
        #[arg(long, default_value = "pool.nerdminer.io")]
        pool_host: String,
        /// Pool port for NerdMiner config
        #[arg(long, default_value_t = 3333)]
        pool_port: u16,
        /// Bitcoin wallet address for NerdMiner config
        #[arg(long, default_value = DEFAULT_BITCOIN_ADDRESS)]
        address: String,
    },
    /// Send command to ESP32 device
    Command {
        /// Target device (worker_a, worker_b)
        #[arg(short, long)]
        device: String,
        /// Command to send
        #[arg(short, long)]
        cmd: String,
    },
    /// Run benchmark comparison
    Benchmark {
        /// Duration per test in seconds
        #[arg(short, long, default_value = "120")]
        duration: u64,
    },
    /// Show live telemetry from ESP32 devices
    Monitor {
        /// Device to monitor (worker_a, worker_b, both)
        #[arg(short, long, default_value = "both")]
        device: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new(
            std::env::var("RUST_LOG").unwrap_or_else(|_| "info,spreadmine=info".to_string()),
        ))
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .init();

    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Run(args)) => run_mining(args).await,
        None => run_mining(RunArgs::default()).await,
        Some(Commands::Discover) => discover_devices().await,
        Some(Commands::Flash {
            device,
            firmware,
            file,
            pool_host,
            pool_port,
            address,
        }) => flash_firmware(device, firmware, file, pool_host, pool_port, address).await,
        Some(Commands::Command { device, cmd }) => send_command(device, cmd).await,
        Some(Commands::Benchmark { duration }) => run_benchmark(duration).await,
        Some(Commands::Monitor { device }) => monitor_devices(device).await,
    }
}

/// Discover and list all connected ESP32 devices.
async fn discover_devices() -> Result<()> {
    println!("Scanning for ESP32-C3 mining devices...\n");

    let devices = DeviceDiscovery::discover_connected_devices()?;

    if devices.is_empty() {
        println!("No ESP32 devices found. Check USB connections.");
        return Ok(());
    }

    println!("Found {} ESP32 device(s):\n", devices.len());
    for dev in &devices {
        let role_str = match dev.role {
            WorkerRole::WorkerA => "Worker A (Solo / Primary)",
            WorkerRole::WorkerB => "Worker B (Pool / Secondary)",
            WorkerRole::Unknown => "Unknown",
        };
        println!("  Port: {}", dev.port_name);
        println!("  MAC:  {}", dev.mac_address);
        println!("  VID:  0x{:04X}, PID: 0x{:04X}", dev.vid, dev.pid);
        println!("  Role: {}", role_str);
        println!("  Mfg:  {}", dev.manufacturer.as_deref().unwrap_or("N/A"));
        println!("  Prod: {}", dev.product.as_deref().unwrap_or("N/A"));
        println!();
    }

    Ok(())
}

/// Run the main mining loop, pool optimizer, ESP32 manager, work logger, and Web Control Center.
async fn run_mining(args: RunArgs) -> Result<()> {
    if args.threads == Some(0) {
        bail!("--threads must be at least 1; use --cpu-mode off to disable CPU mining");
    }
    let mut strategy = match ClusterStrategy::from_str_opt(&args.strategy) {
        Some(s) => s,
        None => {
            bail!(
                "Invalid --strategy '{}'. Valid values: auto, hybrid, both_solo, both_pool",
                args.strategy
            );
        }
    };
    if args.solo && args.strategy.eq_ignore_ascii_case("auto") {
        strategy = ClusterStrategy::BothSolo;
    }

    let logger = Arc::new(Mutex::new(WorkLogger::default_logs()?));
    let baseline = { logger.lock().unwrap().baseline().clone() };

    info!("Starting SpreadMine Miner & Control Center");
    info!("Bitcoin Address: {}", args.address);
    info!(
        "Strategy: {} | Web Port: {} | Auto-Provision: {} | Duration: {}",
        strategy.label_de(),
        args.web_port,
        args.auto_provision,
        if args.duration == 0 {
            "infinite (Ctrl+C to exit)".to_string()
        } else {
            format!("{}s", args.duration)
        }
    );

    let device_manager = Arc::new(DualEsp32Manager::new());
    Arc::clone(&device_manager).start_auto_discovery().await;

    let logical_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let native_cpu = args.cpu_mode == CpuMode::Sha256;
    let num_threads = if native_cpu {
        args.threads
            .unwrap_or_else(|| conservative_thread_count(logical_threads))
    } else {
        0
    };

    let mut coord = MiningCoordinator::new(CoordinatorConfig {
        num_threads,
        chunk_size: 20_000,
        stratum_url: FALLBACK_POOL_ENDPOINT.to_string(),
        target_difficulty: 1.0,
    });
    {
        let st = coord.dashboard_state_mut();
        st.wallet_address = args.address.clone();
        st.set_cluster_strategy(strategy);
        st.lifetime_hashes = baseline.total_hashes;
        st.lifetime_shares = baseline.total_shares_accepted + baseline.total_esp32_shares;
        st.lifetime_uptime_secs = baseline.total_uptime_secs;
        st.best_difficulty = baseline.best_difficulty;
    }

    let coordinator = Arc::new(Mutex::new(coord));
    let stratum_slot: Arc<RwLock<Option<StratumClient>>> = Arc::new(RwLock::new(None));

    let mut control = ControlCenterState::new(
        Arc::clone(&coordinator),
        Arc::clone(&device_manager),
        Arc::clone(&stratum_slot),
        Some(Arc::clone(&logger)),
        args.address.clone(),
        args.worker.clone(),
        args.password.clone(),
    );

    control.cpu_autonomy_available = args.cpu_mode == CpuMode::Auto;

    // Run live Pool Benchmark at startup so Solo & Pool endpoints are picked automatically.
    println!("Running live Stratum pool latency benchmark...");
    let _bench_report = control.run_pool_benchmark(false).await;

    let explicit_pool = args
        .pool
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("auto"))
        .map(str::to_string);

    let (cpu_host, cpu_port, use_tls, plan) = {
        let mut c = coordinator.lock().unwrap();
        let st = c.dashboard_state().clone();
        let plan = ControlCenterState::build_strategy_plan(
            strategy,
            &st.active_solo_endpoint,
            &st.active_pool_endpoint,
            &st.pool_benchmarks,
        );

        let (host, port, tls) = if let Some(ref custom) = explicit_pool {
            parse_pool_url(custom)
        } else {
            (plan.cpu_host.clone(), plan.cpu_port, false)
        };

        let endpoint_str = format!("{}:{}", host, port);
        c.dashboard_state_mut().mining_mode = if args.solo {
            spreadmine_cli::dashboard::MiningMode::Solo
        } else {
            plan.cpu_mode
        };
        c.set_stratum_url(endpoint_str.clone());
        c.dashboard_state_mut().push_log(format!(
            "Start: Strategie '{}' | CPU -> {} | Solo -> {} | Pool -> {}",
            strategy.label_de(),
            endpoint_str,
            st.active_solo_endpoint,
            st.active_pool_endpoint
        ));
        (host, port, tls, plan)
    };

    if let Some(ref custom) = explicit_pool {
        *control.custom_pool_override.write().await = Some(custom.clone());
    }

    // A strategy plan is desired routing only. Serial boot telemetry supplies actual board routing.

    {
        let log_guard = logger.lock().unwrap();
        let _ = log_guard.log_event(
            "session_start",
            strategy.label_de(),
            &format!("{}:{}", cpu_host, cpu_port),
            serde_json::json!({
                "wallet_address": args.address,
                "threads": num_threads,
                "cpu_mode": format!("{:?}", args.cpu_mode),
                "web_port": args.web_port,
                "auto_provision": args.auto_provision,
                "worker_a_target": format!("{}:{} ({})", plan.worker_a_host, plan.worker_a_port, plan.worker_a_mode),
                "worker_b_target": format!("{}:{} ({})", plan.worker_b_host, plan.worker_b_port, plan.worker_b_mode),
            }),
        );
    }

    // Start Web Control Center
    let (web_addr, web_handle) = start_web_server(args.web_port, control.clone()).await?;
    {
        let mut c = coordinator.lock().unwrap();
        c.dashboard_state_mut()
            .push_log(format!("Web Control Center aktiv: http://{}", web_addr));
    }

    // Start Stratum Client and bind event handling
    let stratum_cfg = StratumClientConfig {
        host: cpu_host.clone(),
        port: cpu_port,
        use_tls,
        worker: control.formatted_stratum_worker(),
        password: args.password.clone(),
        user_agent: "SpreadMine/0.1".to_string(),
        ..Default::default()
    };
    let (stratum_client, mut stratum_rx) = StratumClient::new(stratum_cfg);
    *stratum_slot.write().await = Some(stratum_client.clone());

    let client_runner = stratum_client.clone();
    let stratum_handle = tokio::spawn(async move {
        if let Err(e) = client_runner.start().await {
            error!("Stratum client error: {}", e);
        }
    });

    let coord_stratum = Arc::clone(&coordinator);
    let logger_stratum = Arc::clone(&logger);
    let stratum_events_handle = tokio::spawn(async move {
        while let Some(event) = stratum_rx.recv().await {
            let log_event = match &event {
                spreadmine_stratum::client::StratumEvent::ShareAccepted { job_id, nonce } => {
                    Some((
                        "share_accepted",
                        serde_json::json!({ "job_id": job_id, "nonce": nonce }),
                    ))
                }
                spreadmine_stratum::client::StratumEvent::ShareRejected {
                    job_id,
                    nonce,
                    reason,
                } => Some((
                    "share_rejected",
                    serde_json::json!({ "job_id": job_id, "nonce": nonce, "reason": reason }),
                )),
                spreadmine_stratum::client::StratumEvent::Connected => {
                    Some(("stratum_connected", serde_json::json!({})))
                }
                spreadmine_stratum::client::StratumEvent::Disconnected(reason) => Some((
                    "stratum_disconnected",
                    serde_json::json!({ "reason": reason }),
                )),
                _ => None,
            };

            let (strat_label, endpoint) = {
                let mut c = coord_stratum.lock().unwrap();
                c.handle_stratum_event(event);
                let st = c.dashboard_state();
                (st.cluster_strategy.label_de(), st.stratum_url.clone())
            };

            if let Some((ev_name, details)) = log_event {
                if let Ok(lg) = logger_stratum.lock() {
                    let _ = lg.log_event(ev_name, strat_label, &endpoint, details);
                }
            }
        }
    });

    // Start CPU worker threads
    if native_cpu {
        let mut c = coordinator.lock().unwrap();
        c.start();
    }

    let autonomy_handle = if args.cpu_mode == CpuMode::Auto {
        let autonomy = Arc::clone(&control.autonomy);
        Some(tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(15));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                if let Err(err) = autonomy.lock().await.tick().await {
                    warn!("CPU supervision: {}", err);
                }
            }
        }))
    } else {
        None
    };

    if args.benchmark {
        let benchmark_result = run_firmware_benchmark(
            Arc::clone(&device_manager),
            Arc::clone(&coordinator),
            args.bench_duration,
        )
        .await;
        if let Some(handle) = autonomy_handle {
            handle.abort();
        }
        if let Err(err) = control.autonomy.lock().await.stop().await {
            warn!("CPU supervisor shutdown: {}", err);
        }
        stratum_client.stop().await;
        stratum_handle.abort();
        stratum_events_handle.abort();
        web_handle.abort();
        coordinator.lock().unwrap().stop();
        return benchmark_result;
    }

    // Give auto-discovery a short window to detect already-attached ESP32 boards
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let initial_snap = device_manager.get_snapshot().await;
    if !initial_snap.any_connected {
        warn!("No ESP32 devices connected yet - USB hot-plug auto-discovery remains active");
        let mut c = coordinator.lock().unwrap();
        c.dashboard_state_mut().push_log(
            "Keine ESP32-Boards beim Start gefunden - USB Auto-Discovery aktiv".to_string(),
        );
    }

    let allowed_roles = parse_device_filter(&args.device);
    if args.auto_provision {
        spawn_auto_provision_for_connected(control.clone(), allowed_roles.clone());
    }

    let dashboard_result = run_dashboard_loop(
        control.clone(),
        stratum_client.clone(),
        Arc::clone(&logger),
        args.duration,
        args.auto_provision,
        allowed_roles,
        web_addr,
    )
    .await;

    // Clean shutdown
    if let Some(handle) = autonomy_handle {
        handle.abort();
    }
    if let Err(err) = control.autonomy.lock().await.stop().await {
        warn!("CPU supervisor shutdown: {}", err);
    }
    {
        let mut c = coordinator.lock().unwrap();
        c.stop();
        let st = c.dashboard_state();
        if let Ok(lg) = logger.lock() {
            let _ = lg.write_status(st);
            let _ = lg.log_event(
                "session_stop",
                st.cluster_strategy.label_de(),
                &st.stratum_url,
                serde_json::json!({
                    "total_hashes": st.total_hashes,
                    "shares_accepted": st.shares_accepted,
                    "uptime_secs": st.uptime_secs,
                }),
            );
        }
    }

    stratum_client.stop().await;
    stratum_handle.abort();
    stratum_events_handle.abort();
    web_handle.abort();

    dashboard_result
}

fn parse_device_filter(device_filter: &str) -> HashSet<WorkerRole> {
    let mut set = HashSet::new();
    match device_filter.trim().to_ascii_lowercase().as_str() {
        "worker_a" | "a" | "com5" => {
            set.insert(WorkerRole::WorkerA);
        }
        "worker_b" | "b" | "com6" => {
            set.insert(WorkerRole::WorkerB);
        }
        _ => {
            set.insert(WorkerRole::WorkerA);
            set.insert(WorkerRole::WorkerB);
        }
    }
    set
}

fn spawn_auto_provision_for_connected(
    control: ControlCenterState,
    allowed_roles: HashSet<WorkerRole>,
) {
    tokio::spawn(async move {
        // Allow brief boot metadata lines to arrive before deciding SPIFFS sync vs full erase+flash
        tokio::time::sleep(Duration::from_millis(700)).await;
        for role in [WorkerRole::WorkerA, WorkerRole::WorkerB] {
            if allowed_roles.contains(&role) {
                maybe_auto_provision_role(&control, role).await;
            }
        }
    });
}

async fn maybe_auto_provision_role(control: &ControlCenterState, role: WorkerRole) {
    let snap = control.device_manager.get_snapshot().await;
    let dev_opt = match role {
        WorkerRole::WorkerA => snap.worker_a.as_ref(),
        WorkerRole::WorkerB => snap.worker_b.as_ref(),
        WorkerRole::Unknown => None,
    };
    let Some(dev) = dev_opt else {
        return;
    };
    if !dev.connected {
        return;
    }

    let (plan, strategy_label) = {
        let coord = control.coordinator.lock().unwrap();
        let st = coord.dashboard_state();
        let plan = ControlCenterState::build_strategy_plan(
            st.cluster_strategy,
            &st.active_solo_endpoint,
            &st.active_pool_endpoint,
            &st.pool_benchmarks,
        );
        (plan, st.cluster_strategy.label_de())
    };

    let (cfg, mode_label) = control.config_for_role(role, &plan, None);
    let target_sig = format!("{}:{}|{}", cfg.pool_host, cfg.pool_port, cfg.btc_address);

    {
        let provisioned = control.provisioned_targets.lock().await;
        if provisioned.get(&role) == Some(&target_sig) {
            return;
        }
    }

    // Skip flashing if the board already reported exact matching pool + wallet in boot logs
    if dev.btc_address == cfg.btc_address
        && dev.assigned_pool == cfg.pool_host
        && dev.assigned_port == cfg.pool_port
    {
        control
            .provisioned_targets
            .lock()
            .await
            .insert(role, target_sig);
        control
            .device_manager
            .set_device_assignment(
                role,
                &cfg.pool_host,
                cfg.pool_port,
                mode_label,
                &cfg.btc_address,
            )
            .await;
        return;
    }

    let needs_full_flash = !dev
        .firmware_version
        .to_ascii_lowercase()
        .contains("nerdminer")
        && !dev.firmware_version.starts_with('V')
        && dev.stats.hashrate_khs <= 0.0
        && dev.stats.block_templates == 0;

    // Missing serial output is not evidence of missing firmware. Full erasure requires Flash.
    if needs_full_flash {
        warn!(
            "Skipping auto-provision for {:?}: firmware not verified; use explicit flash command",
            role
        );
        return;
    }

    info!(
        "Auto-provisioning {:?} ({}) via {} -> {}:{} ({}, Wallet: {})",
        role,
        dev.port_name,
        if needs_full_flash {
            "Full Erase & NerdMiner V2 Flash"
        } else {
            "NerdMiner SPIFFS"
        },
        cfg.pool_host,
        cfg.pool_port,
        mode_label,
        cfg.btc_address
    );

    match control
        .device_manager
        .provision_device(role, cfg.clone(), mode_label, needs_full_flash, None)
        .await
    {
        Ok(out) => {
            control
                .provisioned_targets
                .lock()
                .await
                .insert(role, target_sig);
            let msg = format!(
                "Auto-Provisioning {:?} ({}) {} OK -> {}:{} ({})",
                role,
                dev.port_name,
                if needs_full_flash {
                    "[Erase + Full Flash]"
                } else {
                    "[SPIFFS]"
                },
                cfg.pool_host,
                cfg.pool_port,
                mode_label
            );
            {
                let mut coord = control.coordinator.lock().unwrap();
                coord.dashboard_state_mut().push_log(msg);
            }
            if let Some(ref logger) = control.logger {
                if let Ok(lg) = logger.lock() {
                    let _ = lg.log_event(
                        "device_auto_provisioned",
                        strategy_label,
                        &format!("{}:{}", cfg.pool_host, cfg.pool_port),
                        serde_json::json!({
                            "role": format!("{:?}", role),
                            "port": dev.port_name,
                            "mode": mode_label,
                            "btc_address": cfg.btc_address,
                            "output": out,
                        }),
                    );
                }
            }
        }
        Err(err) => {
            warn!("Auto-provisioning {:?} skipped/failed: {}", role, err);
            let mut coord = control.coordinator.lock().unwrap();
            coord
                .dashboard_state_mut()
                .push_log(format!("Auto-Provisioning {:?} Hinweis: {}", role, err));
        }
    }
}

/// Parse pool URL into `(host, port, use_tls)`.
fn parse_pool_url(url: &str) -> (String, u16, bool) {
    let trimmed = url.trim();
    let use_tls = trimmed.starts_with("stratum+ssl://") || trimmed.starts_with("ssl://");
    let (host, port) = ControlCenterState::parse_host_port(trimmed);
    (host, port, use_tls)
}

/// Run the main live dashboard, share submission, work logging, and auto-switch loop.
async fn run_dashboard_loop(
    control: ControlCenterState,
    stratum_client: StratumClient,
    logger: Arc<Mutex<WorkLogger>>,
    max_runtime: u64,
    auto_provision: bool,
    allowed_roles: HashSet<WorkerRole>,
    web_addr: std::net::SocketAddr,
) -> Result<()> {
    let mut device_rx = control.device_manager.subscribe();
    let start_time = Instant::now();
    let mut last_update = Instant::now();
    let mut last_periodic_log = Instant::now();
    let mut last_auto_switch_check = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(100));

    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    // Clear screen and hide cursor
    print!("\x1B[2J\x1B[?25l");
    let _ = std::io::stdout().flush();

    loop {
        if max_runtime > 0 && start_time.elapsed().as_secs() >= max_runtime {
            break;
        }

        tokio::select! {
            _ = &mut ctrl_c => {
                info!("Ctrl+C received, shutting down SpreadMine cleanly...");
                break;
            }
            _ = tick.tick() => {}
        }

        // Process incoming ESP32 events
        while let Ok(event) = device_rx.try_recv() {
            if auto_provision {
                if let DeviceEvent::DeviceConnected { role, .. } = &event {
                    if allowed_roles.contains(role) {
                        let ctrl_clone = control.clone();
                        let role_copy = *role;
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(700)).await;
                            maybe_auto_provision_role(&ctrl_clone, role_copy).await;
                        });
                    }
                }
            }

            let event_for_log = event.clone();
            {
                let mut coord = control.coordinator.lock().unwrap();
                handle_device_event(&mut coord, event);
            }
            match event_for_log {
                DeviceEvent::ShareFound { role, diff } => {
                    let (strat, ep) = {
                        let c = control.coordinator.lock().unwrap();
                        let st = c.dashboard_state();
                        (st.cluster_strategy.label_de(), st.stratum_url.clone())
                    };
                    if let Ok(lg) = logger.lock() {
                        let _ = lg.log_event(
                            "esp32_share",
                            strat,
                            &ep,
                            serde_json::json!({ "role": format!("{:?}", role), "diff": diff }),
                        );
                    }
                }
                DeviceEvent::ValidBlockFound { role } => {
                    let (strat, ep) = {
                        let c = control.coordinator.lock().unwrap();
                        let st = c.dashboard_state();
                        (st.cluster_strategy.label_de(), st.stratum_url.clone())
                    };
                    if let Ok(lg) = logger.lock() {
                        let _ = lg.log_event(
                            "esp32_valid_block",
                            strat,
                            &ep,
                            serde_json::json!({ "role": format!("{:?}", role) }),
                        );
                    }
                }
                _ => {}
            }
        }

        // Drain found CPU shares and submit via StratumClient
        let shares = {
            let coord = control.coordinator.lock().unwrap();
            coord.drain_found_shares()
        };
        for share in shares {
            let nonce_hex = format!("{:08x}", share.nonce);
            let (strat_label, endpoint) = {
                let mut coord = control.coordinator.lock().unwrap();
                coord.dashboard_state_mut().push_log(format!(
                    "CPU Share gefunden! Job: {}, Nonce: {}, Diff: {:.6}",
                    share.job_id, nonce_hex, share.difficulty
                ));
                let st = coord.dashboard_state();
                (st.cluster_strategy.label_de(), st.stratum_url.clone())
            };

            if let Ok(lg) = logger.lock() {
                let _ = lg.log_event(
                    "cpu_share_found",
                    strat_label,
                    &endpoint,
                    serde_json::json!({
                        "job_id": share.job_id,
                        "extranonce2": share.extranonce2,
                        "ntime": share.ntime,
                        "nonce": nonce_hex,
                        "difficulty": share.difficulty,
                    }),
                );
            }

            let active_client = control
                .stratum_client
                .read()
                .await
                .clone()
                .unwrap_or_else(|| stratum_client.clone());
            let coord_submit = Arc::clone(&control.coordinator);
            tokio::spawn(async move {
                if let Err(err) = active_client
                    .submit_share(
                        share.job_id.clone(),
                        share.extranonce2.clone(),
                        share.ntime.clone(),
                        nonce_hex.clone(),
                    )
                    .await
                {
                    if let Ok(mut c) = coord_submit.lock() {
                        c.dashboard_state_mut().push_log(format!(
                            "Share-Übermittlung fehlgeschlagen (Job {}): {}",
                            share.job_id, err
                        ));
                    }
                }
            });
        }

        // Periodic 1-second metrics, snapshot sync, persistent JSON status, and terminal redraw
        let now = Instant::now();
        let delta = now.duration_since(last_update).as_secs_f64();
        if delta >= 1.0 {
            let esp_snap = control.device_manager.get_snapshot().await;
            let esp_best_diff = extract_best_esp32_diff(&esp_snap);

            let rendered = {
                let mut coord = control.coordinator.lock().unwrap();
                if let Some(d) = esp_best_diff {
                    coord.record_external_difficulty(d);
                }
                coord.dashboard_state_mut().esp32_snapshot = Some(esp_snap.clone());
                coord.update_metrics(delta);

                let session_delta = {
                    let st = coord.dashboard_state();
                    SessionWorkDelta {
                        cpu_hashes: st.total_hashes,
                        esp32_khashes: esp_snap.total_khashes,
                        shares_accepted: st.shares_accepted,
                        shares_rejected: st.shares_rejected,
                        esp32_shares: esp_snap.total_shares as u64,
                        uptime_secs: st.uptime_secs,
                        best_difficulty: st.best_difficulty,
                    }
                };

                if let Ok(lg) = logger.lock() {
                    if let Ok(cum) = lg.update_lifetime(session_delta) {
                        let st_mut = coord.dashboard_state_mut();
                        st_mut.lifetime_hashes = cum.total_hashes;
                        st_mut.lifetime_shares = cum.total_shares_accepted + cum.total_esp32_shares;
                        st_mut.lifetime_uptime_secs = cum.total_uptime_secs;
                    }
                    let _ = lg.write_status(coord.dashboard_state());
                }

                coord.dashboard_state().render_to_string()
            };

            last_update = now;
            print!(
                "\x1B[H{}\n  Web Control Center: http://{}  (Strg+C zum Beenden)\n",
                rendered, web_addr
            );
            let _ = std::io::stdout().flush();
        }

        // Every 30s append a periodic metrics entry to JSONL work log
        if last_periodic_log.elapsed() >= Duration::from_secs(30) {
            last_periodic_log = Instant::now();
            let (strat_label, endpoint, payload) = {
                let coord = control.coordinator.lock().unwrap();
                let st = coord.dashboard_state();
                let esp_khs = st
                    .esp32_snapshot
                    .as_ref()
                    .map(|s| s.combined_hashrate_khs)
                    .unwrap_or(0.0);
                (
                    st.cluster_strategy.label_de(),
                    st.stratum_url.clone(),
                    serde_json::json!({
                        "cpu_hashrate_hs": st.current_hashrate,
                        "esp32_hashrate_khs": esp_khs,
                        "total_hashes": st.total_hashes,
                        "shares_accepted": st.shares_accepted,
                        "shares_rejected": st.shares_rejected,
                        "best_difficulty": st.best_difficulty,
                        "earnings_sats": st.estimated_earnings_sats,
                    }),
                )
            };
            if let Ok(lg) = logger.lock() {
                let _ = lg.log_event("periodic_metrics", strat_label, &endpoint, payload);
            }
        }

        // Every 120s in AutoOptimal mode check if a healthier/faster pool is available
        if last_auto_switch_check.elapsed() >= Duration::from_secs(120) {
            last_auto_switch_check = Instant::now();
            let is_auto = {
                let coord = control.coordinator.lock().unwrap();
                coord.dashboard_state().cluster_strategy == ClusterStrategy::AutoOptimal
            };
            if is_auto && control.custom_pool_override.read().await.is_none() {
                let ctrl_bg = control.clone();
                tokio::spawn(async move {
                    let _ = ctrl_bg.run_pool_benchmark(true).await;
                });
            }
        }
    }

    print!("\x1B[?25h\x1B[2J\x1B[H");
    let _ = std::io::stdout().flush();
    println!("SpreadMine cleanly stopped.");

    Ok(())
}

fn extract_best_esp32_diff(snap: &spreadmine_device::DualEsp32Snapshot) -> Option<f64> {
    let mut best: Option<f64> = None;
    for dev in [&snap.worker_a, &snap.worker_b].into_iter().flatten() {
        if let Some(d) = dev.stats.last_diff_share {
            best = Some(best.map(|b| b.max(d)).unwrap_or(d));
        }
        if let Ok(parsed) = dev.stats.best_difficulty.trim().parse::<f64>() {
            best = Some(best.map(|b| b.max(parsed)).unwrap_or(parsed));
        }
    }
    best
}

/// Handle device events and update coordinator state.
fn handle_device_event(coordinator: &mut MiningCoordinator, event: DeviceEvent) {
    match event {
        DeviceEvent::DeviceConnected { role, port, mac } => {
            coordinator
                .dashboard_state_mut()
                .push_log(format!("ESP32 verbunden: {:?} an {} ({})", role, port, mac));
        }
        DeviceEvent::DeviceDisconnected { role, port } => {
            coordinator
                .dashboard_state_mut()
                .push_log(format!("ESP32 getrennt: {:?} an {}", role, port));
        }
        DeviceEvent::TelemetryUpdated {
            role,
            hashrate_khs,
            shares,
        } => {
            coordinator.dashboard_state_mut().push_log(format!(
                "{:?} Telemetrie: {:.2} kH/s, Shares: {}",
                role, hashrate_khs, shares
            ));
        }
        DeviceEvent::ShareFound { role, diff } => {
            coordinator.record_external_difficulty(diff);
            coordinator
                .dashboard_state_mut()
                .push_log(format!("{:?} Share gefunden! Diff: {:.8}", role, diff));
        }
        DeviceEvent::ValidBlockFound { role } => {
            coordinator
                .dashboard_state_mut()
                .push_log(format!("BLOCK GEFUNDEN durch {:?}!", role));
        }
        DeviceEvent::RawLog { role, line } => {
            let is_null_stratum_error =
                line.contains("\"error\":null") || line.contains("\"error\": null");
            if !is_null_stratum_error
                && (line.contains("error") || line.contains("Error") || line.contains("ERROR"))
            {
                coordinator
                    .dashboard_state_mut()
                    .push_log(format!("{:?} ERROR: {}", role, line));
            }
        }
    }
}

/// Flash NerdMiner V2 SPIFFS config or full firmware to ESP32 device(s).
async fn flash_firmware(
    device: String,
    firmware_type: String,
    file_path: Option<String>,
    pool_host: String,
    pool_port: u16,
    btc_address: String,
) -> Result<()> {
    let devices = DeviceDiscovery::discover_connected_devices()?;
    let target_roles: Vec<(WorkerRole, &str)> = match device.trim().to_ascii_lowercase().as_str() {
        "worker_a" | "a" => vec![(WorkerRole::WorkerA, "COM5")],
        "worker_b" | "b" => vec![(WorkerRole::WorkerB, "COM6")],
        "both" | "all" => vec![(WorkerRole::WorkerA, "COM5"), (WorkerRole::WorkerB, "COM6")],
        other => {
            bail!(
                "Unknown device '{}'. Use worker_a, worker_b, or both",
                other
            );
        }
    };

    let cfg = NerdMinerConfig {
        pool_host,
        pool_port,
        pool_password: "x".to_string(),
        btc_address,
        gmt_zone: 1,
        save_stats_to_nvs: true,
    };

    let full_flash = firmware_type.trim().eq_ignore_ascii_case("nerdminer")
        || firmware_type.trim().eq_ignore_ascii_case("full");
    let fw_path_str =
        file_path.unwrap_or_else(|| "firmware/nerdminer_esp32c3_full.bin".to_string());
    let fw_path = Path::new(&fw_path_str);

    for (role, default_port) in target_roles {
        let port = devices
            .iter()
            .find(|d| d.role == role)
            .map(|d| d.port_name.as_str())
            .unwrap_or(default_port);

        println!(
            "Flashing {:?} on {} ({}) -> {}:{} (wallet: {})...",
            role,
            port,
            if full_flash {
                "full NerdMiner V2"
            } else {
                "SPIFFS config"
            },
            cfg.pool_host,
            cfg.pool_port,
            cfg.btc_address
        );

        let output = if full_flash {
            flash_full_nerdminer(port, &cfg, fw_path).await?
        } else {
            flash_spiffs_config(port, &cfg).await?
        };
        println!("Flash successful for {:?} on {}:\n{}", role, port, output);
    }

    Ok(())
}

/// Send command to ESP32 device via serial.
async fn send_command(device: String, cmd: String) -> Result<()> {
    use std::io::Read;

    let port_name = match device.as_str() {
        "worker_a" | "WorkerA" => "COM5",
        "worker_b" | "WorkerB" => "COM6",
        _ => {
            error!("Unknown device: {}. Use worker_a or worker_b", device);
            return Ok(());
        }
    };

    println!("Sending command to {} on {}: {}", device, port_name, cmd);

    let mut port = serialport::new(port_name, 115200)
        .timeout(Duration::from_millis(1000))
        .open()?;

    port.write_data_terminal_ready(false)?;
    port.write_request_to_send(false)?;

    let cmd_with_newline = format!("{}\n", cmd);
    port.write_all(cmd_with_newline.as_bytes())?;
    port.flush()?;

    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut buf = vec![0u8; 1024];
    match port.read(&mut buf) {
        Ok(n) if n > 0 => {
            let response = String::from_utf8_lossy(&buf[..n]);
            println!("Response:\n{}", response);
        }
        Ok(_) => println!("No response received"),
        Err(e) => println!("Read error: {}", e),
    }

    Ok(())
}

/// Run benchmark comparison between NerdMiner and CPU engine.
async fn run_benchmark(duration: u64) -> Result<()> {
    println!("Starting firmware benchmark comparison");
    println!("Duration per test: {} seconds\n", duration);

    let device_manager = Arc::new(DualEsp32Manager::new());
    Arc::clone(&device_manager).start_auto_discovery().await;
    tokio::time::sleep(Duration::from_secs(2)).await;

    let mut coordinator = MiningCoordinator::new(CoordinatorConfig::default());
    coordinator.start();

    let results =
        run_firmware_test(&device_manager, &mut coordinator, "NerdMiner V2", duration).await?;

    println!("\nBENCHMARK RESULTS:");
    println!(
        "  NerdMiner V2 Avg Hashrate: {:.2} KH/s",
        results.hashrate_khs
    );
    println!("  Shares: {}", results.shares);
    println!("  Efficiency: {:.2}%", results.efficiency);

    Ok(())
}

struct BenchmarkResult {
    hashrate_khs: f64,
    shares: u32,
    efficiency: f64,
}

async fn run_firmware_test(
    device_manager: &Arc<DualEsp32Manager>,
    coordinator: &mut MiningCoordinator,
    firmware_name: &str,
    duration: u64,
) -> Result<BenchmarkResult> {
    println!("Running {} test for {} seconds...", firmware_name, duration);

    let mut device_rx = device_manager.subscribe();
    let start = Instant::now();
    let mut total_hashrate = 0.0;
    let mut samples = 0u64;
    let mut total_shares = 0u32;

    print!("\x1B[2J\x1B[?25l");

    while start.elapsed().as_secs() < duration {
        while let Ok(event) = device_rx.try_recv() {
            if let DeviceEvent::TelemetryUpdated {
                hashrate_khs,
                shares,
                ..
            } = event
            {
                total_hashrate += hashrate_khs;
                samples += 1;
                total_shares = total_shares.max(shares);
            }
        }

        let elapsed = start.elapsed().as_secs_f64();
        coordinator.update_metrics(1.0);

        let dashboard = coordinator.dashboard_state().render_to_string();
        print!("\x1B[H{}", dashboard);
        println!(
            "\n{} Benchmark: {:.0}s / {}s",
            firmware_name, elapsed, duration
        );
        if samples > 0 {
            println!(
                "   Avg Hashrate: {:.2} KH/s",
                total_hashrate / samples as f64
            );
            println!("   Shares: {}", total_shares);
        }

        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    print!("\x1B[?25h");

    let avg_hashrate = if samples > 0 {
        total_hashrate / samples as f64
    } else {
        0.0
    };
    let efficiency = if avg_hashrate > 0.0 && duration > 0 {
        (total_shares as f64 / (avg_hashrate * duration as f64 / 3600.0)) * 100.0
    } else {
        0.0
    };

    Ok(BenchmarkResult {
        hashrate_khs: avg_hashrate,
        shares: total_shares,
        efficiency,
    })
}

async fn run_firmware_benchmark(
    device_manager: Arc<DualEsp32Manager>,
    coordinator: Arc<Mutex<MiningCoordinator>>,
    duration: u64,
) -> Result<()> {
    println!("Running internal benchmark for {} seconds...", duration);
    let mut temp_coord = MiningCoordinator::new(CoordinatorConfig::default());
    let _ = run_firmware_test(&device_manager, &mut temp_coord, "Current", duration).await?;
    let mut c = coordinator.lock().unwrap();
    c.dashboard_state_mut()
        .push_log("Internal benchmark completed".to_string());
    Ok(())
}

/// Monitor ESP32 device telemetry.
async fn monitor_devices(device_filter: String) -> Result<()> {
    println!(
        "Monitoring ESP32 devices ({})... Press Ctrl+C to stop\n",
        device_filter
    );

    let device_manager = Arc::new(DualEsp32Manager::new());
    Arc::clone(&device_manager).start_auto_discovery().await;

    let mut rx = device_manager.subscribe();

    loop {
        match rx.recv().await {
            Ok(event) => match event {
                DeviceEvent::DeviceConnected { role, port, mac } => {
                    println!("[CONNECTED] {:?} on {} (MAC: {})", role, port, mac);
                }
                DeviceEvent::DeviceDisconnected { role, port } => {
                    println!("[DISCONNECTED] {:?} on {}", role, port);
                }
                DeviceEvent::TelemetryUpdated {
                    role,
                    hashrate_khs,
                    shares,
                } => {
                    println!(
                        "[TELEMETRY] {:?} - Hashrate: {:.2} KH/s, Shares: {}",
                        role, hashrate_khs, shares
                    );
                }
                DeviceEvent::ShareFound { role, diff } => {
                    println!("[SHARE] {:?} - Difficulty: {:.8}", role, diff);
                }
                DeviceEvent::ValidBlockFound { role } => {
                    println!("[BLOCK FOUND!] {:?}", role);
                }
                DeviceEvent::RawLog { role, line } => {
                    println!("[RAW] {:?}: {}", role, line);
                }
            },
            Err(e) => {
                error!("Event channel error: {}", e);
                break;
            }
        }
    }

    Ok(())
}
