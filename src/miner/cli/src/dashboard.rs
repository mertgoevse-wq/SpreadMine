//! Dashboard and terminal visualization for SpreadMine.
//!
//! Provides a dual-mode interactive visualization:
//! - Simple View (Einfache Ansicht): Designed for beginners and non-technical users,
//!   featuring plain German status indicators, wallet address, total performance,
//!   and simple hardware indicators.
//! - Professional View (Profi-Ansicht): Comprehensive diagnostics with per-thread
//!   execution charts, stratum latency, difficulty metrics, nonce statistics,
//!   and solo block discovery odds.

use spreadmine_device::DualEsp32Snapshot;
use std::collections::VecDeque;

/// View mode of the dashboard: Simple (beginner-friendly) or Professional (deep diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Simple,
    Professional,
}

/// Mining mode: Pool mining (shares submitted to pool) or Solo mining (lottery for full block).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MiningMode {
    #[default]
    Pool,
    Solo,
}

/// Metric snapshot for an individual CPU worker thread.
#[derive(Debug, Clone)]
pub struct ThreadMetric {
    pub id: usize,
    pub is_p_core: bool,
    pub hashes: u64,
    pub hashrate: f64,
}

/// Master state holding all metrics required to render the mining dashboard.
#[derive(Debug, Clone)]
pub struct DashboardState {
    pub view_mode: ViewMode,
    pub mining_mode: MiningMode,
    pub wallet_address: String,
    pub estimated_earnings_sats: u64,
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
    pub stratum_connected: bool,
    pub current_job_id: String,
    pub thread_metrics: Vec<ThreadMetric>,
    pub recent_logs: VecDeque<String>,
    pub esp32_snapshot: Option<DualEsp32Snapshot>,
}

impl Default for DashboardState {
    fn default() -> Self {
        Self {
            view_mode: ViewMode::Simple,
            mining_mode: MiningMode::Pool,
            wallet_address: "1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69".to_string(),
            estimated_earnings_sats: 0,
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
            stratum_connected: false,
            current_job_id: String::new(),
            thread_metrics: Vec::new(),
            recent_logs: VecDeque::with_capacity(10),
            esp32_snapshot: None,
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

    /// Calculates the estimated annual probability of mining a Bitcoin block in Solo mode.
    pub fn calculate_solo_block_chance_annual(&self) -> f64 {
        let esp_hs = self
            .esp32_snapshot
            .as_ref()
            .map(|s| s.combined_hashrate_khs * 1_000.0)
            .unwrap_or(0.0);
        let total_hs = self.current_hashrate + esp_hs;
        if total_hs <= 0.0 {
            return 0.0;
        }
        // Bitcoin global network hashrate estimate ~ 650 EH/s (6.5e20 H/s)
        // 52,560 blocks per year (6 blocks/hour * 24 * 365)
        let network_hashrate = 6.5e20;
        (total_hs / network_hashrate) * 52_560.0 * 100.0
    }

    /// Push an event log to the circular activity buffer.
    pub fn push_log(&mut self, log: String) {
        if self.recent_logs.len() >= 6 {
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

    /// Beginner-friendly view (Einfache Ansicht für Laien).
    pub fn render_simple(&self) -> String {
        let mut out = String::with_capacity(3072);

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
            "│  Bitcoin Wallet: \x1B[1;33m{:<58}\x1B[0m│\n",
            self.wallet_address
        ));
        out.push_str(&format!(
            "│  CPU Tier: {:<20} Job ID: {:<32}│\n",
            self.cpu_tier, self.current_job_id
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
                out.push_str(&format!(
                    "│   * Worker A ({}): \x1B[32m{:.2} kH/s\x1B[0m | Anteile: {:<4} | Temp: {:<6} [NerdMiner v2]│\n",
                    worker_a.port_name, worker_a.stats.hashrate_khs, worker_a.stats.shares, temp_str
                ));
            }
            if let Some(ref worker_b) = snap.worker_b {
                let temp_str = worker_b
                    .stats
                    .temperature
                    .map(|t| format!("{:.1}°C", t))
                    .unwrap_or_else(|| "N/A".to_string());
                out.push_str(&format!(
                    "│   * Worker B ({}): \x1B[32m{:.2} kH/s\x1B[0m | Anteile: {:<4} | Temp: {:<6} [NerdMiner v2]│\n",
                    worker_b.port_name, worker_b.stats.hashrate_khs, worker_b.stats.shares, temp_str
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
        for log in &self.recent_logs {
            let truncated = if log.len() > 72 {
                &log[..72]
            } else {
                log.as_str()
            };
            out.push_str(&format!("│   * {:<71}│\n", truncated));
        }
        if self.recent_logs.is_empty() {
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
            self.stratum_url, self.current_job_id
        ));
        out.push_str(&format!(
            "│  Modus: \x1B[1;36m{:<28}\x1B[0m  Wallet: {:<28}│\n",
            mode_badge, self.wallet_address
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
        let solo_chance = self.calculate_solo_block_chance_annual();
        out.push_str(&format!(
            "│  Best Diff: \x1B[33m{:<12}\x1B[0m  Solo Block-Chance (Jahr): \x1B[33m{:.2e}%\x1B[0m            │\n",
            format_difficulty(self.best_difficulty),
            solo_chance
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
                out.push_str(&format!(
                    "│   Worker A ({}) - Hashrate: \x1B[32m{:.2} kH/s\x1B[0m | Shares: {:<4} | Temp: {:<8}  │\n",
                    worker_a.port_name,
                    worker_a.stats.hashrate_khs,
                    worker_a.stats.shares,
                    temp_str
                ));
            }
            if let Some(ref worker_b) = snap.worker_b {
                let temp_str = worker_b
                    .stats
                    .temperature
                    .map(|t| format!("{:.1}°C", t))
                    .unwrap_or_else(|| "N/A".to_string());
                out.push_str(&format!(
                    "│   Worker B ({}) - Hashrate: \x1B[32m{:.2} kH/s\x1B[0m | Shares: {:<4} | Temp: {:<8}  │\n",
                    worker_b.port_name,
                    worker_b.stats.hashrate_khs,
                    worker_b.stats.shares,
                    temp_str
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
        for log in &self.recent_logs {
            let truncated = if log.len() > 72 {
                &log[..72]
            } else {
                log.as_str()
            };
            out.push_str(&format!("│   * {:<71}│\n", truncated));
        }
        if self.recent_logs.is_empty() {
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
