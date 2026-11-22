//! Stratum V1 Server Implementation
//!
//! Handles worker connections, job distribution, and proof validation with
//! fixed session difficulty. Vardiff needs per-job targets and interval stats.
//!
//! Network-target hits are candidates only. TemplateProvider lacks the full
//! transactions needed to assemble and publish a Bitcoin block. Production
//! miners should submit to an upstream pool rather than rely on this server
//! for actual block publication.

use crate::protocol::{
    MiningAuthorize, MiningNotify, MiningSubmit, MiningSubscribe, StratumError, StratumResponse,
    SubscribeResult,
};
use anyhow::Result;
use bitcoin::blockdata::block::Header;
use bitcoin::hashes::{sha256d, Hash};
use bitcoin::{BlockHash, CompactTarget, Target};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Mutex, Notify, RwLock};
use tokio::time::timeout;
use tracing::{debug, error, info, warn};

/// Worker state
#[derive(Debug, Clone)]
pub struct Worker {
    pub id: u64,
    pub name: String,
    pub address: SocketAddr,
    pub authorized: bool,
    pub subscribed: bool,
    pub extranonce1: String,
    pub difficulty: f64,
    pub last_share: Option<Instant>,
    pub valid_shares: u64,
    pub invalid_shares: u64,
    pub connected_at: Instant,
}

/// Share validation result
#[derive(Debug, Clone)]
pub struct ShareResult {
    pub valid: bool,
    pub block_hash: Option<BlockHash>,
    pub reason: Option<String>,
}

/// Mining job
#[derive(Debug, Clone)]
pub struct MiningJob {
    pub job_id: String,
    pub prev_hash: BlockHash,
    pub coinbase1: String,
    pub coinbase2: String,
    pub merkle_branch: Vec<BlockHash>,
    pub version: u32,
    pub nbits: CompactTarget,
    pub ntime: u32,
    pub clean_jobs: bool,
    pub target: Target,
    pub created_at: Instant,
}

/// Stratum server configuration
#[derive(Debug, Clone)]
pub struct StratumServerConfig {
    /// Listen address
    pub listen_addr: String,
    /// Use TLS/SSL
    pub use_tls: bool,
    /// TLS certificate path
    pub cert_path: Option<String>,
    /// TLS key path
    pub key_path: Option<String>,
    /// Default difficulty
    pub default_difficulty: f64,
    /// Minimum difficulty
    pub min_difficulty: f64,
    /// Maximum difficulty
    pub max_difficulty: f64,
    /// Difficulty adjustment interval (seconds)
    pub diff_adjust_interval: u64,
    /// Target shares per interval
    pub target_shares_per_interval: u64,
    /// Job broadcast interval (seconds)
    pub job_broadcast_interval: u64,
    /// Ping interval (seconds)
    pub ping_interval_secs: u64,
    /// Connection timeout (seconds)
    pub connection_timeout_secs: u64,
    /// Maximum workers
    pub max_workers: usize,
}

impl Default for StratumServerConfig {
    fn default() -> Self {
        StratumServerConfig {
            listen_addr: "0.0.0.0:3333".to_string(),
            use_tls: false,
            cert_path: None,
            key_path: None,
            default_difficulty: 1.0,
            min_difficulty: 0.001,
            max_difficulty: 1000000.0,
            diff_adjust_interval: 60,
            target_shares_per_interval: 20,
            job_broadcast_interval: 10,
            ping_interval_secs: 30,
            connection_timeout_secs: 120,
            max_workers: 10000,
        }
    }
}

/// Events emitted by the Stratum server
#[derive(Debug, Clone)]
pub enum StratumServerEvent {
    /// Worker connected
    WorkerConnected { worker_id: u64, address: SocketAddr },
    /// Worker disconnected
    WorkerDisconnected { worker_id: u64, reason: String },
    /// Worker authorized
    WorkerAuthorized { worker_id: u64, name: String },
    /// Share submitted
    ShareSubmitted {
        worker_id: u64,
        job_id: String,
        valid: bool,
        block_hash: Option<BlockHash>,
    },
    /// New block found
    BlockFound {
        block_hash: BlockHash,
        worker_id: u64,
    },
    /// Difficulty adjusted
    DifficultyAdjusted {
        worker_id: u64,
        old_diff: f64,
        new_diff: f64,
    },
    /// Error
    Error(String),
}

type SubmittedShareKey = (u64, String, String, u32, u32);

