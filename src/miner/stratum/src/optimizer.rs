//! Stratum V1 Pool Optimizer & Latency Benchmarker
//!
//! Concurrently benchmarks Solo and Pool Stratum endpoints over IPv4-first TCP
//! and Stratum V1 subscribe/authorize handshakes, scoring each endpoint by
//! reachability, authorization acceptance, latency, and initial difficulty.

use crate::client::connect_tcp_ipv4_first;
use crate::protocol::{MiningAuthorize, MiningSubscribe, StratumResponse, SubscribeResult};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::task::JoinSet;
use tokio::time::timeout;

/// Pool payout mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PoolKind {
    /// Solo lottery mining (full block reward on hit)
    Solo,
    /// Shared pool mining (share-based tracking / payout)
    Pool,
}

impl fmt::Display for PoolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PoolKind::Solo => f.write_str("Solo"),
            PoolKind::Pool => f.write_str("Pool"),
        }
    }
}

/// Candidate Bitcoin Stratum V1 endpoint metadata
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolEndpoint {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub kind: PoolKind,
    pub payout_scheme: String,
    pub description: String,
}

/// Benchmark measurement and score for a single Stratum endpoint
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolBenchmarkResult {
    pub endpoint: PoolEndpoint,
    pub reachable: bool,
    pub authorized: bool,
    pub tcp_latency_ms: Option<u64>,
    pub stratum_latency_ms: Option<u64>,
    pub initial_difficulty: Option<f64>,
    pub score: f64,
}

/// Return the curated list of Solo and Pool Bitcoin Stratum V1 endpoints.
pub fn default_pool_endpoints() -> Vec<PoolEndpoint> {
    vec![
        PoolEndpoint {
            id: "nerdminer-solo".to_string(),
            name: "NerdMiner Pool (Solo)".to_string(),
            host: "pool.nerdminer.io".to_string(),
            port: 3333,
            kind: PoolKind::Solo,
            payout_scheme: "SOLO (0% fee)".to_string(),
            description: "Low-difficulty NerdMiner V2 solo lottery pool".to_string(),
        },
        PoolEndpoint {
            id: "eusolo-ckpool".to_string(),
            name: "CKPool EU Solo".to_string(),
            host: "eusolo.ckpool.org".to_string(),
            port: 3333,
            kind: PoolKind::Solo,
            payout_scheme: "SOLO (2% fee)".to_string(),
            description: "European Solo CKPool low-latency Stratum V1 server".to_string(),
        },
        PoolEndpoint {
            id: "public-pool-21496-solo".to_string(),
            name: "Public Pool 21496 (Solo)".to_string(),
            host: "public-pool.io".to_string(),
            port: 21496,
            kind: PoolKind::Solo,
            payout_scheme: "SOLO (0% fee)".to_string(),
            description: "Open-source Public Pool Stratum endpoint (port 21496)".to_string(),
        },
        PoolEndpoint {
            id: "public-pool-3333-solo".to_string(),
            name: "Public Pool 3333 (Solo)".to_string(),
            host: "public-pool.io".to_string(),
            port: 3333,
            kind: PoolKind::Solo,
            payout_scheme: "SOLO (0% fee)".to_string(),
            description: "Open-source Public Pool Stratum endpoint (port 3333)".to_string(),
        },
        PoolEndpoint {
            id: "solo-ckpool".to_string(),
            name: "CKPool US Solo".to_string(),
            host: "solo.ckpool.org".to_string(),
            port: 3333,
            kind: PoolKind::Solo,
            payout_scheme: "SOLO (2% fee)".to_string(),
            description: "North American Solo CKPool Stratum V1 server".to_string(),
        },
        PoolEndpoint {
            id: "viabtc-pool".to_string(),
            name: "ViaBTC Pool".to_string(),
            host: "btc.viabtc.io".to_string(),
            port: 3333,
            kind: PoolKind::Pool,
            payout_scheme: "FPPS/PPS+".to_string(),
            description: "ViaBTC pooled mining (requires ViaBTC account username)".to_string(),
        },
        PoolEndpoint {
            id: "nerdminer-pool".to_string(),
            name: "NerdMiner Pool (Low-Diff)".to_string(),
            host: "pool.nerdminer.io".to_string(),
            port: 3333,
            kind: PoolKind::Pool,
            payout_scheme: "Share-tracked Lottery".to_string(),
            description: "NerdMiner Stratum endpoint with low initial difficulty".to_string(),
        },
        PoolEndpoint {
            id: "public-pool-21496-pool".to_string(),
            name: "Public Pool 21496 (Stats)".to_string(),
            host: "public-pool.io".to_string(),
            port: 21496,
            kind: PoolKind::Pool,
            payout_scheme: "Share-tracked 0% fee".to_string(),
            description: "Public Pool endpoint with live per-worker share tracking".to_string(),
        },
    ]
}

