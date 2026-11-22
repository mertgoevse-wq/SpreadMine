//! Lightweight async HTTP/1.1 Control Center & German Web Dashboard for SpreadMine.
//!
//! Serves an interactive dark-mode web dashboard on `127.0.0.1:<web_port>` along with
//! JSON REST endpoints:
//! - `GET /`
//! - `GET /api/status`
//! - `POST /api/mode`
//! - `POST /api/flash`
//! - `POST /api/benchmark-pools`
//! - `POST /api/auto-switch`

use crate::coordinator::MiningCoordinator;
use crate::dashboard::{ClusterStrategy, DashboardState, MiningMode};
use crate::logger::WorkLogger;
use anyhow::{Context, Result};
use serde::Deserialize;
use spreadmine_device::discovery::DeviceDiscovery;
use spreadmine_device::{DualEsp32Manager, NerdMinerConfig, WorkerRole};
use spreadmine_stratum::client::StratumClient;
use spreadmine_stratum::optimizer::{
    benchmark_pools, recommend_best_pool, PoolBenchmarkResult, PoolKind,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

/// Default Bitcoin address configured for SpreadMine cluster & NerdMiner V2 flashing.
pub const DEFAULT_BITCOIN_ADDRESS: &str = "1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69";

/// Default Solo Stratum fallback if live benchmarking has not succeeded yet.
pub const FALLBACK_SOLO_ENDPOINT: &str = "pool.nerdminer.io:3333";
/// Default Pool Stratum fallback if live benchmarking has not succeeded yet.
pub const FALLBACK_POOL_ENDPOINT: &str = "public-pool.io:21496";

/// Resolved per-device and PC CPU mining targets for a given `ClusterStrategy`.
#[derive(Debug, Clone)]
pub struct StrategyPlan {
    pub worker_a_host: String,
    pub worker_a_port: u16,
    pub worker_a_mode: &'static str,
    pub worker_b_host: String,
    pub worker_b_port: u16,
    pub worker_b_mode: &'static str,
    pub cpu_host: String,
    pub cpu_port: u16,
    pub cpu_mode: MiningMode,
}

/// Shared state driving both the Web Control Center and CLI runtime loops.
#[derive(Clone)]
pub struct ControlCenterState {
    pub cpu_autonomy_available: bool,
    pub autonomy: Arc<tokio::sync::Mutex<crate::autonomy::AutonomyManager>>,
    pub coordinator: Arc<Mutex<MiningCoordinator>>,
    pub device_manager: Arc<DualEsp32Manager>,
    pub stratum_client: Arc<RwLock<Option<StratumClient>>>,
    pub logger: Option<Arc<Mutex<WorkLogger>>>,
    pub wallet_address: String,
    pub worker_base: String,
    pub password: String,
    pub custom_pool_override: Arc<RwLock<Option<String>>>,
    pub provisioned_targets: Arc<tokio::sync::Mutex<HashMap<WorkerRole, String>>>,
}

impl ControlCenterState {
    /// Construct a new `ControlCenterState`.
    pub fn new(
        coordinator: Arc<Mutex<MiningCoordinator>>,
        device_manager: Arc<DualEsp32Manager>,
        stratum_client: Arc<RwLock<Option<StratumClient>>>,
        logger: Option<Arc<Mutex<WorkLogger>>>,
        wallet_address: String,
        worker_base: String,
        password: String,
    ) -> Self {
        Self {
            cpu_autonomy_available: true,
            autonomy: Arc::new(tokio::sync::Mutex::new(
                crate::autonomy::AutonomyManager::default(),
            )),
            coordinator,
            device_manager,
            stratum_client,
            logger,
            wallet_address,
            worker_base,
            password,
            custom_pool_override: Arc::new(RwLock::new(None)),
            provisioned_targets: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        }
    }

    /// Format the Stratum worker username (`<btc_address>.<worker_name>` unless already qualified).
    pub fn formatted_stratum_worker(&self) -> String {
        let base = self.worker_base.trim();
        if base.contains('.') {
            base.to_string()
        } else if base.is_empty() || base == "worker" || base == "worker_a" {
            format!("{}.spreadmine", self.wallet_address)
        } else {
            format!("{}.{}", self.wallet_address, base)
        }
    }

    /// Parse `stratum+tcp://host:port` or `host:port` into `(host, port)`.
    pub fn parse_host_port(endpoint: &str) -> (String, u16) {
        let cleaned = endpoint
            .trim()
            .strip_prefix("stratum+tcp://")
            .or_else(|| endpoint.trim().strip_prefix("stratum+ssl://"))
            .or_else(|| endpoint.trim().strip_prefix("stratum://"))
            .or_else(|| endpoint.trim().strip_prefix("ssl://"))
            .unwrap_or(endpoint.trim());

        if let Some((host, port_str)) = cleaned.rsplit_once(':') {
            if let Ok(port) = port_str.parse::<u16>() {
                return (host.to_string(), port);
            }
        }
        (cleaned.to_string(), 3333)
    }

    /// Choose the best reachable (preferring authorized) Solo and Pool endpoints from benchmarks.
    pub fn select_best_endpoints(
        results: &[PoolBenchmarkResult],
    ) -> (Option<PoolBenchmarkResult>, Option<PoolBenchmarkResult>) {
        let best_solo = results
            .iter()
            .filter(|r| r.reachable && r.authorized && r.endpoint.kind == PoolKind::Solo)
            .max_by(|a, b| a.score.total_cmp(&b.score))
            .cloned()
            .or_else(|| recommend_best_pool(results, Some(PoolKind::Solo)).cloned());

        let best_pool = results
            .iter()
            .filter(|r| r.reachable && r.authorized && r.endpoint.kind == PoolKind::Pool)
            .max_by(|a, b| a.score.total_cmp(&b.score))
            .cloned()
            .or_else(|| recommend_best_pool(results, Some(PoolKind::Pool)).cloned());

        (best_solo, best_pool)
    }

    /// Compute per-worker and PC CPU pool targets for a given strategy.
    pub fn build_strategy_plan(
        strategy: ClusterStrategy,
        solo_endpoint: &str,
        pool_endpoint: &str,
        benchmarks: &[PoolBenchmarkResult],
    ) -> StrategyPlan {
        let (solo_host, solo_port) = Self::parse_host_port(if solo_endpoint.is_empty() {
            FALLBACK_SOLO_ENDPOINT
        } else {
            solo_endpoint
        });
        let (pool_host, pool_port) = Self::parse_host_port(if pool_endpoint.is_empty() {
            FALLBACK_POOL_ENDPOINT
        } else {
            pool_endpoint
        });

        match strategy {
            ClusterStrategy::HybridSplit => StrategyPlan {
                worker_a_host: solo_host,
                worker_a_port: solo_port,
                worker_a_mode: "Solo",
                worker_b_host: pool_host.clone(),
                worker_b_port: pool_port,
                worker_b_mode: "Pool",
                cpu_host: pool_host,
                cpu_port: pool_port,
                cpu_mode: MiningMode::Pool,
            },
            ClusterStrategy::BothSolo => StrategyPlan {
                worker_a_host: solo_host.clone(),
                worker_a_port: solo_port,
                worker_a_mode: "Solo",
                worker_b_host: solo_host.clone(),
                worker_b_port: solo_port,
                worker_b_mode: "Solo",
                cpu_host: solo_host,
                cpu_port: solo_port,
                cpu_mode: MiningMode::Solo,
            },
            ClusterStrategy::BothPool => StrategyPlan {
                worker_a_host: pool_host.clone(),
                worker_a_port: pool_port,
                worker_a_mode: "Pool",
                worker_b_host: pool_host.clone(),
                worker_b_port: pool_port,
                worker_b_mode: "Pool",
                cpu_host: pool_host,
                cpu_port: pool_port,
                cpu_mode: MiningMode::Pool,
            },
            ClusterStrategy::AutoOptimal => {
                // In Auto-Smart mode: Worker A hunts Solo lottery, Worker B feeds steady Pool shares,
                // and PC CPU takes whichever authorized endpoint scored highest (preferring Pool on ties).
                let (best_solo, best_pool) = Self::select_best_endpoints(benchmarks);
                let (cpu_host, cpu_port, cpu_mode) = match (best_solo, best_pool) {
                    (Some(s), Some(p)) if s.score > p.score + 5.0 => {
                        (s.endpoint.host, s.endpoint.port, MiningMode::Solo)
                    }
                    (_, Some(p)) => (p.endpoint.host, p.endpoint.port, MiningMode::Pool),
                    (Some(s), None) => (s.endpoint.host, s.endpoint.port, MiningMode::Solo),
                    (None, None) => (pool_host.clone(), pool_port, MiningMode::Pool),
                };

                StrategyPlan {
                    worker_a_host: solo_host,
                    worker_a_port: solo_port,
                    worker_a_mode: "Solo",
                    worker_b_host: pool_host,
                    worker_b_port: pool_port,
                    worker_b_mode: "Pool",
                    cpu_host,
                    cpu_port,
                    cpu_mode,
                }
            }
        }
    }

    /// Return the target `NerdMinerConfig` and mode label (`"Solo"` / `"Pool"`) for a board role.
    pub fn config_for_role(
        &self,
        role: WorkerRole,
        plan: &StrategyPlan,
        btc_override: Option<&str>,
    ) -> (NerdMinerConfig, &'static str) {
        let btc = btc_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.wallet_address);

        let (host, port, mode) = match role {
            WorkerRole::WorkerA | WorkerRole::Unknown => (
                plan.worker_a_host.clone(),
                plan.worker_a_port,
                plan.worker_a_mode,
            ),
            WorkerRole::WorkerB => (
                plan.worker_b_host.clone(),
                plan.worker_b_port,
                plan.worker_b_mode,
            ),
        };

        (
            NerdMinerConfig {
                pool_host: host,
                pool_port: port,
                pool_password: self.password.clone(),
                btc_address: btc.to_string(),
                gmt_zone: 1,
                save_stats_to_nvs: true,
            },
            mode,
        )
    }

    fn log_work_event(
        &self,
        event_type: &str,
        strategy: &str,
        endpoint: &str,
        details: serde_json::Value,
    ) {
        if let Some(ref logger) = self.logger {
            if let Ok(guard) = logger.lock() {
                let _ = guard.log_event(event_type, strategy, endpoint, details);
            }
        }
    }

    /// Sync the latest ESP32 snapshot into `DashboardState` and return a cloned snapshot.
    pub async fn snapshot_dashboard(&self) -> DashboardState {
        let esp_snap = self.device_manager.get_snapshot().await;
        let mut coord = self.coordinator.lock().unwrap();
        coord.dashboard_state_mut().esp32_snapshot = Some(esp_snap);
        coord.dashboard_state().clone()
    }

    /// Build the full JSON payload returned by `GET /api/status`.
    pub async fn status_json(&self) -> serde_json::Value {
        let state = self.snapshot_dashboard().await;
        let earnings = state.earnings_summary();
        let plan = Self::build_strategy_plan(
            state.cluster_strategy,
            &state.active_solo_endpoint,
            &state.active_pool_endpoint,
            &state.pool_benchmarks,
        );
        serde_json::json!({
            "ok": true,
            "wallet_address": state.wallet_address,
            "strategy": {
                "id": state.cluster_strategy.as_api_str(),
                "label": state.cluster_strategy.label_de(),
                "description": state.cluster_strategy.description_de(),
                "mining_mode": format!("{:?}", state.mining_mode),
                "active_solo_endpoint": state.active_solo_endpoint,
                "active_pool_endpoint": state.active_pool_endpoint,
            },
            "earnings": earnings,
            "desired_routing": {
                "cpu": { "host": plan.cpu_host, "port": plan.cpu_port, "mode": plan.cpu_mode },
                "worker_a": { "host": plan.worker_a_host, "port": plan.worker_a_port, "mode": plan.worker_a_mode },
                "worker_b": { "host": plan.worker_b_host, "port": plan.worker_b_port, "mode": plan.worker_b_mode },
                "note": "Soll-Ziele; keine Bestätigung der aktiven Geräte-Konfiguration"
            },
            "lifetime": {
                "hashes": state.lifetime_hashes,
                "shares": state.lifetime_shares,
                "uptime_secs": state.lifetime_uptime_secs,
            },
            "dashboard": state,
        })
    }

    /// Apply a new `ClusterStrategy`, update board metadata, reconnect PC Stratum if needed,
    /// and optionally flash SPIFFS configuration to connected ESP32 boards.
    pub async fn apply_strategy(
        &self,
        strategy: ClusterStrategy,
        sync_esp32: bool,
    ) -> Result<serde_json::Value> {
        *self.custom_pool_override.write().await = None;

        let (plan, cpu_endpoint, latency_ms) = {
            let mut coord = self.coordinator.lock().unwrap();
            coord.dashboard_state_mut().set_cluster_strategy(strategy);

            let solo_ep = coord.dashboard_state().active_solo_endpoint.clone();
            let pool_ep = coord.dashboard_state().active_pool_endpoint.clone();
            let benchmarks = coord.dashboard_state().pool_benchmarks.clone();

            let plan = Self::build_strategy_plan(strategy, &solo_ep, &pool_ep, &benchmarks);
            let cpu_endpoint = format!("{}:{}", plan.cpu_host, plan.cpu_port);

            let latency = benchmarks
                .iter()
                .find(|b| b.endpoint.host == plan.cpu_host && b.endpoint.port == plan.cpu_port)
                .and_then(|b| b.stratum_latency_ms.or(b.tcp_latency_ms))
                .map(|ms| ms as u32);

            coord.dashboard_state_mut().mining_mode = plan.cpu_mode;
            coord.dashboard_state_mut().pool_latency_ms = latency;
            coord.set_stratum_url(cpu_endpoint.clone());
            coord.dashboard_state_mut().push_log(format!(
                "Strategie gewechselt: {} (CPU -> {}, A -> {}:{}, B -> {}:{})",
                strategy.label_de(),
                cpu_endpoint,
                plan.worker_a_host,
                plan.worker_a_port,
                plan.worker_b_host,
                plan.worker_b_port
            ));

            (plan, cpu_endpoint, latency)
        };

        let switched_stratum = self
            .reconnect_stratum_if_needed(&plan.cpu_host, plan.cpu_port)
            .await;

        self.log_work_event(
            "strategy_changed",
            strategy.label_de(),
            &cpu_endpoint,
            serde_json::json!({
                "strategy": strategy.as_api_str(),
                "worker_a": format!("{}:{} ({})", plan.worker_a_host, plan.worker_a_port, plan.worker_a_mode),
                "worker_b": format!("{}:{} ({})", plan.worker_b_host, plan.worker_b_port, plan.worker_b_mode),
                "cpu_stratum_reconnected": switched_stratum,
                "latency_ms": latency_ms,
            }),
        );

        let flash_results = if sync_esp32 {
            match self.flash_boards("both", false, None, None).await {
                Ok(v) => Some(v),
                Err(e) => {
                    let msg = e.to_string();
                    Some(serde_json::json!({
                        "ok": false,
                        "error": msg,
                        "message": msg,
                    }))
                }
            }
        } else {
            None
        };

        Ok(serde_json::json!({
            "ok": flash_results.as_ref().is_none_or(|r| r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false)),
            "strategy": strategy.as_api_str(),
            "label": strategy.label_de(),
            "cpu_endpoint": cpu_endpoint,
            "worker_a": { "host": plan.worker_a_host, "port": plan.worker_a_port, "mode": plan.worker_a_mode },
            "worker_b": { "host": plan.worker_b_host, "port": plan.worker_b_port, "mode": plan.worker_b_mode },
            "stratum_reconnected": switched_stratum,
            "routing_confirmation": "requested",
            "boards_confirmed": false,
            "flash_results": flash_results,
        }))
    }

    async fn reconnect_stratum_if_needed(&self, target_host: &str, target_port: u16) -> bool {
        let client_opt = self.stratum_client.read().await.clone();
        let Some(client) = client_opt else {
            return false;
        };

        let mut cfg = client.config().await;
        if cfg.host == target_host && cfg.port == target_port {
            return false;
        }

        cfg.host = target_host.to_string();
        cfg.port = target_port;
        cfg.worker = self.formatted_stratum_worker();
        cfg.password = self.password.clone();
        client.reconnect_now(cfg).await;
        true
    }

    /// Run a live Stratum benchmark across all built-in Solo & Pool endpoints and
    /// optionally auto-switch the active endpoints when a healthier/faster pool wins.
    pub async fn run_pool_benchmark(&self, auto_switch: bool) -> serde_json::Value {
        let results = benchmark_pools(&self.wallet_address).await;
        let (best_solo_opt, best_pool_opt) = Self::select_best_endpoints(&results);

        let best_solo_str = best_solo_opt
            .as_ref()
            .map(|r| format!("{}:{}", r.endpoint.host, r.endpoint.port))
            .unwrap_or_else(|| FALLBACK_SOLO_ENDPOINT.to_string());
        let best_pool_str = best_pool_opt
            .as_ref()
            .map(|r| format!("{}:{}", r.endpoint.host, r.endpoint.port))
            .unwrap_or_else(|| FALLBACK_POOL_ENDPOINT.to_string());

        let (strategy, old_cpu_endpoint, plan, new_cpu_endpoint, should_switch_cpu) = {
            let mut coord = self.coordinator.lock().unwrap();
            let state = coord.dashboard_state_mut();
            let old_cpu = state.stratum_url.clone();
            let was_connected = state.stratum_connected;
            let strategy = state.cluster_strategy;

            state.pool_benchmarks = results.clone();
            if best_solo_opt.is_some() {
                state.active_solo_endpoint = best_solo_str.clone();
            }
            if best_pool_opt.is_some() {
                state.active_pool_endpoint = best_pool_str.clone();
            }

            let solo_ep = state.active_solo_endpoint.clone();
            let pool_ep = state.active_pool_endpoint.clone();
            let plan = Self::build_strategy_plan(strategy, &solo_ep, &pool_ep, &results);
            let new_cpu = format!("{}:{}", plan.cpu_host, plan.cpu_port);

            let current_score = results
                .iter()
                .find(|r| format!("{}:{}", r.endpoint.host, r.endpoint.port) == old_cpu)
                .map(|r| (r.reachable, r.authorized, r.score));
            let target_score = results
                .iter()
                .find(|r| format!("{}:{}", r.endpoint.host, r.endpoint.port) == new_cpu)
                .map(|r| (r.reachable, r.authorized, r.score));

            let should_switch = if !auto_switch || old_cpu == new_cpu {
                false
            } else {
                match (current_score, target_score) {
                    (_, Some((false, _, _))) => false,
                    (None, Some((true, _, _))) => !was_connected,
                    (Some((false, _, _)), Some((true, _, _))) => true,
                    (Some((_, false, _)), Some((true, true, _))) => true,
                    (Some((_, _, cur_s)), Some((true, _, new_s))) => {
                        !was_connected || new_s > cur_s + 5.0
                    }
                    _ => false,
                }
            };

            let summary_latency = results
                .iter()
                .find(|r| r.endpoint.host == plan.cpu_host && r.endpoint.port == plan.cpu_port)
                .and_then(|r| r.stratum_latency_ms.or(r.tcp_latency_ms))
                .map(|ms| ms as u32);

            if should_switch {
                state.mining_mode = plan.cpu_mode;
                state.pool_latency_ms = summary_latency;
                coord.set_stratum_url(new_cpu.clone());
                coord.dashboard_state_mut().push_log(format!(
                    "Auto-Switch: {} -> {} (Solo: {}, Pool: {})",
                    old_cpu, new_cpu, best_solo_str, best_pool_str
                ));
            } else {
                state.pool_latency_ms = results
                    .iter()
                    .find(|r| format!("{}:{}", r.endpoint.host, r.endpoint.port) == old_cpu)
                    .and_then(|r| r.stratum_latency_ms.or(r.tcp_latency_ms))
                    .map(|ms| ms as u32)
                    .or(summary_latency);
                coord.dashboard_state_mut().push_log(format!(
                    "Pool-Benchmark fertig ({} Endpunkte): Best Solo={}, Best Pool={}",
                    results.len(),
                    best_solo_str,
                    best_pool_str
                ));
            }

            (strategy, old_cpu, plan, new_cpu, should_switch)
        };

        let reconnected = if should_switch_cpu && self.custom_pool_override.read().await.is_none() {
            let switched = self
                .reconnect_stratum_if_needed(&plan.cpu_host, plan.cpu_port)
                .await;
            switched
        } else {
            false
        };

        self.log_work_event(
            if reconnected {
                "pool_switched"
            } else {
                "pool_benchmark"
            },
            strategy.label_de(),
            if reconnected {
                &new_cpu_endpoint
            } else {
                &old_cpu_endpoint
            },
            serde_json::json!({
                "best_solo": best_solo_str,
                "best_pool": best_pool_str,
                "switched": reconnected,
                "endpoints_tested": results.len(),
            }),
        );

        serde_json::json!({
            "ok": true,
            "best_solo": best_solo_opt,
            "best_pool": best_pool_opt,
            "active_solo_endpoint": best_solo_str,
            "active_pool_endpoint": best_pool_str,
            "switched": reconnected,
            "cpu_endpoint": if reconnected { new_cpu_endpoint } else { old_cpu_endpoint },
            "benchmarks": results,
        })
    }

    /// Flash SPIFFS config (`full_flash = false`) or full NerdMiner V2 firmware (`full_flash = true`)
    /// onto `worker_a`, `worker_b`, or `both`.
    pub async fn flash_boards(
        &self,
        target: &str,
        full_flash: bool,
        btc_override: Option<&str>,
        pool_override: Option<(&str, u16)>,
    ) -> Result<serde_json::Value> {
        let roles: Vec<WorkerRole> = match target.trim().to_ascii_lowercase().as_str() {
            "worker_a" | "a" | "com5" => vec![WorkerRole::WorkerA],
            "worker_b" | "b" | "com6" => vec![WorkerRole::WorkerB],
            "both" | "all" => vec![WorkerRole::WorkerA, WorkerRole::WorkerB],
            other => {
                anyhow::bail!(
                    "Unbekanntes Ziel '{}'. Erlaubt: worker_a, worker_b, both",
                    other
                );
            }
        };

        let (strategy, solo_ep, pool_ep, benchmarks) = {
            let coord = self.coordinator.lock().unwrap();
            let st = coord.dashboard_state();
            (
                st.cluster_strategy,
                st.active_solo_endpoint.clone(),
                st.active_pool_endpoint.clone(),
                st.pool_benchmarks.clone(),
            )
        };
        let plan = Self::build_strategy_plan(strategy, &solo_ep, &pool_ep, &benchmarks);

        let mut results = Vec::with_capacity(roles.len());
        let mut any_succeeded = false;
        let mut hard_error = false;
        let snap = self.device_manager.get_snapshot().await;
        let live_discovered = DeviceDiscovery::discover_connected_devices().unwrap_or_default();
        let is_group_target =
            target.trim().eq_ignore_ascii_case("both") || target.trim().eq_ignore_ascii_case("all");

        for role in roles {
            let role_connected_in_snap = match role {
                WorkerRole::WorkerA => snap.worker_a.as_ref().map(|w| w.connected).unwrap_or(false),
                WorkerRole::WorkerB => snap.worker_b.as_ref().map(|w| w.connected).unwrap_or(false),
                WorkerRole::Unknown => false,
            };
            let role_available =
                role_connected_in_snap || live_discovered.iter().any(|d| d.role == role);

            if !role_available {
                if is_group_target {
                    let msg = format!(
                        "{:?} ist aktuell nicht über USB erkannt (kein Signal am USB-Bus) – übersprungen.",
                        role
                    );
                    results.push(serde_json::json!({
                        "role": format!("{:?}", role),
                        "ok": true,
                        "skipped": true,
                        "connected": false,
                        "message": msg,
                    }));
                } else {
                    hard_error = true;
                    let msg = format!(
                        "{:?} wird von Windows USB aktuell nicht erkannt. Bitte USB-C-Datenkabel prüfen oder am ESP32-C3 die BOOT-Taste gedrückt halten und kurz RST drücken.",
                        role
                    );
                    {
                        let mut coord = self.coordinator.lock().unwrap();
                        coord.dashboard_state_mut().push_log(msg.clone());
                    }
                    results.push(serde_json::json!({
                        "role": format!("{:?}", role),
                        "ok": false,
                        "skipped": true,
                        "connected": false,
                        "error": msg,
                        "message": msg,
                    }));
                }
                continue;
            }

            let (mut cfg, mode_label) = self.config_for_role(role, &plan, btc_override);
            if let Some((host, port)) = pool_override {
                cfg.pool_host = host.to_string();
                cfg.pool_port = port;
            }

            let target_sig = format!("{}:{}|{}", cfg.pool_host, cfg.pool_port, cfg.btc_address);
            let res = self
                .device_manager
                .provision_device(role, cfg.clone(), mode_label, full_flash, None)
                .await;

            match res {
                Ok(output) => {
                    any_succeeded = true;
                    self.provisioned_targets
                        .lock()
                        .await
                        .insert(role, target_sig);
                    let msg = format!(
                        "{:?} {} erfolgreich -> {}:{} ({}, Wallet: {})",
                        role,
                        if full_flash {
                            "Erase & Full-Firmware-Flash"
                        } else {
                            "SPIFFS-Sync"
                        },
                        cfg.pool_host,
                        cfg.pool_port,
                        mode_label,
                        cfg.btc_address
                    );
                    {
                        let mut coord = self.coordinator.lock().unwrap();
                        coord.dashboard_state_mut().push_log(msg.clone());
                    }
                    self.log_work_event(
                        if full_flash {
                            "device_full_flash"
                        } else {
                            "device_spiffs_sync"
                        },
                        strategy.label_de(),
                        &format!("{}:{}", cfg.pool_host, cfg.pool_port),
                        serde_json::json!({
                            "role": format!("{:?}", role),
                            "mode": mode_label,
                            "btc_address": cfg.btc_address,
                            "erased": full_flash,
                            "output": output,
                        }),
                    );
                    results.push(serde_json::json!({
                        "role": format!("{:?}", role),
                        "ok": true,
                        "connected": true,
                        "mode": mode_label,
                        "pool": format!("{}:{}", cfg.pool_host, cfg.pool_port),
                        "btc_address": cfg.btc_address,
                        "message": msg,
                    }));
                }
                Err(err) => {
                    hard_error = true;
                    let msg = format!("{:?} Flash fehlgeschlagen: {}", role, err);
                    {
                        let mut coord = self.coordinator.lock().unwrap();
                        coord.dashboard_state_mut().push_log(msg.clone());
                    }
                    results.push(serde_json::json!({
                        "role": format!("{:?}", role),
                        "ok": false,
                        "error": err.to_string(),
                        "message": msg,
                    }));
                }
            }
        }

        let summary_msg = results
            .iter()
            .filter_map(|r| r["message"].as_str())
            .collect::<Vec<_>>()
            .join(" | ");

        let all_ok = !hard_error
            && (any_succeeded
                || results
                    .iter()
                    .any(|r| r["skipped"].as_bool().unwrap_or(false)));

        let error_val = if all_ok {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(summary_msg.clone())
        };

        Ok(serde_json::json!({
            "ok": all_ok,
            "full_flash": full_flash,
            "erased": full_flash,
            "message": summary_msg,
            "error": error_val,
            "results": results,
        }))
    }
}