/// Stratum V1 server
pub struct StratumServer {
    config: StratumServerConfig,
    event_tx: mpsc::UnboundedSender<StratumServerEvent>,
    workers: Arc<RwLock<HashMap<u64, Worker>>>,
    worker_senders: Arc<RwLock<HashMap<u64, mpsc::UnboundedSender<String>>>>,
    jobs: Arc<RwLock<HashMap<String, MiningJob>>>,
    current_job: Arc<RwLock<Option<MiningJob>>>,
    submitted_shares: Arc<Mutex<HashSet<SubmittedShareKey>>>,
    next_worker_id: AtomicU64,
    // next_job_id is reserved for future use when job IDs are generated server-side
    _next_job_id: AtomicU64,
    running: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
    // Template provider for generating jobs
    template_provider: Arc<Mutex<Option<DynTemplateProvider>>>,
}

/// Trait for providing mining job templates
#[async_trait::async_trait]
pub trait TemplateProvider: Send + Sync + 'static {
    async fn get_template(&self) -> Result<MiningJob>;
    async fn submit_block(&self, block: Header) -> Result<bool>;
}

/// Simple template provider for testing
pub struct SimpleTemplateProvider {
    pub template: MiningJob,
}

#[async_trait::async_trait]
impl TemplateProvider for SimpleTemplateProvider {
    async fn get_template(&self) -> Result<MiningJob> {
        Ok(self.template.clone())
    }

    async fn submit_block(&self, _block: Header) -> Result<bool> {
        Ok(true)
    }
}

/// Boxed TemplateProvider type alias for dyn compatibility
pub type DynTemplateProvider = Box<dyn TemplateProvider + Send + Sync>;