/// Compute a composite quality score for a benchmarked endpoint (higher is better).
pub fn score_pool_result(
    reachable: bool,
    authorized: bool,
    tcp_latency_ms: Option<u64>,
    stratum_latency_ms: Option<u64>,
    initial_difficulty: Option<f64>,
) -> f64 {
    if !reachable {
        return 0.0;
    }

    let mut score = 20.0;
    if authorized {
        score += 40.0;
    }

    let latency_ms = stratum_latency_ms.or(tcp_latency_ms).unwrap_or(5000) as f64;
    score += 30.0 * (500.0 / (500.0 + latency_ms));

    if let Some(diff) = initial_difficulty {
        if diff > 0.0 && diff.is_finite() {
            let diff_bonus = if diff <= 1.0 {
                10.0
            } else {
                10.0 / (1.0 + diff.log10().max(0.0))
            };
            score += diff_bonus;
        }
    }

    score
}

/// Benchmark all built-in Solo & Pool Stratum endpoints concurrently.
///
/// Results are sorted descending by `score`.
pub async fn benchmark_pools(btc_address: &str) -> Vec<PoolBenchmarkResult> {
    let endpoints = default_pool_endpoints();
    benchmark_custom_pools(&endpoints, btc_address).await
}

/// Benchmark a caller-provided slice of endpoints concurrently.
///
/// Results are sorted descending by `score`.
pub async fn benchmark_custom_pools(
    endpoints: &[PoolEndpoint],
    btc_address: &str,
) -> Vec<PoolBenchmarkResult> {
    let mut join_set = JoinSet::new();

    for endpoint in endpoints.iter().cloned() {
        let addr = btc_address.to_string();
        join_set.spawn(async move { benchmark_single_pool(&endpoint, &addr).await });
    }

    let mut results = Vec::with_capacity(endpoints.len());
    while let Some(res) = join_set.join_next().await {
        if let Ok(item) = res {
            results.push(item);
        }
    }

    results.sort_by(|a, b| b.score.total_cmp(&a.score));
    results
}

/// Return the highest-scoring reachable (and preferably authorized) pool, optionally filtered by kind.
pub fn recommend_best_pool(
    results: &[PoolBenchmarkResult],
    kind: Option<PoolKind>,
) -> Option<&PoolBenchmarkResult> {
    results
        .iter()
        .filter(|r| r.reachable && kind.is_none_or(|k| r.endpoint.kind == k))
        .max_by(|a, b| a.score.total_cmp(&b.score))
}

