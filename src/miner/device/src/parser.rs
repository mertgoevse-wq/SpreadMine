//! Serial log parser and telemetry extractor for NerdMiner V2 CDC-ACM devices.

use serde::{Deserialize, Serialize};

/// Status flags reported by the NerdMiner monitor task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StatusFlags {
    pub new_job: bool,
    pub in_run: bool,
    pub connected: bool,
    pub subscribed: bool,
    pub wifi_connected: bool,
}

/// Parsed event or metric emitted over the NerdMiner CDC-ACM serial interface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NerdMinerEvent {
    MiningTelemetry {
        shares: u32,
        khashes: u64,
        hashrate_khs: f64,
    },
    ValidBlocks(u32),
    BlockTemplates(u32),
    BestDifficulty(String),
    Shares32Bit(u32),
    Temperature(f32),
    TotalMHashes(u64),
    TimeMining(String),
    MinerStatus(StatusFlags),
    CurrentDiffShare(f64),
    CurrentPoolDiff(f64),
    TxShare(String),
    ValidBlockFound,
    SubmitionRefused(u32),
    Raw(String),
}

/// Aggregated telemetry state for a single NerdMiner device.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NerdMinerStats {
    pub shares: u32,
    pub khashes: u64,
    pub hashrate_khs: f64,
    pub temperature: Option<f32>,
    pub best_difficulty: String,
    pub is_connected: bool,
    pub is_subscribed: bool,
    pub is_wifi_connected: bool,
    pub last_diff_share: Option<f64>,
    pub last_pool_diff: Option<f64>,
    pub valid_blocks: u32,
    pub block_templates: u32,
    pub total_mhashes: u64,
    pub time_mining: String,
}

impl NerdMinerStats {
    pub fn new() -> Self {
        Self::default()
    }

    /// Update accumulated stats with a newly received event.
    pub fn apply_event(&mut self, event: &NerdMinerEvent) {
        match event {
            NerdMinerEvent::MiningTelemetry {
                shares,
                khashes,
                hashrate_khs,
            } => {
                self.shares = *shares;
                self.khashes = *khashes;
                self.hashrate_khs = *hashrate_khs;
                if *hashrate_khs > 0.0 {
                    self.is_wifi_connected = true;
                    if self.block_templates > 0 {
                        self.is_connected = true;
                        self.is_subscribed = true;
                    }
                }
            }
            NerdMinerEvent::ValidBlocks(valids) => {
                self.valid_blocks = *valids;
            }
            NerdMinerEvent::BlockTemplates(templates) => {
                self.block_templates = *templates;
                if *templates > 0 {
                    self.is_wifi_connected = true;
                    self.is_connected = true;
                    self.is_subscribed = true;
                }
            }
            NerdMinerEvent::BestDifficulty(diff) => {
                self.best_difficulty = diff.clone();
            }
            NerdMinerEvent::Shares32Bit(shares) => {
                self.shares = *shares;
            }
            NerdMinerEvent::Temperature(temp) => {
                self.temperature = Some(*temp);
            }
            NerdMinerEvent::TotalMHashes(mhashes) => {
                self.total_mhashes = *mhashes;
            }
            NerdMinerEvent::TimeMining(time) => {
                self.time_mining = time.clone();
            }
            NerdMinerEvent::MinerStatus(flags) => {
                self.is_connected = flags.connected;
                self.is_subscribed = flags.subscribed;
                self.is_wifi_connected = flags.wifi_connected;
            }
            NerdMinerEvent::CurrentDiffShare(diff) => {
                self.last_diff_share = Some(*diff);
            }
            NerdMinerEvent::CurrentPoolDiff(diff) => {
                self.last_pool_diff = Some(*diff);
            }
            NerdMinerEvent::ValidBlockFound => {
                self.valid_blocks = self.valid_blocks.saturating_add(1);
            }
            NerdMinerEvent::SubmitionRefused(_)
            | NerdMinerEvent::TxShare(_)
            | NerdMinerEvent::Raw(_) => {}
        }
    }
}

/// Stateless parser for single lines received from NerdMiner.
pub struct NerdMinerParser;

