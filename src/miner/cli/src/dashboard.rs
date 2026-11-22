//! Dashboard and terminal visualization for SpreadMine.

use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct ThreadMetric {
    pub id: usize,
    pub is_p_core: bool,
    pub hashes: u64,
    pub hashrate: f64,
}

#[derive(Debug, Clone)]
pub struct DashboardState {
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
}

impl Default for DashboardState {
    fn default() -> Self {
        Self {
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
    pub fn push_log(&mut self, log: String) {
        if self.recent_logs.len() >= 6 {
            self.recent_logs.pop_front();
        }
        self.recent_logs.push_back(log);
    }

    pub fn render_to_string(&self) -> String {
        let mut out = String::with_capacity(2048);

        let status_str = if self.stratum_connected {
            "\x1B[32m● ONLINE\x1B[0m"
        } else {
            "\x1B[31m○ OFFLINE\x1B[0m"
        };

        // Header Box
        out.push_str("┌──────────────────────────────────────────────────────────────────────────────┐\n");
        out.push_str("│  \x1B[1;36mSpreadMine Bitcoin Miner v0.1.0\x1B[0m - High Performance SHA-256d Engine      │\n");
        out.push_str("├──────────────────────────────────────────────────────────────────────────────┤\n");

        // Hardware & Status Row
        out.push_str(&format!(
            "│  CPU Tier: \x1B[33m{:<14}\x1B[0m  Threads: \x1B[33m{:<3}\x1B[0m  Uptime: \x1B[33m{:<10}\x1B[0m  Stratum: {:<14}│\n",
            self.cpu_tier,
            self.active_threads,
            format_uptime(self.uptime_secs),
            status_str
        ));
        out.push_str(&format!(
            "│  Endpoint: {:<26}  Job ID: \x1B[35m{:<29}\x1B[0m│\n",
            self.stratum_url,
            self.current_job_id
        ));
        out.push_str("├──────────────────────────────────────────────────────────────────────────────┤\n");

        // Hashrate & Mining Stats Row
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
        out.push_str("├──────────────────────────────────────────────────────────────────────────────┤\n");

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
        out.push_str("├──────────────────────────────────────────────────────────────────────────────┤\n");

        // Recent Event Logs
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
        out.push_str("└──────────────────────────────────────────────────────────────────────────────┘\n");

        out
    }
}
