//! Stratum V1 Server Implementation
//!
//! Handles worker connections, job distribution, share validation,
//! difficulty adjustment, and worker management.

use crate::protocol::{
    MiningAuthorize, MiningNotify, MiningSubmit, MiningSubscribe, StratumError, StratumResponse,
    SubscribeResult,
};
use anyhow::Result;
use bitcoin::blockdata::block::Header;
use bitcoin::hashes::Hash;
use bitcoin::{BlockHash, CompactTarget, Target};
use serde::Serialize;
use std::collections::HashMap;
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

/// Stratum V1 server
pub struct StratumServer {
    config: StratumServerConfig,
    event_tx: mpsc::UnboundedSender<StratumServerEvent>,
    workers: Arc<RwLock<HashMap<u64, Worker>>>,
    worker_senders: Arc<RwLock<HashMap<u64, mpsc::UnboundedSender<String>>>>,
    jobs: Arc<RwLock<HashMap<String, MiningJob>>>,
    current_job: Arc<RwLock<Option<MiningJob>>>,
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
        let diff_adjuster = self.start_difficulty_adjuster();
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
        diff_adjuster.abort();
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
        self.jobs.write().await.insert(job.job_id.clone(), job);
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
                    .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                {
                    let clamped = diff.clamp(self.config.min_difficulty, self.config.max_difficulty);
                    let mut workers = self.workers.write().await;
                    if let Some(w) = workers.get_mut(&worker_id) {
                        w.difficulty = clamped;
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

        // Get worker difficulty
        let _difficulty = {
            let workers = self.workers.read().await;
            workers.get(&worker_id).map(|w| w.difficulty).unwrap_or(1.0)
        };

        // Parse submit values
        let _ntime =
            u32::from_str_radix(&submit.ntime, 16).map_err(|_| anyhow::anyhow!("Invalid ntime"))?;
        let _nonce =
            u32::from_str_radix(&submit.nonce, 16).map_err(|_| anyhow::anyhow!("Invalid nonce"))?;

        // For a proper implementation, we would reconstruct the block header
        // and verify the hash meets the target. This is a simplified version.
        // In reality, you'd need the full coinbase, merkle root, etc.

        // Check if hash meets difficulty target
        // This is a placeholder - real implementation would:
        // 1. Reconstruct block header from job + submit data
        // 2. Calculate hash
        // 3. Compare against target

        // For now, simulate validation
        let target = job.target;
        // Simulated hash check - in reality, compute actual hash
        let meets_target = true; // Placeholder

        if meets_target {
            // Check if it meets network difficulty (block candidate)
            // Use target as u256 for comparison
            let _network_target = target.to_compact_lossy();
            // If share meets network target, it's a block
            let is_block = false; // Placeholder

            if is_block {
                // Reconstruct block header for submission
                let block_hash = BlockHash::from_slice(&[0u8; 32])
                    .map_err(|e| anyhow::anyhow!("BlockHash error: {}", e))?;
                Ok(ShareResult {
                    valid: true,
                    block_hash: Some(block_hash),
                    reason: None,
                })
            } else {
                Ok(ShareResult {
                    valid: true,
                    block_hash: None,
                    reason: None,
                })
            }
        } else {
            Ok(ShareResult {
                valid: false,
                block_hash: None,
                reason: Some("Below target".to_string()),
            })
        }
    }

    /// Send job notification to worker
    pub async fn send_job_notification(&self, worker_id: u64, job: &MiningJob) -> Result<()> {
        let notify = MiningNotify {
            job_id: job.job_id.clone(),
            prev_hash: job.prev_hash.to_string(),
            coinbase1: job.coinbase1.clone(),
            coinbase2: job.coinbase2.clone(),
            merkle_branch: job.merkle_branch.iter().map(|h| h.to_string()).collect(),
            version: format!("{:08x}", job.version),
            nbits: format!("{:08x}", job.nbits.to_consensus()),
            ntime: format!("{:08x}", job.ntime),
            clean_jobs: job.clean_jobs,
        };
        let msg = serde_json::json!({
            "id": serde_json::Value::Null,
            "method": "mining.notify",
            "params": notify,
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

    /// Start difficulty adjuster background task
    fn start_difficulty_adjuster(&self) -> tokio::task::JoinHandle<()> {
        let server = self.clone_for_background();
        let adjust_interval = Duration::from_secs(self.config.diff_adjust_interval);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(adjust_interval);
            loop {
                ticker.tick().await;
                if !server.running.load(Ordering::Relaxed) {
                    break;
                }
                server.adjust_difficulties().await;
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

    /// Adjust worker difficulties based on share rate
    async fn adjust_difficulties(&self) {
        let mut workers = self.workers.write().await;
        for worker in workers.values_mut() {
            if worker.authorized {
                if let Some(last_share) = worker.last_share {
                    let elapsed = last_share.elapsed().as_secs_f64();
                    let share_rate = worker.valid_shares as f64 / elapsed.max(1.0);
                    let target_rate = self.config.target_shares_per_interval as f64
                        / self.config.diff_adjust_interval as f64;

                    if share_rate > 0.0 {
                        let ratio = target_rate / share_rate;
                        let new_diff = (worker.difficulty * ratio)
                            .clamp(self.config.min_difficulty, self.config.max_difficulty);

                        if (new_diff - worker.difficulty).abs() / worker.difficulty > 0.1 {
                            let old_diff = worker.difficulty;
                            worker.difficulty = new_diff;
                            self.emit_event(StratumServerEvent::DifficultyAdjusted {
                                worker_id: worker.id,
                                old_diff,
                                new_diff,
                            });
                        }
                    }
                }
            }
        }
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
        assert_eq!(val["params"]["job_id"], "test_job_1");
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
        assert_eq!(val["params"]["job_id"], "broadcast_job_1");
    }
}
