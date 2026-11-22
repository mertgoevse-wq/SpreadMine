//! Dashboard and terminal visualization for SpreadMine.
//!
//! Provides a dual-mode interactive visualization:
//! - Simple View (Einfache Ansicht): Designed for beginners and non-technical users,
//!   featuring plain German status indicators, wallet address, total performance,
//!   cluster strategy, earnings summary, and simple hardware indicators.
//! - Professional View (Profi-Ansicht): Comprehensive diagnostics with per-thread
//!   execution charts, stratum latency, difficulty metrics, pool/solo endpoints,
//!   and solo block discovery odds.

use serde::{Deserialize, Serialize};
use spreadmine_device::DualEsp32Snapshot;
use spreadmine_stratum::optimizer::PoolBenchmarkResult;
use std::collections::VecDeque;
use std::fmt;

/// Bitcoin block subsidy (post-2024 halving).
pub const BITCOIN_BLOCK_REWARD_BTC: f64 = 3.125;
/// Satoshis per BTC.
pub const SATS_PER_BTC: f64 = 100_000_000.0;
/// Default BTC/EUR reference exchange rate for EUR estimates.
pub const DEFAULT_BTC_PRICE_EUR: f64 = 85_000.0;
/// Default global Bitcoin network hashrate estimate in EH/s (650 EH/s = 6.5e20 H/s).
pub const DEFAULT_NETWORK_HASHRATE_EHS: f64 = 650.0;
/// Maximum number of activity log lines retained in memory.
const MAX_RECENT_LOGS: usize = 40;
/// Number of recent activity log lines rendered in the terminal box.
const TERMINAL_LOG_LINES: usize = 6;

/// View mode of the dashboard: Simple (beginner-friendly) or Professional (deep diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ViewMode {
    #[default]
    Simple,
    Professional,
}

#[cfg(test)]
mod evidence_tests {
    use super::*;

    #[test]
    fn theoretical_work_does_not_claim_credit_or_profit() {
        let mut state = DashboardState {
            current_hashrate: 1_000_000.0,
            ..Default::default()
        };
        state.accumulate_earnings(86_400.0);
        let summary = serde_json::to_value(state.earnings_summary()).unwrap();
        assert_eq!(summary["estimate_kind"], "theoretical_gross");
        assert!(summary["daily_projection_sats"].as_f64().unwrap() > 0.0);
        assert!(summary["pool_credit_sats"].is_null());
        assert!(summary["paid_out_sats"].is_null());
        assert!(summary["net_profit_eur"].is_null());
    }

    #[test]
    fn pool_cpu_does_not_increase_solo_odds() {
        let mut state = DashboardState {
            current_hashrate: 1_000_000.0,
            stratum_connected: true,
            ..Default::default()
        };
        assert_eq!(state.calculate_solo_block_chance_annual(), 0.0);
        state.mining_mode = MiningMode::Solo;
        assert!(state.calculate_solo_block_chance_annual() > 0.0);
        state.stratum_connected = false;
        assert_eq!(state.calculate_solo_block_chance_annual(), 0.0);
    }
}

/// Mining mode: Pool mining (shares submitted to pool) or Solo mining (lottery for full block).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MiningMode {
    #[default]
    Pool,
    Solo,
}

/// Cluster-wide mining allocation strategy across PC CPU + Worker A + Worker B.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ClusterStrategy {
    /// 1 worker in Pool + 1 worker Solo (plus PC CPU)
    HybridSplit,
    /// Both ESP32 workers and PC CPU mining Solo (3.125 BTC lottery)
    BothSolo,
    /// Both ESP32 workers and PC CPU mining in a shared Pool
    BothPool,
    /// Smart automatic selection & pool failover/optimization
    #[default]
    AutoOptimal,
}