impl StratumServer {
    /// Create a new Stratum server
    pub fn new(config: StratumServerConfig) -> (Self, mpsc::UnboundedReceiver<StratumServerEvent>) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let server = StratumServer {
            config,
            event_tx,
            workers: Arc::new(RwLock::new(HashMap::new())),
            worker_senders: Arc::new(RwLock::new(HashMap::new())),
            jobs: Arc::new(RwLock::new(HashMap::new())),
            current_job: Arc::new(RwLock::new(None)),
            submitted_shares: Arc::new(Mutex::new(HashSet::new())),
            next_worker_id: AtomicU64::new(1),
            _next_job_id: AtomicU64::new(1),
            running: Arc::new(AtomicBool::new(false)),
            shutdown_notify: Arc::new(Notify::new()),
            template_provider: Arc::new(Mutex::new(None)),
        };
        (server, event_rx)
    }

    /// Register a worker sender channel
    pub async fn register_worker_sender(&self, worker_id: u64, tx: mpsc::UnboundedSender<String>) {
        self.worker_senders.write().await.insert(worker_id, tx);
    }

    /// Unregister a worker sender channel
    pub async fn unregister_worker_sender(&self, worker_id: u64) {
        self.worker_senders.write().await.remove(&worker_id);
    }

    /// Set template provider
    pub async fn set_template_provider(&self, provider: DynTemplateProvider) {
        *self.template_provider.lock().await = Some(provider);
    }

    /// Start the server
    pub async fn start(&self) -> Result<()> {
        let listener = TcpListener::bind(&self.config.listen_addr).await?;
        self.start_with_listener(listener).await
    }

    /// Start the server with a pre-bound TcpListener
    pub async fn start_with_listener(&self, listener: TcpListener) -> Result<()> {
        self.running.store(true, Ordering::Relaxed);
        let local_addr = listener.local_addr()?;
        info!("Stratum server listening on {}", local_addr);

        // Start background tasks
        let job_broadcaster = self.start_job_broadcaster();
        let ping_sender = self.start_ping_sender();

        // Accept connections
        loop {
            tokio::select! {
                result = listener.accept() => {
                    match result {
                        Ok((stream, addr)) => {
                            let worker_count = self.workers.read().await.len();
                            if worker_count >= self.config.max_workers {
                                warn!("Max workers reached, rejecting connection from {}", addr);
                                continue;
                            }
                            let worker_id = self.next_worker_id.fetch_add(1, Ordering::Relaxed);
                            let server_clone = self.clone_for_worker();
                            tokio::spawn(async move {
                                if let Err(e) = server_clone.handle_worker(worker_id, stream, addr).await {
                                    error!("Worker {} error: {}", worker_id, e);
                                }
                            });
                        }
                        Err(e) => {
                            error!("Accept error: {}", e);
                        }
                    }
                }
                _ = self.shutdown_notify.notified() => break,
            }
        }

        // Cancel background tasks
        job_broadcaster.abort();
        ping_sender.abort();

        Ok(())
    }

    /// Stop the server
    pub async fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
        self.shutdown_notify.notify_waiters();
    }

    /// Get worker count
    pub async fn worker_count(&self) -> usize {
        self.workers.read().await.len()
    }

    /// Get worker info
    pub async fn get_worker(&self, worker_id: u64) -> Option<Worker> {
        self.workers.read().await.get(&worker_id).cloned()
    }

    /// Set current mining job
    pub async fn set_job(&self, job: MiningJob) {
        *self.current_job.write().await = Some(job.clone());
        let mut jobs = self.jobs.write().await;
        if job.clean_jobs {
            jobs.clear();
            self.submitted_shares.lock().await.clear();
        }
        jobs.insert(job.job_id.clone(), job);
    }

    /// Broadcast job to all workers
    pub async fn broadcast_job(&self) -> Result<()> {
        let current_job = self.current_job.read().await.clone();
        let Some(job) = current_job else {
            return Ok(());
        };

        let workers = self.workers.read().await;
        for worker in workers.values() {
            if worker.authorized && worker.subscribed {
                if let Err(e) = self.send_job_notification(worker.id, &job).await {
                    warn!("Failed to notify worker {}: {}", worker.id, e);
                }
            }
        }
        Ok(())
    }

    /// Handle a single worker connection
    async fn handle_worker(
        &self,
        worker_id: u64,
        stream: TcpStream,
        addr: SocketAddr,
    ) -> Result<()> {
        info!("Worker {} connected from {}", worker_id, addr);

        let worker = Worker {
            id: worker_id,
            name: String::new(),
            address: addr,
            authorized: false,
            subscribed: false,
            extranonce1: format!("{:08x}", worker_id),
            difficulty: self.config.default_difficulty,
            last_share: None,
            valid_shares: 0,
            invalid_shares: 0,
            connected_at: Instant::now(),
        };

        self.workers.write().await.insert(worker_id, worker.clone());
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        self.worker_senders
            .write()
            .await
            .insert(worker_id, tx.clone());

        self.emit_event(StratumServerEvent::WorkerConnected {
            worker_id,
            address: addr,
        });

        let (read_half, mut write_half) = stream.into_split();
        let writer_task = tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if write_half.write_all(msg.as_bytes()).await.is_err() {
                    break;
                }
                if write_half.write_all(b"\n").await.is_err() {
                    break;
                }
                if write_half.flush().await.is_err() {
                    break;
                }
            }
        });

        let mut stream = BufReader::new(read_half);
        let mut line = String::new();
        let mut request_id = 0u64;

        loop {
            if !self.running.load(Ordering::Relaxed) {
                break;
            }

            line.clear();
            let read_fut = stream.read_line(&mut line);
            let n = timeout(
                Duration::from_secs(self.config.connection_timeout_secs),
                read_fut,
            )
            .await??;

            if n == 0 {
                break;
            }

            if line.trim().is_empty() {
                continue;
            }

            match self
                .process_worker_message(worker_id, &tx, line.trim(), &mut request_id)
                .await
            {
                Ok(should_continue) => {
                    if !should_continue {
                        break;
                    }
                }
                Err(e) => {
                    error!("Worker {} message error: {}", worker_id, e);
                    self.send_error(&tx, request_id, -1, &e.to_string()).await?;
                }
            }
        }

        // Cleanup
        self.worker_senders.write().await.remove(&worker_id);
        self.workers.write().await.remove(&worker_id);
        writer_task.abort();
        self.emit_event(StratumServerEvent::WorkerDisconnected {
            worker_id,
            reason: "Disconnected".to_string(),
        });
        info!("Worker {} disconnected", worker_id);

        Ok(())
    }

    /// Process incoming message from worker
    async fn process_worker_message(
        &self,
        worker_id: u64,
        tx: &mpsc::UnboundedSender<String>,
        line: &str,
        request_id: &mut u64,
    ) -> Result<bool> {
        let value: serde_json::Value = serde_json::from_str(line)?;
        let method = value
            .get("method")
            .and_then(|m| m.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing method"))?;
        let id = value.get("id").and_then(|i| i.as_u64()).unwrap_or(0);
        *request_id = id;

        let params = value.get("params").cloned();

        match method {
            "mining.subscribe" => {
                self.handle_subscribe(worker_id, tx, id, params).await?;
            }
            "mining.authorize" => {
                self.handle_authorize(worker_id, tx, id, params).await?;
            }
            "mining.submit" => {
                self.handle_submit(worker_id, tx, id, params).await?;
            }
            "mining.extranonce.subscribe" => {
                // Optional extranonce subscription
                self.send_result(tx, id, serde_json::json!(true)).await?;
            }
            "mining.suggest_difficulty" => {
                if let Some(diff) = params
                    .as_ref()
                    .and_then(|p| p.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| {
                        v.as_f64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    })
                {
                    let clamped =
                        diff.clamp(self.config.min_difficulty, self.config.max_difficulty);
                    let mut workers = self.workers.write().await;
                    if let Some(w) = workers.get_mut(&worker_id) {
                        // Fixed session difficulty until per-job snapshots and
                        // measured vardiff intervals are implemented.
                        if !w.authorized && diff.is_finite() && diff > 0.0 {
                            w.difficulty = clamped;
                        }
                    }
                }
                self.send_result(tx, id, true).await?;
            }
            _ => {
                debug!("Unknown method: {}", method);
                self.send_error(tx, id, -1, "Unknown method").await?;
            }
        }

        Ok(true)
    }

    /// Handle mining.subscribe
    async fn handle_subscribe(
        &self,
        worker_id: u64,
        tx: &mpsc::UnboundedSender<String>,
        id: u64,
        params: Option<serde_json::Value>,
    ) -> Result<()> {
        let _subscribe: MiningSubscribe = if let Some(p) = params {
            serde_json::from_value(p)?
        } else {
            MiningSubscribe {
                user_agent: "unknown".to_string(),
                session_id: None,
            }
        };

        // Update worker
        let extranonce1 = {
            let mut workers = self.workers.write().await;
            if let Some(w) = workers.get_mut(&worker_id) {
                w.subscribed = true;
                w.extranonce1.clone()
            } else {
                return Err(anyhow::anyhow!("Worker not found"));
            }
        };

        let result = SubscribeResult {
            subscriptions: vec![
                vec!["mining.set_difficulty".to_string(), "1".to_string()],
                vec!["mining.notify".to_string(), "1".to_string()],
            ],
            extranonce1,
            extranonce2_size: 4,
        };

        self.send_result(tx, id, result).await?;
        Ok(())
    }

    /// Handle mining.authorize
    async fn handle_authorize(
        &self,
        worker_id: u64,
        tx: &mpsc::UnboundedSender<String>,
        id: u64,
        params: Option<serde_json::Value>,
    ) -> Result<()> {
        let authorize: MiningAuthorize = if let Some(p) = params {
            serde_json::from_value(p)?
        } else {
            return Err(anyhow::anyhow!("Missing authorize params"));
        };

        let worker_name = authorize.worker.clone();

        // Update worker
        {
            let mut workers = self.workers.write().await;
            if let Some(w) = workers.get_mut(&worker_id) {
                w.authorized = true;
                w.name = worker_name.clone();
            } else {
                return Err(anyhow::anyhow!("Worker not found"));
            }
        }

        self.emit_event(StratumServerEvent::WorkerAuthorized {
            worker_id,
            name: worker_name,
        });

        let difficulty = self
            .workers
            .read()
            .await
            .get(&worker_id)
            .ok_or_else(|| anyhow::anyhow!("Worker not found"))?
            .difficulty;
        tx.send(serde_json::json!({"id": null, "method": "mining.set_difficulty", "params": [difficulty]}).to_string())
            .map_err(|_| anyhow::anyhow!("Worker channel closed"))?;

        // Send current job if available
        let current_job = self.current_job.read().await.clone();
        if let Some(job) = current_job {
            self.send_job_notification(worker_id, &job).await?;
        }

        self.send_result(tx, id, true).await?;
        Ok(())
    }

    /// Handle mining.submit
    async fn handle_submit(
        &self,
        worker_id: u64,
        tx: &mpsc::UnboundedSender<String>,
        id: u64,
        params: Option<serde_json::Value>,
    ) -> Result<()> {
        let submit: MiningSubmit = if let Some(p) = params {
            serde_json::from_value(p)?
        } else {
            return Err(anyhow::anyhow!("Missing submit params"));
        };

        // Validate share
        let result = self.validate_share(worker_id, &submit).await?;

        // Update worker stats
        {
            let mut workers = self.workers.write().await;
            if let Some(w) = workers.get_mut(&worker_id) {
                w.last_share = Some(Instant::now());
                if result.valid {
                    w.valid_shares += 1;
                } else {
                    w.invalid_shares += 1;
                }
            }
        }

        // Emit event
        self.emit_event(StratumServerEvent::ShareSubmitted {
            worker_id,
            job_id: submit.job_id.clone(),
            valid: result.valid,
            block_hash: result.block_hash,
        });

        if result.valid {
            info!(
                "Worker {} submitted valid share for job {}",
                worker_id, submit.job_id
            );
            if let Some(block_hash) = result.block_hash {
                self.emit_event(StratumServerEvent::BlockFound {
                    block_hash,
                    worker_id,
                });
            }
        } else {
            warn!(
                "Worker {} submitted invalid share: {:?}",
                worker_id, result.reason
            );
        }

        self.send_result(tx, id, result.valid).await?;
        Ok(())
    }

    /// Validate a submitted share
    async fn validate_share(&self, worker_id: u64, submit: &MiningSubmit) -> Result<ShareResult> {
        // Get job
        let job = {
            let jobs = self.jobs.read().await;
            jobs.get(&submit.job_id).cloned()
        };

        let Some(job) = job else {
            return Ok(ShareResult {
                valid: false,
                block_hash: None,
                reason: Some("Stale job".to_string()),
            });
        };

        let reject = |reason: &str| ShareResult {
            valid: false,
            block_hash: None,
            reason: Some(reason.to_string()),
        };
        let Some(worker) = self.workers.read().await.get(&worker_id).cloned() else {
            return Ok(reject("Unknown worker"));
        };
        if !worker.authorized || !worker.subscribed || worker.name != submit.worker {
            return Ok(reject("Worker is not authorized and subscribed"));
        }
        if !worker.difficulty.is_finite() || worker.difficulty <= 0.0 {
            return Ok(reject("Invalid worker difficulty"));
        }
        if submit.extranonce2.len() != 8 || submit.ntime.len() != 8 || submit.nonce.len() != 8 {
            return Ok(reject("Invalid share field length"));
        }
        let (Ok(ntime), Ok(nonce)) = (
            u32::from_str_radix(&submit.ntime, 16),
            u32::from_str_radix(&submit.nonce, 16),
        ) else {
            return Ok(reject("Invalid ntime or nonce"));
        };
        if ntime < job.ntime || ntime > job.ntime.saturating_add(7200) {
            return Ok(reject("ntime outside job window"));
        }
        let Ok(coinbase) = hex::decode(format!(
            "{}{}{}{}",
            job.coinbase1, worker.extranonce1, submit.extranonce2, job.coinbase2
        )) else {
            return Ok(reject("Invalid coinbase hex"));
        };
        if coinbase.is_empty() {
            return Ok(reject("Empty coinbase"));
        }
        let mut merkle_root = sha256d::Hash::hash(&coinbase).to_byte_array();
        for branch in &job.merkle_branch {
            let mut combined = [0u8; 64];
            combined[..32].copy_from_slice(&merkle_root);
            combined[32..].copy_from_slice(branch.as_byte_array());
            merkle_root = sha256d::Hash::hash(&combined).to_byte_array();
        }
        let header = Header {
            version: bitcoin::block::Version::from_consensus(job.version as i32),
            prev_blockhash: job.prev_hash,
            merkle_root: bitcoin::TxMerkleNode::from_byte_array(merkle_root),
            time: ntime,
            bits: job.nbits,
            nonce,
        };
        let block_hash = header.block_hash();
        let target = spreadmine_engine::target::Target::from_difficulty(worker.difficulty);
        let share_target = Target::from_be_bytes(target.bytes);
        if !share_target.is_met_by(block_hash) {
            return Ok(reject("Below share target"));
        }
        let key = (
            worker_id,
            submit.job_id.clone(),
            submit.extranonce2.to_ascii_lowercase(),
            ntime,
            nonce,
        );
        // Hold the job map through credit, so clean_jobs cannot invalidate
        // a proof between the freshness check and deduplication.
        let jobs = self.jobs.read().await;
        if !jobs.contains_key(&submit.job_id) {
            return Ok(reject("Stale job"));
        }
        if !self.submitted_shares.lock().await.insert(key) {
            return Ok(reject("Duplicate share"));
        }
        // A network-target hit is a candidate only. Full block assembly and
        // submitblock require a provider that holds the template transactions.
        let network_target = Target::from_compact(job.nbits);
        Ok(ShareResult {
            valid: true,
            block_hash: network_target.is_met_by(block_hash).then_some(block_hash),
            reason: None,
        })
    }

    /// Send job notification to worker
    pub async fn send_job_notification(&self, worker_id: u64, job: &MiningJob) -> Result<()> {
        let notify = MiningNotify {
            job_id: job.job_id.clone(),
            prev_hash: {
                let mut bytes = job.prev_hash.to_byte_array();
                for word in bytes.as_chunks_mut::<4>().0 {
                    word.reverse();
                }
                hex::encode(bytes)
            },
            coinbase1: job.coinbase1.clone(),
            coinbase2: job.coinbase2.clone(),
            merkle_branch: job
                .merkle_branch
                .iter()
                .map(|h| hex::encode(h.as_byte_array()))
                .collect(),
            version: format!("{:08x}", job.version),
            nbits: format!("{:08x}", job.nbits.to_consensus()),
            ntime: format!("{:08x}", job.ntime),
            clean_jobs: job.clean_jobs,
        };
        let msg = serde_json::json!({
            "id": serde_json::Value::Null,
            "method": "mining.notify",
            "params": [notify.job_id, notify.prev_hash, notify.coinbase1, notify.coinbase2,
                notify.merkle_branch, notify.version, notify.nbits, notify.ntime, notify.clean_jobs],
        });
        let json_str = serde_json::to_string(&msg)?;
        let senders = self.worker_senders.read().await;
        if let Some(tx) = senders.get(&worker_id) {
            let _ = tx.send(json_str);
            debug!(
                "Sent job {} notification to worker {}",
                job.job_id, worker_id
            );
        }
        Ok(())
    }

    /// Send JSON-RPC result
    async fn send_result<T: Serialize>(
        &self,
        tx: &mpsc::UnboundedSender<String>,
        id: u64,
        result: T,
    ) -> Result<()> {
        let response = StratumResponse {
            id: Some(id),
            result: Some(result),
            error: None,
        };
        let json = serde_json::to_string(&response)?;
        tx.send(json)
            .map_err(|_| anyhow::anyhow!("Worker channel closed"))?;
        Ok(())
    }

    /// Send JSON-RPC error
    async fn send_error(
        &self,
        tx: &mpsc::UnboundedSender<String>,
        id: u64,
        code: i32,
        message: &str,
    ) -> Result<()> {
        let response = StratumResponse::<()> {
            id: Some(id),
            result: None,
            error: Some(StratumError {
                code,
                message: message.to_string(),
            }),
        };
        let json = serde_json::to_string(&response)?;
        tx.send(json)
            .map_err(|_| anyhow::anyhow!("Worker channel closed"))?;
        Ok(())
    }

    /// Start job broadcaster background task
    fn start_job_broadcaster(&self) -> tokio::task::JoinHandle<()> {
        let server = self.clone_for_background();
        let broadcast_interval = Duration::from_secs(self.config.job_broadcast_interval);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(broadcast_interval);
            loop {
                ticker.tick().await;
                if !server.running.load(Ordering::Relaxed) {
                    break;
                }
                if let Err(e) = server.broadcast_job().await {
                    error!("Job broadcast error: {}", e);
                }
            }
        })
    }

    /// Start ping sender background task
    fn start_ping_sender(&self) -> tokio::task::JoinHandle<()> {
        let server = self.clone_for_background();
        let ping_interval = Duration::from_secs(self.config.ping_interval_secs);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(ping_interval);
            loop {
                ticker.tick().await;
                if !server.running.load(Ordering::Relaxed) {
                    break;
                }
                server.send_pings().await;
            }
        })
    }

    /// Send ping to all workers
    async fn send_pings(&self) {
        // In a real implementation, send mining.ping to each worker
        debug!(
            "Sending pings to {} workers",
            self.workers.read().await.len()
        );
    }

    /// Emit server event
    fn emit_event(&self, event: StratumServerEvent) {
        if self.event_tx.send(event).is_err() {
            // Receiver dropped
        }
    }

    /// Clone for worker handler (reduced functionality)
    fn clone_for_worker(&self) -> Self {
        Self {
            config: self.config.clone(),
            event_tx: self.event_tx.clone(),
            workers: self.workers.clone(),
            worker_senders: self.worker_senders.clone(),
            jobs: self.jobs.clone(),
            current_job: self.current_job.clone(),
            submitted_shares: self.submitted_shares.clone(),
            next_worker_id: AtomicU64::new(0), // Not used in worker handler
            _next_job_id: AtomicU64::new(0),   // Not used in worker handler
            running: self.running.clone(),
            shutdown_notify: self.shutdown_notify.clone(),
            template_provider: self.template_provider.clone(),
        }
    }

    /// Clone for background tasks
    fn clone_for_background(&self) -> Self {
        self.clone_for_worker()
    }
}