/// Benchmark a single Stratum V1 endpoint: IPv4-first TCP connect + subscribe + authorize.
pub async fn benchmark_single_pool(
    endpoint: &PoolEndpoint,
    btc_address: &str,
) -> PoolBenchmarkResult {
    let target_addr = format!("{}:{}", endpoint.host, endpoint.port);
    let tcp_start = Instant::now();

    let stream = match timeout(Duration::from_secs(4), connect_tcp_ipv4_first(&target_addr)).await
    {
        Ok(Ok(s)) => s,
        _ => {
            return PoolBenchmarkResult {
                endpoint: endpoint.clone(),
                reachable: false,
                authorized: false,
                tcp_latency_ms: None,
                stratum_latency_ms: None,
                initial_difficulty: None,
                score: 0.0,
            };
        }
    };

    let tcp_latency_ms = Some(tcp_start.elapsed().as_millis() as u64);
    let stratum_start = Instant::now();

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let worker = if btc_address.contains('.') {
        btc_address.to_string()
    } else {
        format!("{}.spreadmine", btc_address)
    };

    let sub_req = serde_json::json!({
        "id": 1,
        "method": "mining.subscribe",
        "params": MiningSubscribe {
            user_agent: "SpreadMine/0.1".to_string(),
            session_id: None,
        }
    });
    let suggest_req = serde_json::json!({
        "id": 2,
        "method": "mining.suggest_difficulty",
        "params": [0.001]
    });
    let auth_req = serde_json::json!({
        "id": 3,
        "method": "mining.authorize",
        "params": MiningAuthorize {
            worker,
            password: "x".to_string(),
        }
    });

    let mut payload = String::new();
    if let (Ok(s1), Ok(s2), Ok(s3)) = (
        serde_json::to_string(&sub_req),
        serde_json::to_string(&suggest_req),
        serde_json::to_string(&auth_req),
    ) {
        payload.push_str(&s1);
        payload.push('\n');
        payload.push_str(&s2);
        payload.push('\n');
        payload.push_str(&s3);
        payload.push('\n');
    }

    if timeout(Duration::from_secs(3), async {
        write_half.write_all(payload.as_bytes()).await?;
        write_half.flush().await
    })
    .await
    .is_err()
    {
        let score = score_pool_result(true, false, tcp_latency_ms, None, None);
        return PoolBenchmarkResult {
            endpoint: endpoint.clone(),
            reachable: true,
            authorized: false,
            tcp_latency_ms,
            stratum_latency_ms: None,
            initial_difficulty: None,
            score,
        };
    }

    let mut subscribed = false;
    let mut authorized = false;
    let mut got_auth_reply = false;
    let mut initial_difficulty: Option<f64> = None;
    let mut stratum_latency_ms: Option<u64> = None;

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut post_auth_deadline: Option<Instant> = None;
    let mut line = String::new();

    while Instant::now() < deadline {
        let remaining = if let Some(pad) = post_auth_deadline {
            let now = Instant::now();
            if now >= pad {
                break;
            }
            pad.saturating_duration_since(now)
                .min(deadline.saturating_duration_since(now))
        } else {
            deadline.saturating_duration_since(Instant::now())
        };

        if remaining.is_zero() {
            break;
        }

        line.clear();
        let read_res = timeout(remaining, reader.read_line(&mut line)).await;
        let bytes = match read_res {
            Ok(Ok(n)) => n,
            _ => break,
        };
        if bytes == 0 {
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };

        if let Some(method) = val.get("method").and_then(|m| m.as_str()) {
            if method == "mining.set_difficulty" {
                if let Some(diff_val) = val
                    .get("params")
                    .and_then(|p| p.as_array())
                    .and_then(|a| a.first())
                {
                    if let Some(d) = diff_val
                        .as_f64()
                        .or_else(|| diff_val.as_str().and_then(|s| s.parse::<f64>().ok()))
                    {
                        initial_difficulty = Some(d);
                    }
                }
            }
            continue;
        }

        match val.get("id").and_then(|id| id.as_u64()) {
            Some(1) => {
                if let Ok(resp) = serde_json::from_value::<StratumResponse<SubscribeResult>>(val) {
                    subscribed = resp.error.is_none() && resp.result.is_some();
                    if subscribed && got_auth_reply && post_auth_deadline.is_none() {
                        post_auth_deadline = Some(Instant::now() + Duration::from_millis(250));
                    }
                }
            }
            Some(3) => {
                got_auth_reply = true;
                if subscribed && post_auth_deadline.is_none() {
                    post_auth_deadline = Some(Instant::now() + Duration::from_millis(250));
                }
                if let Ok(resp) = serde_json::from_value::<StratumResponse<bool>>(val) {
                    authorized = resp.error.is_none() && resp.result == Some(true);
                }
                if stratum_latency_ms.is_none() {
                    stratum_latency_ms = Some(stratum_start.elapsed().as_millis() as u64);
                }
            }
            _ => {}
        }
    }

    let score = score_pool_result(
        true,
        subscribed && authorized,
        tcp_latency_ms,
        stratum_latency_ms,
        initial_difficulty,
    );

    PoolBenchmarkResult {
        endpoint: endpoint.clone(),
        reachable: true,
        authorized: subscribed && authorized,
        tcp_latency_ms,
        stratum_latency_ms,
        initial_difficulty,
        score,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn test_default_pool_endpoints_catalog() {
        let pools = default_pool_endpoints();
        assert_eq!(pools.len(), 8);
        assert!(pools
            .iter()
            .any(|p| p.host == "pool.nerdminer.io" && p.port == 3333 && p.kind == PoolKind::Solo));
        assert!(pools
            .iter()
            .any(|p| p.host == "eusolo.ckpool.org" && p.port == 3333 && p.kind == PoolKind::Solo));
        assert!(pools
            .iter()
            .any(|p| p.host == "public-pool.io" && p.port == 21496 && p.kind == PoolKind::Solo));
        assert!(pools
            .iter()
            .any(|p| p.host == "public-pool.io" && p.port == 3333 && p.kind == PoolKind::Solo));
        assert!(pools
            .iter()
            .any(|p| p.host == "solo.ckpool.org" && p.port == 3333 && p.kind == PoolKind::Solo));
        assert!(pools
            .iter()
            .any(|p| p.host == "btc.viabtc.io" && p.port == 3333 && p.kind == PoolKind::Pool));
        assert!(pools
            .iter()
            .any(|p| p.host == "pool.nerdminer.io" && p.port == 3333 && p.kind == PoolKind::Pool));
        assert!(pools
            .iter()
            .any(|p| p.host == "public-pool.io" && p.port == 21496 && p.kind == PoolKind::Pool));
    }

    #[tokio::test]
    async fn test_benchmark_custom_pools_mock_and_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = listener.local_addr().unwrap().port();

        let server_task = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                        let id = val.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                        match val.get("method").and_then(|m| m.as_str()) {
                            Some("mining.subscribe") => {
                                let resp = format!(
                                    "{{\"id\":{},\"result\":[[[\"mining.set_difficulty\",\"1\"],[\"mining.notify\",\"1\"]],\"08000001\",4],\"error\":null}}\n",
                                    id
                                );
                                let _ = write_half.write_all(resp.as_bytes()).await;
                            }
                            Some("mining.authorize") => {
                                let diff = "{\"id\":null,\"method\":\"mining.set_difficulty\",\"params\":[0.001]}\n";
                                let resp = format!("{{\"id\":{},\"result\":true,\"error\":null}}\n", id);
                                let _ = write_half.write_all(diff.as_bytes()).await;
                                let _ = write_half.write_all(resp.as_bytes()).await;
                                let _ = write_half.flush().await;
                                break;
                            }
                            _ => {}
                        }
                    }
                    line.clear();
                }
            }
        });

        // Closed port for unreachable test
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead_listener.local_addr().unwrap().port();
        drop(dead_listener);

        let endpoints = vec![
            PoolEndpoint {
                id: "dead-pool".to_string(),
                name: "Dead Pool".to_string(),
                host: "127.0.0.1".to_string(),
                port: dead_port,
                kind: PoolKind::Pool,
                payout_scheme: "PPS".to_string(),
                description: "Unreachable endpoint".to_string(),
            },
            PoolEndpoint {
                id: "mock-solo".to_string(),
                name: "Mock Solo".to_string(),
                host: "127.0.0.1".to_string(),
                port: mock_port,
                kind: PoolKind::Solo,
                payout_scheme: "SOLO".to_string(),
                description: "Mock Stratum V1 server".to_string(),
            },
        ];

        let results =
            benchmark_custom_pools(&endpoints, "1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69").await;
        assert_eq!(results.len(), 2);

        // Highest-scoring endpoint should be sorted first
        let best = &results[0];
        assert_eq!(best.endpoint.id, "mock-solo");
        assert!(best.reachable);
        assert!(best.authorized);
        assert_eq!(best.initial_difficulty, Some(0.001));
        assert!(best.tcp_latency_ms.is_some());
        assert!(best.stratum_latency_ms.is_some());
        assert!(best.score > 80.0);

        let dead = &results[1];
        assert_eq!(dead.endpoint.id, "dead-pool");
        assert!(!dead.reachable);
        assert!(!dead.authorized);
        assert_eq!(dead.score, 0.0);

        assert_eq!(
            recommend_best_pool(&results, Some(PoolKind::Solo)).map(|r| r.endpoint.id.as_str()),
            Some("mock-solo")
        );
        assert!(recommend_best_pool(&results, Some(PoolKind::Pool)).is_none());

        let _ = server_task.await;
    }
}