impl ClusterStrategy {
    /// Human-readable German label for UI & terminal display.
    pub fn label_de(&self) -> &'static str {
        match self {
            ClusterStrategy::HybridSplit => "1 im Pool + 1 Solo",
            ClusterStrategy::BothSolo => "Beide Solo",
            ClusterStrategy::BothPool => "Beide im Pool",
            ClusterStrategy::AutoOptimal => "Auto-Smart",
        }
    }

    /// Detailed German explanation for the Web Control Center.
    pub fn description_de(&self) -> &'static str {
        match self {
            ClusterStrategy::HybridSplit => {
                "Worker A sucht im Solo-Modus nach einem 3.125 BTC Block, Worker B und CPU erhalten das konfigurierte Pool-Ziel. Eine Auszahlung ist damit nicht nachgewiesen."
            }
            ClusterStrategy::BothSolo => {
                "Alle Geräte (PC + beide ESP32-C3) schürfen im Solo-Lotterie-Modus auf volle 3.125 BTC Block-Chance."
            }
            ClusterStrategy::BothPool => {
                "Alle Geräte erhalten das Pool-Ziel. Vergütung und Zugang hängen vom Anbieter und Konto ab."
            }
            ClusterStrategy::AutoOptimal => {
                "Automatische Endpunktwahl anhand von Erreichbarkeit, Autorisierung und Latenz. Kein Profitnachweis."
            }
        }
    }

    /// Canonical API / CLI identifier string.
    pub fn as_api_str(&self) -> &'static str {
        match self {
            ClusterStrategy::HybridSplit => "hybrid",
            ClusterStrategy::BothSolo => "both_solo",
            ClusterStrategy::BothPool => "both_pool",
            ClusterStrategy::AutoOptimal => "auto",
        }
    }

    /// Parse strategy from CLI flags or API payloads (case-insensitive).
    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "auto_optimal" | "auto-optimal" | "auto-smart" | "autosmart" | "smart" => {
                Some(ClusterStrategy::AutoOptimal)
            }
            "hybrid" | "hybrid_split" | "hybrid-split" | "split" | "1+1" => {
                Some(ClusterStrategy::HybridSplit)
            }
            "both_solo" | "both-solo" | "solo" | "beide_solo" | "beide solo" => {
                Some(ClusterStrategy::BothSolo)
            }
            "both_pool" | "both-pool" | "pool" | "beide_pool" | "beide im pool" => {
                Some(ClusterStrategy::BothPool)
            }
            _ => None,
        }
    }
}

impl fmt::Display for ClusterStrategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label_de())
    }
}

/// Computed work, revenue, and solo odds metrics for the current cluster.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EarningsSummary {
    /// Estimates describe theoretical gross work value, never a pool balance.
    pub estimate_kind: &'static str,
    pub pool_credit_sats: Option<f64>,
    pub paid_out_sats: Option<f64>,
    pub net_profit_eur: Option<f64>,
    pub btc_price_eur_assumption: f64,
    pub network_hashrate_ehs_assumption: f64,
    pub assumptions_are_live: bool,
    pub fees_and_power_included: bool,
    pub estimated_earnings_sats: u64,
    pub estimated_earnings_btc: f64,
    pub estimated_earnings_eur: f64,
    pub daily_projection_sats: f64,
    pub daily_projection_btc: f64,
    pub daily_projection_eur: f64,
    pub solo_block_chance_annual_pct: f64,
    pub solo_expected_value_btc_year: f64,
    pub solo_expected_value_eur_year: f64,
    pub solo_odds_one_in_n_year: Option<f64>,
    pub block_reward_btc: f64,
    pub total_cluster_hashrate_hs: f64,
}

/// Metric snapshot for an individual CPU worker thread.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadMetric {
    pub id: usize,
    pub is_p_core: bool,
    pub hashes: u64,
    pub hashrate: f64,
}