/// Start the lightweight HTTP/1.1 Web Control Center server on `127.0.0.1:<port>`.
pub async fn start_web_server(
    port: u16,
    state: ControlCenterState,
) -> Result<(std::net::SocketAddr, tokio::task::JoinHandle<()>)> {
    let bind_addr = format!("127.0.0.1:{}", port);
    let listener = TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("Failed to bind Web Control Center on {}", bind_addr))?;
    let local_addr = listener.local_addr()?;
    info!(
        "SpreadMine Web Control Center listening on http://{}",
        local_addr
    );

    let handle = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _peer)) => {
                    let st = state.clone();
                    tokio::spawn(async move {
                        if let Err(e) = handle_http_connection(stream, st).await {
                            debug!("HTTP connection ended: {}", e);
                        }
                    });
                }
                Err(e) => {
                    warn!("Web server accept error: {}", e);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    });

    Ok((local_addr, handle))
}

#[derive(Debug)]
struct HttpRequest {
    method: String,
    path: String,
    body: Vec<u8>,
    host: String,
    origin: Option<String>,
    content_type: String,
}

async fn read_http_request(stream: &mut TcpStream) -> Result<Option<HttpRequest>> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let header_end;

    loop {
        if buf.len() > 65_536 {
            anyhow::bail!("HTTP header exceeds 64 KiB limit");
        }
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .context("HTTP header read timeout")??;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }

    let header_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_uppercase();
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/").to_string();

    let mut content_length: usize = 0;
    let mut host = String::new();
    let mut origin = None;
    let mut content_type = String::new();
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            match name.trim().to_ascii_lowercase().as_str() {
                "host" => host = val.trim().to_string(),
                "origin" => origin = Some(val.trim().to_string()),
                "content-type" => content_type = val.trim().to_string(),
                _ => {}
            }
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = val.trim().parse::<usize>().unwrap_or(0).min(1_048_576);
            }
        }
    }

    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .context("HTTP body read timeout")??;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    Ok(Some(HttpRequest {
        method,
        path,
        body,
        host,
        origin,
        content_type,
    }))
}