// Need Clone for StratumServer
impl Clone for StratumServer {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            event_tx: self.event_tx.clone(),
            workers: self.workers.clone(),
            worker_senders: self.worker_senders.clone(),
            jobs: self.jobs.clone(),
            current_job: self.current_job.clone(),
            submitted_shares: self.submitted_shares.clone(),
            next_worker_id: AtomicU64::new(0),
            _next_job_id: AtomicU64::new(0),
            running: self.running.clone(),
            shutdown_notify: self.shutdown_notify.clone(),
            template_provider: self.template_provider.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn validates_bitcoin_genesis_proof_against_real_network_target() {
        let genesis = bitcoin::blockdata::constants::genesis_block(bitcoin::Network::Bitcoin);
        let coinbase = bitcoin::consensus::serialize(&genesis.txdata[0]);
        let (server, _) = StratumServer::new(StratumServerConfig::default());
        server.workers.write().await.insert(
            1,
            Worker {
                id: 1,
                name: "genesis".into(),
                address: "127.0.0.1:1234".parse().unwrap(),
                authorized: true,
                subscribed: true,
                extranonce1: String::new(),
                difficulty: 1.0,
                last_share: None,
                valid_shares: 0,
                invalid_shares: 0,
                connected_at: Instant::now(),
            },
        );
        server
            .set_job(MiningJob {
                job_id: "genesis".into(),
                prev_hash: genesis.header.prev_blockhash,
                coinbase1: hex::encode(&coinbase[..coinbase.len() - 4]),
                coinbase2: String::new(),
                merkle_branch: vec![],
                version: genesis.header.version.to_consensus() as u32,
                nbits: genesis.header.bits,
                ntime: genesis.header.time,
                clean_jobs: true,
                target: Target::from_compact(genesis.header.bits),
                created_at: Instant::now(),
            })
            .await;
        let result = server
            .validate_share(
                1,
                &MiningSubmit {
                    worker: "genesis".into(),
                    job_id: "genesis".into(),
                    extranonce2: hex::encode(&coinbase[coinbase.len() - 4..]),
                    ntime: format!("{:08x}", genesis.header.time),
                    nonce: format!("{:08x}", genesis.header.nonce),
                },
            )
            .await
            .unwrap();
        assert!(result.valid);
        assert_eq!(result.block_hash, Some(genesis.block_hash()));
    }

