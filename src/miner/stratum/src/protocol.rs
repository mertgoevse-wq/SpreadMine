//! Stratum Protocol Definitions

use serde::{Deserialize, Serialize};

/// Stratum V1 mining.subscribe request
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MiningSubscribe {
    pub user_agent: String,
    pub session_id: Option<String>,
}

/// Stratum V1 mining.authorize request
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MiningAuthorize {
    pub worker: String,
    pub password: String,
}

/// Stratum V1 mining.notify
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MiningNotify {
    pub job_id: String,
    pub prev_hash: String,
    pub coinbase1: String,
    pub coinbase2: String,
    pub merkle_branch: Vec<String>,
    pub version: String,
    pub nbits: String,
    pub ntime: String,
    pub clean_jobs: bool,
}

/// Stratum V1 mining.submit
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MiningSubmit {
    pub worker: String,
    pub job_id: String,
    pub extranonce2: String,
    pub ntime: String,
    pub nonce: String,
}

/// Stratum response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StratumResponse<T> {
    pub id: u64,
    pub result: Option<T>,
    pub error: Option<StratumError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StratumError {
    pub code: i32,
    pub message: String,
}

/// Stratum V1 subscribe result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscribeResult {
    pub subscriptions: Vec<Vec<String>>,
    pub extranonce1: String,
    pub extranonce2_size: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_protocol_serialization() {
        let sub = MiningSubscribe {
            user_agent: "SpreadMine/0.1".to_string(),
            session_id: None,
        };
        let json = serde_json::to_string(&sub).unwrap();
        assert!(json.contains("SpreadMine"));
    }
}