/// Master state holding all metrics required to render the mining dashboard.
#[derive(Debug, Clone, Serialize)]
pub struct DashboardState {
    pub view_mode: ViewMode,
    pub mining_mode: MiningMode,
    pub cluster_strategy: ClusterStrategy,
    pub wallet_address: String,
    pub estimated_earnings_sats: u64,
    pub earnings_accumulator_sats: f64,
    pub btc_price_eur: f64,
    pub network_hashrate_ehs: f64,
    pub pool_latency_ms: Option<u32>,
    pub uptime_secs: u64,
    pub total_hashes: u64,
    pub current_hashrate: f64,
    pub peak_hashrate: f64,
    pub shares_accepted: u64,
    pub shares_rejected: u64,
    pub target_difficulty: f64,
    pub best_difficulty: f64,
    pub active_threads: usize,
    pub cpu_tier: &'static str,
    pub stratum_url: String,
    pub active_solo_endpoint: String,
    pub active_pool_endpoint: String,
    pub stratum_connected: bool,
    pub current_job_id: String,
    pub lifetime_hashes: u64,
    pub lifetime_shares: u64,
    pub lifetime_uptime_secs: u64,
    pub thread_metrics: Vec<ThreadMetric>,
    pub recent_logs: VecDeque<String>,
    pub esp32_snapshot: Option<DualEsp32Snapshot>,
    pub pool_benchmarks: Vec<PoolBenchmarkResult>,
}

impl Default for DashboardState {
    fn default() -> Self {
        Self {
            view_mode: ViewMode::Simple,
            mining_mode: MiningMode::Pool,
            cluster_strategy: ClusterStrategy::AutoOptimal,
            wallet_address: "1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69".to_string(),
            estimated_earnings_sats: 0,
            earnings_accumulator_sats: 0.0,
            btc_price_eur: DEFAULT_BTC_PRICE_EUR,
            network_hashrate_ehs: DEFAULT_NETWORK_HASHRATE_EHS,
            pool_latency_ms: None,
            uptime_secs: 0,
            total_hashes: 0,
            current_hashrate: 0.0,
            peak_hashrate: 0.0,
            shares_accepted: 0,
            shares_rejected: 0,
            target_difficulty: 1.0,
            best_difficulty: 0.0,
            active_threads: 0,
            cpu_tier: "Generic",
            stratum_url: String::new(),
            active_solo_endpoint: "pool.nerdminer.io:3333".to_string(),
            active_pool_endpoint: "public-pool.io:21496".to_string(),
            stratum_connected: false,
            current_job_id: String::new(),
            lifetime_hashes: 0,
            lifetime_shares: 0,
            lifetime_uptime_secs: 0,
            thread_metrics: Vec::new(),
            recent_logs: VecDeque::with_capacity(MAX_RECENT_LOGS),
            esp32_snapshot: None,
            pool_benchmarks: Vec::new(),
        }
    }
}

pub fn format_hashrate(hashrate: f64) -> String {
    if hashrate >= 1_000_000_000.0 {
        format!("{:.2} GH/s", hashrate / 1_000_000_000.0)
    } else if hashrate >= 1_000_000.0 {
        format!("{:.2} MH/s", hashrate / 1_000_000.0)
    } else if hashrate >= 1_000.0 {
        format!("{:.2} kH/s", hashrate / 1_000.0)
    } else {
        format!("{:.2} H/s", hashrate)
    }
}

pub fn format_uptime(secs: u64) -> String {
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}", hours, mins, s)
}