    #[tokio::test]
    async fn rejects_unproven_unauthorized_and_duplicate_shares() {
        let (server, _) = StratumServer::new(StratumServerConfig::default());
        let mut worker = Worker {
            id: 1,
            name: "worker".into(),
            address: "127.0.0.1:1234".parse().unwrap(),
            authorized: true,
            subscribed: true,
            extranonce1: "00000001".into(),
            difficulty: 1.0,
            last_share: None,
            valid_shares: 0,
            invalid_shares: 0,
            connected_at: Instant::now(),
        };
        server.workers.write().await.insert(1, worker.clone());
        server
            .set_job(MiningJob {
                job_id: "proof".into(),
                prev_hash: BlockHash::all_zeros(),
                coinbase1: "01000000".into(),
                coinbase2: "ffffffff".into(),
                merkle_branch: vec![],
                version: 2,
                nbits: CompactTarget::from_consensus(0x1d00ffff),
                ntime: 1234567890,
                clean_jobs: true,
                target: Target::MAX,
                created_at: Instant::now(),
            })
            .await;
        let share = MiningSubmit {
            worker: "worker".into(),
            job_id: "proof".into(),
            extranonce2: "00000000".into(),
            ntime: "499602d2".into(),
            nonce: "00000000".into(),
        };
        assert!(
            !server.validate_share(1, &share).await.unwrap().valid,
            "arbitrary hash cannot satisfy diff1"
        );
        worker.difficulty = 1e-12;
        worker.authorized = false;
        server.workers.write().await.insert(1, worker.clone());
        assert!(!server.validate_share(1, &share).await.unwrap().valid);
        worker.authorized = true;
        server.workers.write().await.insert(1, worker);
        assert!(server.validate_share(1, &share).await.unwrap().valid);
        assert!(
            !server.validate_share(1, &share).await.unwrap().valid,
            "duplicate must not credit twice"
        );
    }

