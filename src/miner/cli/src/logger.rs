//! Persistent work, status, and cumulative lifetime logger for SpreadMine.
//!
//! Writes:
//! - `logs/spreadmine_work_log.jsonl`: Append-only JSON Lines work & event log
//! - `logs/spreadmine_status.json`: Live dashboard & hardware status snapshot
//! - `logs/spreadmine_lifetime.json`: Cumulative multi-session hashes, shares & uptime

use crate::dashboard::{DashboardState, EarningsSummary};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Default directory for SpreadMine persistent log and status files.
pub const DEFAULT_LOG_DIR: &str = "logs";
/// Append-only JSONL work & event log filename.
pub const WORK_LOG_FILENAME: &str = "spreadmine_work_log.jsonl";
/// Live JSON status snapshot filename.
pub const STATUS_FILENAME: &str = "spreadmine_status.json";
/// Cumulative lifetime persistence filename.
pub const LIFETIME_FILENAME: &str = "spreadmine_lifetime.json";

/// Cumulative mining statistics persisted across SpreadMine restarts.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LifetimeStats {
    pub total_hashes: u64,
    pub total_cpu_hashes: u64,
    pub total_esp32_khashes: u64,
    pub total_shares_accepted: u64,
    pub total_shares_rejected: u64,
    pub total_esp32_shares: u64,
    pub total_uptime_secs: u64,
    pub best_difficulty: f64,
    pub sessions_count: u64,
    pub last_updated_unix: u64,
}

/// Current-session work increments used to compute updated `LifetimeStats`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionWorkDelta {
    pub cpu_hashes: u64,
    pub esp32_khashes: u64,
    pub shares_accepted: u64,
    pub shares_rejected: u64,
    pub esp32_shares: u64,
    pub uptime_secs: u64,
    pub best_difficulty: f64,
}

/// Single JSONL record written to `spreadmine_work_log.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkLogEntry {
    pub timestamp_unix: u64,
    pub event_type: String,
    pub strategy: String,
    pub endpoint: String,
    pub details: serde_json::Value,
}

/// Serializable live snapshot stored at `spreadmine_status.json`.
#[derive(Debug, Clone, Serialize)]
pub struct LiveStatusReport<'a> {
    pub timestamp_unix: u64,
    pub earnings: EarningsSummary,
    pub dashboard: &'a DashboardState,
}

/// Manages persistent JSONL work logs, live status JSON, and cumulative lifetime metrics.
pub struct WorkLogger {
    log_dir: PathBuf,
    work_log_path: PathBuf,
    status_path: PathBuf,
    lifetime_path: PathBuf,
    baseline: LifetimeStats,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let tmp_path = path.with_extension("json.tmp");
    if fs::write(&tmp_path, contents).is_ok() {
        if fs::rename(&tmp_path, path).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&tmp_path);
    }
    fs::write(path, contents).with_context(|| format!("Failed to write {}", path.display()))
}

impl WorkLogger {
    /// Create a `WorkLogger` writing into `logs/`.
    pub fn default_logs() -> Result<Self> {
        Self::new(DEFAULT_LOG_DIR)
    }

    /// Create a `WorkLogger` in the specified directory and load any existing lifetime totals.
    pub fn new(log_dir: impl Into<PathBuf>) -> Result<Self> {
        let log_dir = log_dir.into();
        fs::create_dir_all(&log_dir)
            .with_context(|| format!("Failed to create log directory {}", log_dir.display()))?;

        let work_log_path = log_dir.join(WORK_LOG_FILENAME);
        let status_path = log_dir.join(STATUS_FILENAME);
        let lifetime_path = log_dir.join(LIFETIME_FILENAME);

        let mut baseline = if lifetime_path.exists() {
            match fs::read_to_string(&lifetime_path) {
                Ok(raw) => serde_json::from_str::<LifetimeStats>(&raw).unwrap_or_default(),
                Err(_) => LifetimeStats::default(),
            }
        } else {
            LifetimeStats::default()
        };

        baseline.sessions_count = baseline.sessions_count.saturating_add(1);
        baseline.last_updated_unix = now_unix_secs();

        let logger = Self {
            log_dir,
            work_log_path,
            status_path,
            lifetime_path,
            baseline,
        };

        logger.persist_lifetime(&logger.baseline)?;
        Ok(logger)
    }

    /// Directory holding log artifacts.
    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    /// Path to `spreadmine_work_log.jsonl`.
    pub fn work_log_path(&self) -> &Path {
        &self.work_log_path
    }

    /// Path to `spreadmine_status.json`.
    pub fn status_path(&self) -> &Path {
        &self.status_path
    }

    /// Path to `spreadmine_lifetime.json`.
    pub fn lifetime_path(&self) -> &Path {
        &self.lifetime_path
    }

    /// Baseline cumulative stats loaded at session startup.
    pub fn baseline(&self) -> &LifetimeStats {
        &self.baseline
    }