pub fn format_difficulty(diff: f64) -> String {
    if diff >= 1_000_000.0 {
        format!("{:.2}M", diff / 1_000_000.0)
    } else if diff >= 1_000.0 {
        format!("{:.2}k", diff / 1_000.0)
    } else {
        format!("{:.2}", diff)
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let count = input.chars().count();
    if count <= max_chars {
        input.to_string()
    } else if max_chars > 3 {
        let mut s: String = input.chars().take(max_chars - 3).collect();
        s.push_str("...");
        s
    } else {
        input.chars().take(max_chars).collect()
    }
}

fn format_board_tag(assigned_mode: &str, assigned_pool: &str, assigned_port: u16) -> String {
    let mode = if assigned_mode.trim().is_empty() {
        "NerdMiner v2"
    } else {
        assigned_mode.trim()
    };
    if assigned_pool.trim().is_empty() {
        format!("[NerdMiner v2 | {}]", mode)
    } else if assigned_port > 0 {
        format!(
            "[NerdMiner v2 | {} @ {}:{}]",
            mode,
            assigned_pool.trim(),
            assigned_port
        )
    } else {
        format!("[NerdMiner v2 | {} @ {}]", mode, assigned_pool.trim())
    }
}

impl DashboardState {
    /// Toggle between Simple and Professional view.
    pub fn toggle_view_mode(&mut self) {
        self.view_mode = match self.view_mode {
            ViewMode::Simple => ViewMode::Professional,
            ViewMode::Professional => ViewMode::Simple,
        };
    }

    /// Toggle between Pool and Solo mining mode.
    pub fn toggle_mining_mode(&mut self) {
        self.mining_mode = match self.mining_mode {
            MiningMode::Pool => MiningMode::Solo,
            MiningMode::Solo => MiningMode::Pool,
        };
    }

    /// Set the cluster-wide strategy and synchronize the primary `MiningMode`.
    pub fn set_cluster_strategy(&mut self, strategy: ClusterStrategy) {
        self.cluster_strategy = strategy;
        self.mining_mode = match strategy {
            ClusterStrategy::BothSolo => MiningMode::Solo,
            ClusterStrategy::BothPool
            | ClusterStrategy::HybridSplit
            | ClusterStrategy::AutoOptimal => MiningMode::Pool,
        };
    }

    /// Combined PC CPU + dual ESP32-C3 hashrate in H/s.
    pub fn total_cluster_hashrate_hs(&self) -> f64 {
        let esp_hs = self
            .esp32_snapshot
            .as_ref()
            .map(|s| s.combined_hashrate_khs.max(0.0) * 1_000.0)
            .unwrap_or(0.0);
        self.current_hashrate.max(0.0) + esp_hs
    }

    /// Calculates the estimated annual probability (%) of mining a Bitcoin block in Solo mode.
    pub fn calculate_solo_block_chance_annual(&self) -> f64 {
        // A configured cluster strategy is not proof that every device mines Solo.
        let mut total_hs = if self.mining_mode == MiningMode::Solo && self.stratum_connected {
            self.current_hashrate.max(0.0)
        } else {
            0.0
        };
        if let Some(snap) = &self.esp32_snapshot {
            for worker in [&snap.worker_a, &snap.worker_b].into_iter().flatten() {
                if worker.connected && worker.assigned_mode.eq_ignore_ascii_case("solo") {
                    total_hs += worker.stats.hashrate_khs.max(0.0) * 1_000.0;
                }
            }
        }
        if total_hs <= 0.0 || self.network_hashrate_ehs <= 0.0 {
            return 0.0;
        }
        // Bitcoin global network hashrate estimate ~ 650 EH/s (6.5e20 H/s)
        // 52,560 blocks per year (6 blocks/hour * 24 * 365)
        let network_hashrate = self.network_hashrate_ehs * 1e18;
        (total_hs / network_hashrate) * 52_560.0 * 100.0
    }

    /// Compute current earnings, daily projection, and annual Solo expected value metrics.
    pub fn earnings_summary(&self) -> EarningsSummary {
        let total_hs = self.total_cluster_hashrate_hs();
        let network_hs = (self.network_hashrate_ehs.max(1.0)) * 1e18;
        let share_of_network = if total_hs > 0.0 {
            total_hs / network_hs
        } else {
            0.0
        };

        let daily_projection_btc = share_of_network * 144.0 * BITCOIN_BLOCK_REWARD_BTC;
        let daily_projection_sats = daily_projection_btc * SATS_PER_BTC;
        let daily_projection_eur = daily_projection_btc * self.btc_price_eur;

        let annual_chance_pct = self.calculate_solo_block_chance_annual();
        let annual_prob = annual_chance_pct / 100.0;
        let solo_expected_value_btc_year = annual_prob * BITCOIN_BLOCK_REWARD_BTC;
        let solo_expected_value_eur_year = solo_expected_value_btc_year * self.btc_price_eur;
        let solo_odds_one_in_n_year = if annual_prob > 0.0 {
            Some(1.0 / annual_prob)
        } else {
            None
        };

        let estimated_earnings_btc = (self.estimated_earnings_sats as f64) / SATS_PER_BTC;
        let estimated_earnings_eur = estimated_earnings_btc * self.btc_price_eur;

        EarningsSummary {
            estimate_kind: "theoretical_gross",
            pool_credit_sats: None,
            paid_out_sats: None,
            net_profit_eur: None,
            btc_price_eur_assumption: self.btc_price_eur,
            network_hashrate_ehs_assumption: self.network_hashrate_ehs,
            assumptions_are_live: false,
            fees_and_power_included: false,
            estimated_earnings_sats: self.estimated_earnings_sats,
            estimated_earnings_btc,
            estimated_earnings_eur,
            daily_projection_sats,
            daily_projection_btc,
            daily_projection_eur,
            solo_block_chance_annual_pct: annual_chance_pct,
            solo_expected_value_btc_year,
            solo_expected_value_eur_year,
            solo_odds_one_in_n_year,
            block_reward_btc: BITCOIN_BLOCK_REWARD_BTC,
            total_cluster_hashrate_hs: total_hs,
        }
    }

    /// Accumulate theoretical fractional satoshis over `delta_secs` and update `estimated_earnings_sats`.
    pub fn accumulate_earnings(&mut self, delta_secs: f64) {
        if delta_secs <= 0.0 {
            return;
        }
        let summary = self.earnings_summary();
        let sats_per_sec = summary.daily_projection_sats / 86_400.0;
        self.earnings_accumulator_sats += sats_per_sec * delta_secs;
        let whole_sats = self.earnings_accumulator_sats.floor() as u64;
        if whole_sats > self.estimated_earnings_sats {
            self.estimated_earnings_sats = whole_sats;
        }
    }

    /// Push an event log to the circular activity buffer.
    pub fn push_log(&mut self, log: String) {
        if self.recent_logs.len() >= MAX_RECENT_LOGS {
            self.recent_logs.pop_front();
        }
        self.recent_logs.push_back(log);
    }

    /// Renders the dashboard according to the current `ViewMode`.
    pub fn render_to_string(&self) -> String {
        match self.view_mode {
            ViewMode::Simple => self.render_simple(),
            ViewMode::Professional => self.render_professional(),
        }
    }

    fn tail_logs_for_terminal(&self) -> Vec<&String> {
        let len = self.recent_logs.len();
        let skip = len.saturating_sub(TERMINAL_LOG_LINES);
        self.recent_logs.iter().skip(skip).collect()
    }

    /// Beginner-friendly view (Einfache Ansicht für Laien).
    pub fn render_simple(&self) -> String {
        let mut out = String::with_capacity(4096);

        let status_str = if self.stratum_connected {
            "\x1B[1;32m● ONLINE (Verbunden)\x1B[0m"
        } else {
            "\x1B[1;31m○ OFFLINE (Suche Verbindung...)\x1B[0m"
        };

        let mode_str = match self.mining_mode {
            MiningMode::Pool => {
                "\x1B[1;36mPOOL-MINING (Gemeinschaftsschürfen - Regelmäßige Anteile)\x1B[0m"
            }
            MiningMode::Solo => "\x1B[1;33mSOLO-MINING (Lotterie - 3.125 BTC Block-Chance)\x1B[0m",
        };

        let earnings = self.earnings_summary();

        out.push_str(
            "┌──────────────────────────────────────────────────────────────────────────────┐\n",
        );
        out.push_str("│  \x1B[1;36mSpreadMine Bitcoin Miner\x1B[0m | \x1B[1;32m[EINFACHE ANSICHT - FÜR EINSTEIGER]\x1B[0m               │\n");
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );
        out.push_str(&format!("│  Status: {:<67}│\n", status_str));
        out.push_str(&format!("│  Modus:  {:<67}│\n", mode_str));
        out.push_str(&format!(
            "│  Strategie: \x1B[1;35m{:<24}\x1B[0m Solo: {:<32}│\n",
            self.cluster_strategy.label_de(),
            truncate_chars(&self.active_solo_endpoint, 31)
        ));
        out.push_str(&format!(
            "│  Bitcoin Wallet: \x1B[1;33m{:<58}\x1B[0m│\n",
            truncate_chars(&self.wallet_address, 58)
        ));
        out.push_str(&format!(
            "│  CPU Tier: {:<20} Job ID: {:<32}│\n",
            self.cpu_tier,
            truncate_chars(&self.current_job_id, 32)
        ));
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );

        // Key Performance Indicator Box
        let total_shares = self.shares_accepted + self.shares_rejected;
        out.push_str("│  \x1B[1mÜBERSICHT RECHENLEISTUNG & ERTRAG:\x1B[0m                                          │\n");
        out.push_str(&format!(
            "│  * Aktuelle Rechenleistung: \x1B[1;32m{:<12}\x1B[0m (Spitze: {:<10})                 │\n",
            format_hashrate(self.current_hashrate),
            format_hashrate(self.peak_hashrate)
        ));
        out.push_str(&format!(
            "│  * Shares: {} (Gültige Anteile: \x1B[32m{}\x1B[0m, Abgelehnt: \x1B[31m{}\x1B[0m)                   │\n",
            total_shares, self.shares_accepted, self.shares_rejected
        ));
        out.push_str(&format!(
            "│  * Berechnete Hashes: \x1B[1m{:<15}\x1B[0m Laufzeit: {:<20}     │\n",
            self.total_hashes,
            format_uptime(self.uptime_secs)
        ));
        out.push_str(&format!(
            "│  * Theoretischer Bruttoertrag: {} Sats ({:.8} BTC / {:.4} EUR) | EV: {:.4} EUR/J     │\n",
            earnings.estimated_earnings_sats,
            earnings.estimated_earnings_btc,
            earnings.estimated_earnings_eur,
            earnings.solo_expected_value_eur_year
        ));
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );

        // Connected Hardware
        out.push_str("│  \x1B[1mANGESCHLOSSENE HARDWARE (ESP32-C3 & PC-PROZESSOR):\x1B[0m                         │\n");
        if let Some(ref snap) = self.esp32_snapshot {
            out.push_str("│  ESP32-C3 Hardware Accelerators (Dual USB-CDC / NerdMiner v2):               │\n");
            if let Some(ref worker_a) = snap.worker_a {
                let temp_str = worker_a
                    .stats
                    .temperature
                    .map(|t| format!("{:.1}°C", t))
                    .unwrap_or_else(|| "N/A".to_string());
                let tag = format_board_tag(
                    &worker_a.assigned_mode,
                    &worker_a.assigned_pool,
                    worker_a.assigned_port,
                );
                out.push_str(&format!(
                    "│   * Worker A ({}): \x1B[32m{:.2} kH/s\x1B[0m | Anteile: {:<4} | Temp: {:<6} {}│\n",
                    worker_a.port_name,
                    worker_a.stats.hashrate_khs,
                    worker_a.stats.shares,
                    temp_str,
                    truncate_chars(&tag, 26)
                ));
            }
            if let Some(ref worker_b) = snap.worker_b {
                let temp_str = worker_b
                    .stats
                    .temperature
                    .map(|t| format!("{:.1}°C", t))
                    .unwrap_or_else(|| "N/A".to_string());
                let tag = format_board_tag(
                    &worker_b.assigned_mode,
                    &worker_b.assigned_pool,
                    worker_b.assigned_port,
                );
                out.push_str(&format!(
                    "│   * Worker B ({}): \x1B[32m{:.2} kH/s\x1B[0m | Anteile: {:<4} | Temp: {:<6} {}│\n",
                    worker_b.port_name,
                    worker_b.stats.hashrate_khs,
                    worker_b.stats.shares,
                    temp_str,
                    truncate_chars(&tag, 26)
                ));
            }
            out.push_str(&format!(
                "│   * Gesamtleistung ESP32: \x1B[1;32m{:.2} kH/s\x1B[0m | Gesamt-Anteile: {:<15}│\n",
                snap.combined_hashrate_khs, snap.total_shares
            ));
        } else {
            out.push_str("│   * ESP32 Boards: Suche nach USB-Verbindungen (COM5/COM6)...                 │\n");
        }
        out.push_str(&format!(
            "│   * PC-Hauptprozessor: {} Threads aktiv ({})                          │\n",
            self.active_threads, self.cpu_tier
        ));
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );

        // Easy Log Feed
        out.push_str("│  \x1B[1mLETZTE AKTIVITÄTEN:\x1B[0m                                                         │\n");
        let term_logs = self.tail_logs_for_terminal();
        for log in &term_logs {
            let truncated = truncate_chars(log, 72);
            out.push_str(&format!("│   * {:<71}│\n", truncated));
        }
        if term_logs.is_empty() {
            out.push_str("│   * Mining läuft stabil. Daten werden fortlaufend aktualisiert...            │\n");
        }
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );
        out.push_str(
            "│  STEUERUNG: [V] Ansicht wechseln (Einfach/Profi)  | [M] Modus (Pool/Solo)    │\n",
        );
        out.push_str(
            "└──────────────────────────────────────────────────────────────────────────────┘\n",
        );

        out
    }

    /// Technical view with detailed metrics (Profi-Ansicht).
    pub fn render_professional(&self) -> String {
        let mut out = String::with_capacity(4096);

        let status_str = if self.stratum_connected {
            "\x1B[32m● ONLINE\x1B[0m"
        } else {
            "\x1B[31m○ OFFLINE\x1B[0m"
        };

        let mode_badge = match self.mining_mode {
            MiningMode::Pool => "POOL-MINING (Stratum v1)",
            MiningMode::Solo => "SOLO-MINING (Lotterie)",
        };

        let earnings = self.earnings_summary();

        out.push_str(
            "┌──────────────────────────────────────────────────────────────────────────────┐\n",
        );
        out.push_str("│  \x1B[1;36mSpreadMine Bitcoin Miner v0.1.0\x1B[0m - \x1B[1;35m[PROFI-ANSICHT - DETAILMETRIKEN]\x1B[0m         │\n");
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );

        out.push_str(&format!(
            "│  CPU Tier: \x1B[33m{:<14}\x1B[0m  Threads: \x1B[33m{:<3}\x1B[0m  Uptime: \x1B[33m{:<10}\x1B[0m  Stratum: {:<14}│\n",
            self.cpu_tier,
            self.active_threads,
            format_uptime(self.uptime_secs),
            status_str
        ));
        out.push_str(&format!(
            "│  Endpoint: {:<26}  Job ID: \x1B[35m{:<29}\x1B[0m│\n",
            truncate_chars(&self.stratum_url, 26),
            truncate_chars(&self.current_job_id, 29)
        ));
        out.push_str(&format!(
            "│  Modus: \x1B[1;36m{:<28}\x1B[0m  Wallet: {:<28}│\n",
            mode_badge,
            truncate_chars(&self.wallet_address, 28)
        ));
        out.push_str(&format!(
            "│  Strategie: {:<22}  Solo: {:<18} Pool: {:<14}│\n",
            self.cluster_strategy.label_de(),
            truncate_chars(&self.active_solo_endpoint, 18),
            truncate_chars(&self.active_pool_endpoint, 14)
        ));
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );

        // Hashrate, Difficulty & Economics
        out.push_str(&format!(
            "│  Hashrate: \x1B[1;32m{:<14}\x1B[0m  Peak: \x1B[32m{:<14}\x1B[0m  Total Hashes: \x1B[1;37m{:<13}\x1B[0m│\n",
            format_hashrate(self.current_hashrate),
            format_hashrate(self.peak_hashrate),
            self.total_hashes
        ));
        out.push_str(&format!(
            "│  Shares: {} (Accepted: \x1B[32m{}\x1B[0m, Rejected: \x1B[31m{}\x1B[0m)  Target Diff: {:<8}│\n",
            self.shares_accepted + self.shares_rejected,
            self.shares_accepted,
            self.shares_rejected,
            format_difficulty(self.target_difficulty)
        ));
        out.push_str(&format!(
            "│  Best Diff: \x1B[33m{:<12}\x1B[0m  Solo Block-Chance (Jahr): \x1B[33m{:.2e}%\x1B[0m            │\n",
            format_difficulty(self.best_difficulty),
            earnings.solo_block_chance_annual_pct
        ));
        out.push_str(&format!(
            "│  Theoretisch: {} sats ({:.8} BTC / {:.4} EUR) | Daily: {:.4} sats/d  │\n",
            earnings.estimated_earnings_sats,
            earnings.estimated_earnings_btc,
            earnings.estimated_earnings_eur,
            earnings.daily_projection_sats
        ));
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );

        // Per-Thread Breakdown
        out.push_str("│  \x1B[1mThread Performance Breakdown:\x1B[0m                                               │\n");
        for tm in &self.thread_metrics {
            let core_type = if tm.is_p_core { "P-Core" } else { "E-Core" };
            let bar_len = if self.current_hashrate > 0.0 {
                ((tm.hashrate / self.current_hashrate) * 20.0).clamp(1.0, 20.0) as usize
            } else {
                0
            };
            let bar = "█".repeat(bar_len);
            let empty = "░".repeat(20 - bar_len);

            out.push_str(&format!(
                "│   #{:<2} [{:<6}] {:>10}  {:>11}  \x1B[34m{}{}\x1B[0m          │\n",
                tm.id,
                core_type,
                format_hashrate(tm.hashrate),
                format!("{} h", tm.hashes),
                bar,
                empty
            ));
        }
        if self.thread_metrics.is_empty() {
            out.push_str("│   (No active worker threads reported)                                        │\n");
        }
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );

        // ESP32 Hardware Accelerators
        if let Some(ref snap) = self.esp32_snapshot {
            out.push_str("│  \x1B[1mESP32-C3 Hardware Accelerators (Dual USB-CDC / NerdMiner v2):\x1B[0m               │\n");
            if let Some(ref worker_a) = snap.worker_a {
                let temp_str = worker_a
                    .stats
                    .temperature
                    .map(|t| format!("{:.1}°C", t))
                    .unwrap_or_else(|| "N/A".to_string());
                let tag = format_board_tag(
                    &worker_a.assigned_mode,
                    &worker_a.assigned_pool,
                    worker_a.assigned_port,
                );
                out.push_str(&format!(
                    "│   Worker A ({}) - Hashrate: \x1B[32m{:.2} kH/s\x1B[0m | Shares: {:<4} | Temp: {:<7} {}│\n",
                    worker_a.port_name,
                    worker_a.stats.hashrate_khs,
                    worker_a.stats.shares,
                    temp_str,
                    truncate_chars(&tag, 26)
                ));
            }
            if let Some(ref worker_b) = snap.worker_b {
                let temp_str = worker_b
                    .stats
                    .temperature
                    .map(|t| format!("{:.1}°C", t))
                    .unwrap_or_else(|| "N/A".to_string());
                let tag = format_board_tag(
                    &worker_b.assigned_mode,
                    &worker_b.assigned_pool,
                    worker_b.assigned_port,
                );
                out.push_str(&format!(
                    "│   Worker B ({}) - Hashrate: \x1B[32m{:.2} kH/s\x1B[0m | Shares: {:<4} | Temp: {:<7} {}│\n",
                    worker_b.port_name,
                    worker_b.stats.hashrate_khs,
                    worker_b.stats.shares,
                    temp_str,
                    truncate_chars(&tag, 26)
                ));
            }
            out.push_str(&format!(
                "│   Combined ESP32 Hashrate: \x1B[1;32m{:.2} kH/s\x1B[0m  Total Shares: {:<19}│\n",
                snap.combined_hashrate_khs, snap.total_shares
            ));
            out.push_str("├──────────────────────────────────────────────────────────────────────────────┤\n");
        }

        // Recent Activity Logs
        out.push_str("│  \x1B[1mRecent Activity Logs:\x1B[0m                                                       │\n");
        let term_logs = self.tail_logs_for_terminal();
        for log in &term_logs {
            let truncated = truncate_chars(log, 72);
            out.push_str(&format!("│   * {:<71}│\n", truncated));
        }
        if term_logs.is_empty() {
            out.push_str("│   * Initializing SpreadMine core mining subsystem...                         │\n");
        }
        out.push_str(
            "├──────────────────────────────────────────────────────────────────────────────┤\n",
        );
        out.push_str(
            "│  SHORTCUTS: [V] Toggle Simple/Pro View  |  [M] Toggle Solo/Pool Mode         │\n",
        );
        out.push_str(
            "└──────────────────────────────────────────────────────────────────────────────┘\n",
        );

        out
    }
}