    #[test]
    fn test_server_config_default() {
        let config = StratumServerConfig::default();
        assert_eq!(config.listen_addr, "0.0.0.0:3333");
        assert!(!config.use_tls);
        assert_eq!(config.default_difficulty, 1.0);
    }

    #[test]
    fn test_server_creation() {
        let config = StratumServerConfig::default();
        let (_server, _rx) = StratumServer::new(config);
    }

    #[test]
    fn test_mining_job_creation() {
        let job = MiningJob {
            job_id: "test_1".to_string(),
            prev_hash: BlockHash::from_slice(&[0u8; 32]).unwrap(),
            coinbase1: "01000000".to_string(),
            coinbase2: "ffffffff".to_string(),
            merkle_branch: vec![],
            version: 0x20000000,
            nbits: CompactTarget::from_consensus(0x1d00ffff),
            ntime: 1234567890,
            clean_jobs: true,
            target: Target::from_compact(CompactTarget::from_consensus(0x1d00ffff)),
            created_at: Instant::now(),
        };
        assert_eq!(job.job_id, "test_1");
    }

    #[tokio::test]
    async fn test_send_job_notification() {
        let config = StratumServerConfig::default();
        let (server, _rx) = StratumServer::new(config);
        let worker_id = 42;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        server.register_worker_sender(worker_id, tx).await;

        let job = MiningJob {
            job_id: "test_job_1".to_string(),
            prev_hash: BlockHash::from_slice(&[1u8; 32]).unwrap(),
            coinbase1: "01000000".to_string(),
            coinbase2: "ffffffff".to_string(),
            merkle_branch: vec![],
            version: 0x20000000,
            nbits: CompactTarget::from_consensus(0x1d00ffff),
            ntime: 1234567890,
            clean_jobs: true,
            target: Target::from_compact(CompactTarget::from_consensus(0x1d00ffff)),
            created_at: Instant::now(),
        };

        server.send_job_notification(worker_id, &job).await.unwrap();

        let msg = rx.recv().await.expect("Expected notification message");
        let val: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert_eq!(val["method"], "mining.notify");
        assert_eq!(val["params"][0], "test_job_1");
    }