    /// Append a structured JSONL work or control event to `spreadmine_work_log.jsonl`.
    pub fn log_event(
        &self,
        event_type: &str,
        strategy: &str,
        endpoint: &str,
        details: serde_json::Value,
    ) -> Result<()> {
        let entry = WorkLogEntry {
            timestamp_unix: now_unix_secs(),
            event_type: event_type.to_string(),
            strategy: strategy.to_string(),
            endpoint: endpoint.to_string(),
            details,
        };
        let mut line = serde_json::to_string(&entry)?;
        line.push('\n');

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.work_log_path)
            .with_context(|| format!("Failed to open {}", self.work_log_path.display()))?;
        file.write_all(line.as_bytes())
            .with_context(|| format!("Failed to append to {}", self.work_log_path.display()))?;
        Ok(())
    }

    /// Persist the current live `DashboardState` and computed earnings to `spreadmine_status.json`.
    pub fn write_status(&self, state: &DashboardState) -> Result<()> {
        let report = LiveStatusReport {
            timestamp_unix: now_unix_secs(),
            earnings: state.earnings_summary(),
            dashboard: state,
        };
        let json = serde_json::to_vec_pretty(&report)?;
        write_atomic(&self.status_path, &json)
    }

    /// Compute and persist cumulative `LifetimeStats` (`baseline + session_delta`).
    pub fn update_lifetime(&self, session: SessionWorkDelta) -> Result<LifetimeStats> {
        let esp_hashes = session.esp32_khashes.saturating_mul(1_000);
        let cumulative = LifetimeStats {
            total_hashes: self
                .baseline
                .total_hashes
                .saturating_add(session.cpu_hashes)
                .saturating_add(esp_hashes),
            total_cpu_hashes: self
                .baseline
                .total_cpu_hashes
                .saturating_add(session.cpu_hashes),
            total_esp32_khashes: self
                .baseline
                .total_esp32_khashes
                .saturating_add(session.esp32_khashes),
            total_shares_accepted: self
                .baseline
                .total_shares_accepted
                .saturating_add(session.shares_accepted),
            total_shares_rejected: self
                .baseline
                .total_shares_rejected
                .saturating_add(session.shares_rejected),
            total_esp32_shares: self
                .baseline
                .total_esp32_shares
                .saturating_add(session.esp32_shares),
            total_uptime_secs: self
                .baseline
                .total_uptime_secs
                .saturating_add(session.uptime_secs),
            best_difficulty: self.baseline.best_difficulty.max(session.best_difficulty),
            sessions_count: self.baseline.sessions_count,
            last_updated_unix: now_unix_secs(),
        };
        self.persist_lifetime(&cumulative)?;
        Ok(cumulative)
    }

    fn persist_lifetime(&self, stats: &LifetimeStats) -> Result<()> {
        let json = serde_json::to_vec_pretty(stats)?;
        write_atomic(&self.lifetime_path, &json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_log_dir(name: &str) -> PathBuf {
        let idx = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "spreadmine_logger_test_{}_{}_{}",
            name,
            std::process::id(),
            idx
        ))
    }

    #[test]
    fn test_work_logger_jsonl_status_and_lifetime_persistence() {
        let dir = temp_log_dir("persist");
        let _ = fs::remove_dir_all(&dir);

        // Session 1
        {
            let logger = WorkLogger::new(&dir).unwrap();
            assert_eq!(logger.baseline().sessions_count, 1);

            logger
                .log_event(
                    "session_start",
                    "Auto-Smart",
                    "public-pool.io:21496",
                    serde_json::json!({"threads": 8}),
                )
                .unwrap();
            logger
                .log_event(
                    "share_accepted",
                    "Auto-Smart",
                    "public-pool.io:21496",
                    serde_json::json!({"nonce": "00001234", "diff": 0.001}),
                )
                .unwrap();

            let state = DashboardState {
                current_hashrate: 1_500_000.0,
                shares_accepted: 3,
                ..Default::default()
            };
            logger.write_status(&state).unwrap();

            let cumulative = logger
                .update_lifetime(SessionWorkDelta {
                    cpu_hashes: 100_000,
                    esp32_khashes: 50,
                    shares_accepted: 3,
                    shares_rejected: 1,
                    esp32_shares: 2,
                    uptime_secs: 60,
                    best_difficulty: 4.5,
                })
                .unwrap();

            assert_eq!(cumulative.total_cpu_hashes, 100_000);
            assert_eq!(cumulative.total_esp32_khashes, 50);
            assert_eq!(cumulative.total_hashes, 150_000);
            assert_eq!(cumulative.total_shares_accepted, 3);
            assert_eq!(cumulative.total_esp32_shares, 2);
            assert!((cumulative.best_difficulty - 4.5).abs() < 1e-9);
        }

        // Verify JSONL and status files exist and parse cleanly
        let jsonl = fs::read_to_string(dir.join(WORK_LOG_FILENAME)).unwrap();
        let lines: Vec<&str> = jsonl.lines().collect();
        assert_eq!(lines.len(), 2);
        let parsed_entry: WorkLogEntry = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(parsed_entry.event_type, "share_accepted");

        let status_raw = fs::read_to_string(dir.join(STATUS_FILENAME)).unwrap();
        let status_json: serde_json::Value = serde_json::from_str(&status_raw).unwrap();
        assert_eq!(status_json["dashboard"]["shares_accepted"], 3);
        assert!(
            status_json["earnings"]["daily_projection_sats"]
                .as_f64()
                .unwrap()
                > 0.0
        );

        // Session 2: restarts and accumulates on top of Session 1
        {
            let logger2 = WorkLogger::new(&dir).unwrap();
            assert_eq!(logger2.baseline().sessions_count, 2);
            assert_eq!(logger2.baseline().total_hashes, 150_000);

            let cumulative2 = logger2
                .update_lifetime(SessionWorkDelta {
                    cpu_hashes: 25_000,
                    esp32_khashes: 10,
                    shares_accepted: 1,
                    shares_rejected: 0,
                    esp32_shares: 1,
                    uptime_secs: 30,
                    best_difficulty: 2.0,
                })
                .unwrap();

            assert_eq!(cumulative2.total_cpu_hashes, 125_000);
            assert_eq!(cumulative2.total_esp32_khashes, 60);
            assert_eq!(cumulative2.total_hashes, 185_000);
            assert_eq!(cumulative2.total_shares_accepted, 4);
            assert_eq!(cumulative2.total_uptime_secs, 90);
            assert!((cumulative2.best_difficulty - 4.5).abs() < 1e-9);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
