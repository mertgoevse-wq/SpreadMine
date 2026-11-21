//! Common types for SpreadMine

use bitcoin::block::Header;
use bitcoin::BlockHash;
use bitcoin::CompactTarget;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Mining job from a pool
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MiningJob {
    pub job_id: String,
    pub prev_hash: BlockHash,
    pub coinbase1: Vec<u8>,
    pub coinbase2: Vec<u8>,
    pub merkle_branch: Vec<BlockHash>,
    pub version: u32,
    pub nbits: CompactTarget,
    pub ntime: u32,
    pub clean_jobs: bool,
}

/// Submitted share
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Share {
    pub worker: String,
    pub job_id: String,
    pub extranonce2: Vec<u8>,
    pub ntime: u32,
    pub nonce: u32,
    pub hash: BlockHash,
}

/// Pool connection info
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolInfo {
    pub url: String,
    pub user: String,
    pub password: String,
}

/// Mining statistics
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MiningStats {
    pub hashes_total: u64,
    pub shares_accepted: u64,
    pub shares_rejected: u64,
    pub stale_shares: u64,
    pub best_difficulty: f64,
    pub start_time: u64,
}

impl MiningStats {
    pub fn hashrate(&self) -> f64 {
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - self.start_time;
        if elapsed > 0 {
            self.hashes_total as f64 / elapsed as f64
        } else {
            0.0
        }
    }
}

/// Block header with target
#[derive(Debug, Clone)]
pub struct WorkUnit {
    pub header: Header,
    pub target: CompactTarget,
    pub job_id: String,
}

impl fmt::Display for WorkUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "WorkUnit(job_id={}, nbits={:?})",
            self.job_id, self.target
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mining_stats() {
        let mut stats = MiningStats::default();
        stats.hashes_total = 1_000_000;
        stats.start_time = 0; // Will use current time
                              // Just test it doesn't panic
        let _ = stats.hashrate();
    }
}