fn permitted_mutation(req: &HttpRequest) -> bool {
    let host = req.host.to_ascii_lowercase();
    let hostname = host.split(':').next().unwrap_or("");
    let loopback = matches!(hostname, "127.0.0.1" | "localhost");
    let same_origin = req
        .origin
        .as_deref()
        .is_none_or(|origin| origin.eq_ignore_ascii_case(&format!("http://{}", req.host)));
    let json = req
        .content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json");
    loopback && same_origin && json
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        status,
        reason,
        content_type,
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;
    Ok(())
}

async fn write_json_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    payload: &serde_json::Value,
) -> Result<()> {
    let bytes = serde_json::to_vec(payload)?;
    write_http_response(
        stream,
        status,
        reason,
        "application/json; charset=utf-8",
        &bytes,
    )
    .await
}

#[derive(Deserialize)]
struct ModeRequest {
    strategy: Option<String>,
    mode: Option<String>,
    sync_esp32: Option<bool>,
    flash_esp32: Option<bool>,
}

#[derive(Deserialize)]
struct FlashRequest {
    target: Option<String>,
    full: Option<bool>,
    mode: Option<String>,
    btc_address: Option<String>,
    pool_host: Option<String>,
    pool_port: Option<u16>,
}

async fn handle_http_connection(mut stream: TcpStream, state: ControlCenterState) -> Result<()> {
    let Some(req) = read_http_request(&mut stream).await? else {
        return Ok(());
    };

    if req.method == "POST" && !permitted_mutation(&req) {
        return write_json_response(
            &mut stream,
            403,
            "Forbidden",
            &serde_json::json!({
                "ok": false, "error": "Nur lokale JSON-Anfragen vom gleichen Ursprung sind erlaubt."
            }),
        )
        .await;
    }

    if req.method == "OPTIONS" {
        return write_http_response(&mut stream, 204, "No Content", "text/plain", b"").await;
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_http_response(
                &mut stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                DASHBOARD_HTML.as_bytes(),
            )
            .await
        }
        ("GET", "/assets/cockpit.css") => {
            write_http_response(
                &mut stream,
                200,
                "OK",
                "text/css; charset=utf-8",
                include_bytes!("ui/cockpit.css"),
            )
            .await
        }
        ("GET", "/assets/cockpit.js") => {
            write_http_response(
                &mut stream,
                200,
                "OK",
                "application/javascript; charset=utf-8",
                include_bytes!("ui/cockpit.js"),
            )
            .await
        }
        ("GET", "/api/status") => {
            let json = state.status_json().await;
            write_json_response(&mut stream, 200, "OK", &json).await
        }
        ("GET", "/api/autonomy") => {
            let mut status = state.autonomy.lock().await.status();
            status["runtime_available"] = serde_json::json!(state.cpu_autonomy_available);
            write_json_response(&mut stream, 200, "OK", &status).await
        }
        ("POST", "/api/autonomy/config")
        | ("POST", "/api/autonomy/start")
        | ("POST", "/api/autonomy/stop") => {
            if req.path == "/api/autonomy/start" && !state.cpu_autonomy_available {
                return write_json_response(&mut stream,400,"Bad Request",
                    &serde_json::json!({"ok":false,"error":"CPU-Automatik erfordert einen Dienststart mit --cpu-mode auto"})).await;
            }
            let value: serde_json::Value = match serde_json::from_slice(&req.body) {
                Ok(value) => value,
                Err(error) => return write_json_response(&mut stream, 400, "Bad Request", &serde_json::json!({ "ok": false, "error": format!("Ungültiges JSON: {}", error) })).await,
            };
            let mut autonomy = state.autonomy.lock().await;
            let result = match req.path.as_str() {
                "/api/autonomy/start" => {
                    match autonomy.configure(serde_json::json!({"enabled": true})) {
                        Ok(()) => autonomy.tick().await,
                        Err(error) => Err(error),
                    }
                }
                "/api/autonomy/stop" => autonomy.disable().await,
                _ => autonomy.configure(value),
            };
            match result {
                Ok(()) => write_json_response(&mut stream, 200, "OK", &serde_json::json!({"ok": true, "autonomy": autonomy.status()})).await,
                Err(error) => write_json_response(&mut stream, 400, "Bad Request", &serde_json::json!({"ok": false, "error": error.to_string(), "autonomy": autonomy.status()})).await,
            }
        }
        ("POST", "/api/mode") => {
            let parsed: ModeRequest = if req.body.is_empty() {
                ModeRequest {
                    strategy: None,
                    mode: None,
                    sync_esp32: None,
                    flash_esp32: None,
                }
            } else {
                match serde_json::from_slice(&req.body) {
                    Ok(v) => v,
                    Err(e) => {
                        return write_json_response(
                            &mut stream,
                            400,
                            "Bad Request",
                            &serde_json::json!({ "ok": false, "error": format!("Ungültiges JSON: {}", e) }),
                        )
                        .await;
                    }
                }
            };

            let raw_strategy = parsed
                .strategy
                .as_deref()
                .or(parsed.mode.as_deref())
                .unwrap_or("");
            let Some(strategy) = ClusterStrategy::from_str_opt(raw_strategy) else {
                return write_json_response(
                    &mut stream,
                    400,
                    "Bad Request",
                    &serde_json::json!({
                        "ok": false,
                        "error": format!("Unbekannte Strategie '{}'. Erlaubt: hybrid, both_solo, both_pool, auto", raw_strategy)
                    }),
                )
                .await;
            };

            let sync_esp32 = parsed.sync_esp32.or(parsed.flash_esp32).unwrap_or(false);
            match state.apply_strategy(strategy, sync_esp32).await {
                Ok(resp) => write_json_response(&mut stream, 200, "OK", &resp).await,
                Err(e) => {
                    let msg = e.to_string();
                    write_json_response(
                        &mut stream,
                        200,
                        "OK",
                        &serde_json::json!({ "ok": false, "error": msg, "message": msg }),
                    )
                    .await
                }
            }
        }
        ("POST", "/api/flash") => {
            let parsed: FlashRequest = if req.body.is_empty() {
                FlashRequest {
                    target: None,
                    full: None,
                    mode: None,
                    btc_address: None,
                    pool_host: None,
                    pool_port: None,
                }
            } else {
                match serde_json::from_slice(&req.body) {
                    Ok(v) => v,
                    Err(e) => {
                        return write_json_response(
                            &mut stream,
                            400,
                            "Bad Request",
                            &serde_json::json!({ "ok": false, "error": format!("Ungültiges JSON: {}", e) }),
                        )
                        .await;
                    }
                }
            };

            let target = parsed.target.as_deref().unwrap_or("both");
            let full_flash = parsed.full.unwrap_or_else(|| {
                parsed
                    .mode
                    .as_deref()
                    .is_some_and(|m| m.eq_ignore_ascii_case("full"))
            });
            let pool_override = parsed
                .pool_host
                .as_deref()
                .map(|h| (h, parsed.pool_port.unwrap_or(3333)));

            match state
                .flash_boards(
                    target,
                    full_flash,
                    parsed.btc_address.as_deref(),
                    pool_override,
                )
                .await
            {
                Ok(resp) => write_json_response(&mut stream, 200, "OK", &resp).await,
                Err(e) => {
                    write_json_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        &serde_json::json!({ "ok": false, "error": e.to_string() }),
                    )
                    .await
                }
            }
        }
        ("POST", "/api/benchmark-pools") => {
            let resp = state.run_pool_benchmark(false).await;
            write_json_response(&mut stream, 200, "OK", &resp).await
        }
        ("POST", "/api/auto-switch") => {
            *state.custom_pool_override.write().await = None;
            let resp = state.run_pool_benchmark(true).await;
            write_json_response(&mut stream, 200, "OK", &resp).await
        }
        _ => {
            write_json_response(
                &mut stream,
                404,
                "Not Found",
                &serde_json::json!({ "ok": false, "error": "Route nicht gefunden" }),
            )
            .await
        }
    }
}