impl NerdMinerParser {
    pub fn parse_line(line: &str) -> NerdMinerEvent {
        let trimmed = line.trim();

        // Check for special events first
        if trimmed == "CONGRATULATIONS! Valid block found" || trimmed.contains("Valid block found")
        {
            return NerdMinerEvent::ValidBlockFound;
        }

        if let Some(rest) = trimmed.strip_prefix("Refuse submition ") {
            if let Ok(code) = rest.trim().parse::<u32>() {
                return NerdMinerEvent::SubmitionRefused(code);
            }
        }

        // Check for head line: ">>> Completed 4 share(s), 12500 Khashes, avg. hashrate 58.32 KH/s"
        if trimmed.starts_with(">>> Completed ") {
            if let Some(event) = Self::parse_completed_line(trimmed) {
                return event;
            }
        }

        // Check for extended headless telemetry
        if let Some(rest) = trimmed.strip_prefix(">>> Valid blocks: ") {
            if let Ok(val) = rest.trim().parse::<u32>() {
                return NerdMinerEvent::ValidBlocks(val);
            }
        }

        if let Some(rest) = trimmed.strip_prefix(">>> Block templates: ") {
            if let Ok(val) = rest.trim().parse::<u32>() {
                return NerdMinerEvent::BlockTemplates(val);
            }
        }

        if let Some(rest) = trimmed.strip_prefix(">>> Best difficulty: ") {
            return NerdMinerEvent::BestDifficulty(rest.trim().to_string());
        }

        if let Some(rest) = trimmed.strip_prefix(">>> 32Bit shares: ") {
            if let Ok(val) = rest.trim().parse::<u32>() {
                return NerdMinerEvent::Shares32Bit(val);
            }
        }

        if let Some(rest) = trimmed.strip_prefix(">>> Temperature: ") {
            if let Ok(val) = rest.trim().parse::<f32>() {
                return NerdMinerEvent::Temperature(val);
            }
        }

        if let Some(rest) = trimmed.strip_prefix(">>> Total MHashes: ") {
            if let Ok(val) = rest.trim().parse::<u64>() {
                return NerdMinerEvent::TotalMHashes(val);
            }
        }

        if let Some(rest) = trimmed.strip_prefix(">>> Time mining: ") {
            return NerdMinerEvent::TimeMining(rest.trim().to_string());
        }

        // Check for miner status line:
        // ">>> [i] Miner: newJob>true / inRun>true) - Client: connected>true / subscribed>true / wificonnected>true"
        if trimmed.contains("Miner: newJob>") && trimmed.contains("Client: connected>") {
            if let Some(flags) = Self::parse_status_flags(trimmed) {
                return NerdMinerEvent::MinerStatus(flags);
            }
        }

        // Check for diff and share submission lines:
        // "   - Current diff share: 0.000412356789"
        // "   - Current pool diff : 0.000100000000"
        // "   - TX SHARE: 00000000..."
        let clean = trimmed.trim_start_matches('-').trim();
        if let Some(rest) = clean.strip_prefix("Current diff share:") {
            if let Ok(diff) = rest.trim().parse::<f64>() {
                return NerdMinerEvent::CurrentDiffShare(diff);
            }
        }

        if let Some(rest) = clean.strip_prefix("Current pool diff :") {
            if let Ok(diff) = rest.trim().parse::<f64>() {
                return NerdMinerEvent::CurrentPoolDiff(diff);
            }
        } else if let Some(rest) = clean.strip_prefix("Current pool diff:") {
            if let Ok(diff) = rest.trim().parse::<f64>() {
                return NerdMinerEvent::CurrentPoolDiff(diff);
            }
        }

        if let Some(rest) = clean.strip_prefix("TX SHARE:") {
            return NerdMinerEvent::TxShare(rest.trim().to_string());
        }

        NerdMinerEvent::Raw(line.to_string())
    }

    fn parse_completed_line(line: &str) -> Option<NerdMinerEvent> {
        // Line format: ">>> Completed %s share(s), %s Khashes, avg. hashrate %s KH/s"
        let after_completed = line.strip_prefix(">>> Completed ")?;
        let parts: Vec<&str> = after_completed.split(',').collect();
        if parts.len() < 3 {
            return None;
        }

        // Part 0: "4 share(s)"
        let shares_str = parts[0].trim().strip_suffix("share(s)")?.trim();
        let shares = shares_str.parse::<u32>().ok()?;

        // Part 1: "12500 Khashes"
        let khashes_str = parts[1].trim().strip_suffix("Khashes")?.trim();
        let khashes = khashes_str.parse::<u64>().ok()?;

        // Part 2: "avg. hashrate 58.32 KH/s"
        let hr_part = parts[2].trim();
        let hr_val_str = hr_part
            .strip_prefix("avg. hashrate ")?
            .strip_suffix("KH/s")?
            .trim();
        let hashrate_khs = hr_val_str.parse::<f64>().ok()?;

        Some(NerdMinerEvent::MiningTelemetry {
            shares,
            khashes,
            hashrate_khs,
        })
    }

    fn parse_status_flags(line: &str) -> Option<StatusFlags> {
        let parse_bool_tag = |tag: &str| -> bool {
            if let Some(idx) = line.find(tag) {
                let rest = &line[idx + tag.len()..];
                rest.starts_with("true")
            } else {
                false
            }
        };

        Some(StatusFlags {
            new_job: parse_bool_tag("newJob>"),
            in_run: parse_bool_tag("inRun>"),
            connected: parse_bool_tag("connected>"),
            subscribed: parse_bool_tag("subscribed>"),
            wifi_connected: parse_bool_tag("wificonnected>"),
        })
    }
}

/// Buffer for incoming serial stream chunks that splits on complete newlines.
#[derive(Debug, Default)]
pub struct LogLineBuffer {
    buffer: Vec<u8>,
}

impl LogLineBuffer {
    /// A malformed/noisy serial stream must not grow memory without a newline.
    pub const MAX_LINE_BYTES: usize = 16 * 1024;
    pub fn new() -> Self {
        Self { buffer: Vec::new() }
    }

    /// Feed raw bytes and return any complete lines accumulated.
    pub fn push_bytes(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(bytes);
        let mut lines = Vec::new();

        while let Some(pos) = self.buffer.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = self.buffer.drain(..=pos).collect();
            if line_bytes.len() > Self::MAX_LINE_BYTES {
                continue;
            }
            if line_bytes.last() == Some(&b'\n') {
                line_bytes.pop();
            }
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            if let Ok(line) = String::from_utf8(line_bytes) {
                lines.push(line);
            }
        }

        if self.buffer.len() > Self::MAX_LINE_BYTES {
            self.buffer.clear();
        }

        lines
    }

    /// Clear internal buffer.
    pub fn clear(&mut self) {
        self.buffer.clear();
    }
}