    #[tokio::test]
    async fn test_broadcast_job() {
        let config = StratumServerConfig::default();
        let (server, _rx) = StratumServer::new(config);
        let worker_id = 99;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        server.register_worker_sender(worker_id, tx).await;

        let worker = Worker {
            id: worker_id,
            name: "test_worker".to_string(),
            address: "127.0.0.1:1234".parse().unwrap(),
            authorized: true,
            subscribed: true,
            extranonce1: "00000063".to_string(),
            difficulty: 1.0,
            last_share: None,
            valid_shares: 0,
            invalid_shares: 0,
            connected_at: Instant::now(),
        };
        server.workers.write().await.insert(worker_id, worker);

        let job = MiningJob {
            job_id: "broadcast_job_1".to_string(),
            prev_hash: BlockHash::from_slice(&[2u8; 32]).unwrap(),
            coinbase1: "02000000".to_string(),
            coinbase2: "ffffffff".to_string(),
            merkle_branch: vec![],
            version: 0x20000000,
            nbits: CompactTarget::from_consensus(0x1d00ffff),
            ntime: 1234567890,
            clean_jobs: true,
            target: Target::from_compact(CompactTarget::from_consensus(0x1d00ffff)),
            created_at: Instant::now(),
        };
        server.set_job(job).await;

        server.broadcast_job().await.unwrap();

        let msg = rx.recv().await.expect("Expected broadcast message");
        let val: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert_eq!(val["method"], "mining.notify");
        assert_eq!(val["params"][0], "broadcast_job_1");
    }
}