/// Bundled German cockpit, served without external assets or dependencies.
pub const DASHBOARD_HTML: &str = include_str!("ui/index.html");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinator::CoordinatorConfig;
    use tokio::io::{AsyncBufReadExt, BufReader};

    #[test]
    fn only_local_same_origin_json_can_mutate_settings() {
        let mut req = HttpRequest {
            method: "POST".into(),
            path: "/api/autonomy/config".into(),
            body: b"{}".to_vec(),
            host: "127.0.0.1:7878".into(),
            origin: Some("http://127.0.0.1:7878".into()),
            content_type: "application/json; charset=utf-8".into(),
        };
        assert!(permitted_mutation(&req));
        req.origin = Some("https://unrelated.example".into());
        assert!(!permitted_mutation(&req));
        req.origin = Some("null".into());
        assert!(!permitted_mutation(&req));
        req.origin = None;
        assert!(permitted_mutation(&req));
        req.content_type = "text/plain".into();
        assert!(!permitted_mutation(&req));
        req.content_type = "application/json".into();
        req.host = "malicious.example:7878".into();
        assert!(!permitted_mutation(&req));
    }

    async fn send_http_raw(addr: std::net::SocketAddr, request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();

        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        reader.read_line(&mut status_line).await.unwrap();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();

        let mut content_len: usize = 0;
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).await.unwrap();
            if n == 0 || line == "\r\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("content-length") {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
        }

        let mut body = vec![0u8; content_len];
        reader.read_exact(&mut body).await.unwrap();
        (status, String::from_utf8_lossy(&body).to_string())
    }

    #[tokio::test]
    async fn test_web_control_center_routes_and_mode_switch() {
        let coord = Arc::new(Mutex::new(MiningCoordinator::new(CoordinatorConfig {
            num_threads: 1,
            ..Default::default()
        })));
        let dm = Arc::new(DualEsp32Manager::new());
        let stratum = Arc::new(RwLock::new(None));
        let mut state = ControlCenterState::new(
            coord,
            dm,
            stratum,
            None,
            DEFAULT_BITCOIN_ADDRESS.to_string(),
            "spreadmine".to_string(),
            "x".to_string(),
        );

        state.cpu_autonomy_available = false;
        let (addr, handle) = start_web_server(0, state).await.unwrap();
        let (status, body) = send_http_raw(addr,
            "POST /api/autonomy/start HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}").await;
        assert_eq!(status, 400);
        assert!(body.contains("--cpu-mode auto"));

        // 1. GET /
        let (status, html) = send_http_raw(addr, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert_eq!(status, 200);
        assert!(html.contains("SpreadMine Control Center"));
        assert!(html.contains("1 im Pool + 1 Solo"));
        assert!(html.contains("Beide Solo"));
        assert!(html.contains("Beide im Pool"));
        assert!(html.contains("Auto-Smart"));
        assert!(html.contains("wallet-address"));

        // 2. GET /api/status
        let (status, body) =
            send_http_raw(addr, "GET /api/status HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert_eq!(status, 200);
        let status_json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(status_json["ok"], true);
        assert_eq!(status_json["wallet_address"], DEFAULT_BITCOIN_ADDRESS);
        assert_eq!(status_json["strategy"]["id"], "auto");
        assert!(status_json["earnings"]["pool_credit_sats"].is_null());
        assert_eq!(
            status_json["earnings"]["estimate_kind"],
            "theoretical_gross"
        );

        let (status, _) = send_http_raw(
            addr,
            "GET /assets/cockpit.css HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let (status, javascript) = send_http_raw(
            addr,
            "GET /assets/cockpit.js HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(javascript.contains("/api/autonomy/start"));
        let (status, autonomy) = send_http_raw(
            addr,
            "GET /api/autonomy HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let autonomy: serde_json::Value = serde_json::from_str(&autonomy).unwrap();
        assert!(autonomy["enabled"].is_boolean());

        let payload = r#"{"strategy":"both_solo"}"#;
        let cross_origin = format!("POST /api/mode HTTP/1.1\r\nHost: localhost\r\nOrigin: https://unrelated.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", payload.len(), payload);
        assert_eq!(send_http_raw(addr, &cross_origin).await.0, 403);

        // 3. POST /api/mode -> hybrid
        let payload = r#"{"strategy":"hybrid"}"#;
        let req = format!(
            "POST /api/mode HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            payload.len(),
            payload
        );
        let (status, body) = send_http_raw(addr, &req).await;
        assert_eq!(status, 200);
        let mode_json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(mode_json["ok"], true);
        assert_eq!(mode_json["strategy"], "hybrid");
        assert_eq!(mode_json["worker_a"]["mode"], "Solo");
        assert_eq!(mode_json["worker_b"]["mode"], "Pool");

        // 4. POST /api/mode -> invalid
        let bad_payload = r#"{"strategy":"nonsense"}"#;
        let req_bad = format!(
            "POST /api/mode HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            bad_payload.len(),
            bad_payload
        );
        let (status, _) = send_http_raw(addr, &req_bad).await;
        assert_eq!(status, 400);

        // 5. POST /api/flash -> bad target validation returns 400 without touching COM ports
        let flash_bad = r#"{"target":"invalid_board"}"#;
        let req_flash = format!(
            "POST /api/flash HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            flash_bad.len(),
            flash_bad
        );
        let (status, _) = send_http_raw(addr, &req_flash).await;
        assert_eq!(status, 400);

        // 6. GET /nonexistent -> 404
        let (status, _) =
            send_http_raw(addr, "GET /unknown HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert_eq!(status, 404);

        handle.abort();
    }

    #[test]
    fn test_strategy_plan_and_endpoint_selection() {
        use spreadmine_stratum::optimizer::PoolEndpoint;

        let benchmarks = vec![
            PoolBenchmarkResult {
                endpoint: PoolEndpoint {
                    id: "unauth-pool".into(),
                    name: "Unauth Pool".into(),
                    host: "unauth.example.com".into(),
                    port: 3333,
                    kind: PoolKind::Pool,
                    payout_scheme: "PPS".into(),
                    description: "Requires account".into(),
                },
                reachable: true,
                authorized: false,
                tcp_latency_ms: Some(10),
                stratum_latency_ms: Some(12),
                initial_difficulty: Some(1.0),
                score: 95.0, // even if score were artificially higher, authorized wins
            },
            PoolBenchmarkResult {
                endpoint: PoolEndpoint {
                    id: "auth-pool".into(),
                    name: "Public Pool".into(),
                    host: "public-pool.io".into(),
                    port: 21496,
                    kind: PoolKind::Pool,
                    payout_scheme: "Share".into(),
                    description: "OK".into(),
                },
                reachable: true,
                authorized: true,
                tcp_latency_ms: Some(30),
                stratum_latency_ms: Some(35),
                initial_difficulty: Some(0.001),
                score: 88.0,
            },
            PoolBenchmarkResult {
                endpoint: PoolEndpoint {
                    id: "auth-solo".into(),
                    name: "NerdMiner Solo".into(),
                    host: "pool.nerdminer.io".into(),
                    port: 3333,
                    kind: PoolKind::Solo,
                    payout_scheme: "SOLO".into(),
                    description: "OK".into(),
                },
                reachable: true,
                authorized: true,
                tcp_latency_ms: Some(25),
                stratum_latency_ms: Some(28),
                initial_difficulty: Some(0.001),
                score: 89.0,
            },
        ];

        let (best_solo, best_pool) = ControlCenterState::select_best_endpoints(&benchmarks);
        assert_eq!(best_solo.unwrap().endpoint.id, "auth-solo");
        assert_eq!(best_pool.unwrap().endpoint.id, "auth-pool");

        let plan_both_solo = ControlCenterState::build_strategy_plan(
            ClusterStrategy::BothSolo,
            "pool.nerdminer.io:3333",
            "public-pool.io:21496",
            &benchmarks,
        );
        assert_eq!(plan_both_solo.worker_a_mode, "Solo");
        assert_eq!(plan_both_solo.worker_b_mode, "Solo");
        assert_eq!(plan_both_solo.cpu_mode, MiningMode::Solo);

        let plan_both_pool = ControlCenterState::build_strategy_plan(
            ClusterStrategy::BothPool,
            "pool.nerdminer.io:3333",
            "public-pool.io:21496",
            &benchmarks,
        );
        assert_eq!(plan_both_pool.worker_a_mode, "Pool");
        assert_eq!(plan_both_pool.worker_b_mode, "Pool");
        assert_eq!(plan_both_pool.cpu_mode, MiningMode::Pool);
    }
}
