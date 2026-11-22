//! Coordinator for mining threads and Stratum V1 synchronization.

use crate::dashboard::{DashboardState, ThreadMetric};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spreadmine_engine::cpu_features::ImplementationTier;
use spreadmine_engine::sha256d::{MiningEngine, WorkUnit};
use spreadmine_engine::target::Target;
use spreadmine_optimization::topology::detect_topology;
use spreadmine_stratum::client::StratumEvent;
use spreadmine_stratum::protocol::MiningNotify;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

/// Configuration options for the mining coordinator.
#[derive(Debug, Clone)]
pub struct CoordinatorConfig {
    /// Number of mining worker threads.
    pub num_threads: usize,
    /// Chunk size of nonces per batch.
    pub chunk_size: u32,
    /// Target Stratum endpoint URL.
    pub stratum_url: String,
    /// Initial target difficulty.
    pub target_difficulty: f64,
}

impl Default for CoordinatorConfig {
    fn default() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        Self {
            num_threads: threads,
            chunk_size: 20_000,
            stratum_url: "127.0.0.1:3333".to_string(),
            target_difficulty: 1.0,
        }
    }
}

/// A share found by the mining threads that meets target difficulty.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FoundShare {
    /// Job ID the share belongs to.
    pub job_id: String,
    /// Extranonce2 hex string used to construct the coinbase for this share.
    pub extranonce2: String,
    /// Block header ntime hex string for Stratum submission.
    pub ntime: String,
    /// Nonce that satisfied target.
    pub nonce: u32,
    /// Resulting SHA-256d hash (big-endian display order).
    pub hash: [u8; 32],
    /// Achieved difficulty of the hash.
    pub difficulty: f64,
}

#[derive(Clone)]
struct ActiveWork {
    job_id: String,
    extranonce2: String,
    ntime: String,
    work: WorkUnit,
    nonce_counter: Arc<AtomicU64>,
}

/// Compute double SHA-256 of arbitrary byte slice.
pub fn sha256d_bytes(data: &[u8]) -> [u8; 32] {
    let first = Sha256::digest(data);
    let second = Sha256::digest(first);
    second.into()
}

/// Compute achieved Bitcoin difficulty from a big-endian 32-byte block hash.
pub fn hash_difficulty(hash: &[u8; 32]) -> f64 {
    let diff1 = Target::max().to_f64();
    let hash_val = Target::from_bytes(*hash).to_f64();
    if hash_val <= 0.0 || !hash_val.is_finite() {
        f64::MAX
    } else {
        diff1 / hash_val
    }
}

/// Format an `extranonce2` counter into lowercase hex of `extranonce2_size` bytes.
pub fn format_extranonce2(counter: u64, extranonce2_size: usize) -> String {
    let size = extranonce2_size.clamp(1, 32);
    let mut bytes = vec![0u8; size];
    let counter_bytes = counter.to_be_bytes();
    let copy_len = size.min(counter_bytes.len());
    let dst_start = size - copy_len;
    let src_start = counter_bytes.len() - copy_len;
    bytes[dst_start..].copy_from_slice(&counter_bytes[src_start..]);
    hex::encode(bytes)
}

/// Reconstruct an 80-byte Bitcoin block header (with nonce = `0x00000000`) from a
/// Stratum V1 `MiningNotify` job, `extranonce1`, and `extranonce2`.
pub fn reconstruct_stratum_header(
    notify: &MiningNotify,
    extranonce1: &str,
    extranonce2: &str,
) -> Result<[u8; 80]> {
    let coinbase_hex = format!(
        "{}{}{}{}",
        notify.coinbase1.trim(),
        extranonce1.trim(),
        extranonce2.trim(),
        notify.coinbase2.trim()
    );
    let coinbase_bytes = hex::decode(&coinbase_hex)
        .with_context(|| format!("Invalid coinbase hex in job {}", notify.job_id))?;
    if coinbase_bytes.is_empty() {
        bail!("Coinbase transaction is empty for job {}", notify.job_id);
    }

    let mut merkle_root = sha256d_bytes(&coinbase_bytes);
    for (idx, branch_hex) in notify.merkle_branch.iter().enumerate() {
        let branch_bytes = hex::decode(branch_hex.trim())
            .with_context(|| format!("Invalid merkle_branch[{}] hex", idx))?;
        if branch_bytes.len() != 32 {
            bail!(
                "Invalid merkle_branch[{}] length: expected 32 bytes, got {}",
                idx,
                branch_bytes.len()
            );
        }
        let mut combined = [0u8; 64];
        combined[..32].copy_from_slice(&merkle_root);
        combined[32..].copy_from_slice(&branch_bytes);
        merkle_root = sha256d_bytes(&combined);
    }

    let mut prev_bytes = hex::decode(notify.prev_hash.trim())
        .with_context(|| format!("Invalid prev_hash hex in job {}", notify.job_id))?;
    if prev_bytes.len() != 32 {
        bail!(
            "Invalid prev_hash length in job {}: expected 32 bytes, got {}",
            notify.job_id,
            prev_bytes.len()
        );
    }
    // Stratum V1 encodes prevhash as 8 big-endian 32-bit words over wire little-endian order;
    // swap bytes within each 4-byte word to recover the block header's wire prevhash.
    for chunk in prev_bytes.as_chunks_mut::<4>().0 {
        chunk.reverse();
    }

    let version = u32::from_str_radix(notify.version.trim(), 16)
        .with_context(|| format!("Invalid version hex '{}'", notify.version))?;
    let ntime = u32::from_str_radix(notify.ntime.trim(), 16)
        .with_context(|| format!("Invalid ntime hex '{}'", notify.ntime))?;
    let nbits = u32::from_str_radix(notify.nbits.trim(), 16)
        .with_context(|| format!("Invalid nbits hex '{}'", notify.nbits))?;

    let mut header = [0u8; 80];
    header[0..4].copy_from_slice(&version.to_le_bytes());
    header[4..36].copy_from_slice(&prev_bytes);
    header[36..68].copy_from_slice(&merkle_root);
    header[68..72].copy_from_slice(&ntime.to_le_bytes());
    header[72..76].copy_from_slice(&nbits.to_le_bytes());
    // Bytes 76..80 remain zeroed as nonce placeholder (scanned by worker threads)

    Ok(header)
}

/// Multi-threaded mining coordinator managing CPU workers, dynamic nonce chunks,
/// and Stratum synchronization.
pub struct MiningCoordinator {
    config: CoordinatorConfig,
    state: DashboardState,
    running: Arc<AtomicBool>,
    active_work: Arc<RwLock<Option<ActiveWork>>>,
    thread_hashes: Arc<Vec<AtomicU64>>,
    prev_thread_hashes: Vec<u64>,
    found_shares: Arc<Mutex<Vec<FoundShare>>>,
    best_diff_bits: Arc<AtomicU64>,
    worker_handles: Vec<std::thread::JoinHandle<()>>,
    extranonce1: String,
    extranonce2_size: usize,
    extranonce2_counter: u64,
    current_difficulty: f64,
    current_notify: Option<MiningNotify>,
}

impl MiningCoordinator {
    /// Create a new coordinator with given configuration.
    pub fn new(config: CoordinatorConfig) -> Self {
        let topo = detect_topology().ok();
        let engine = MiningEngine::new();
        let cpu_tier: &'static str = match engine.tier() {
            ImplementationTier::ShaNi => "Intel SHA-NI",
            ImplementationTier::Avx2 => "AVX2 SIMD",
            ImplementationTier::Sse41 => "SSE4.1 SIMD",
            ImplementationTier::Scalar => "Scalar SHA",
        };

        let mut thread_metrics = Vec::with_capacity(config.num_threads);
        for id in 0..config.num_threads {
            let is_p_core = if let Some(ref t) = topo {
                if let Some(core) = t.cores.get(id) {
                    core.core_type == spreadmine_optimization::topology::CoreType::Performance
                } else {
                    true
                }
            } else {
                true
            };

            thread_metrics.push(ThreadMetric {
                id,
                is_p_core,
                hashes: 0,
                hashrate: 0.0,
            });
        }

        let mut thread_hashes = Vec::with_capacity(config.num_threads);
        for _ in 0..config.num_threads {
            thread_hashes.push(AtomicU64::new(0));
        }

        let state = DashboardState {
            active_threads: config.num_threads,
            cpu_tier,
            stratum_url: config.stratum_url.clone(),
            target_difficulty: config.target_difficulty,
            thread_metrics,
            ..Default::default()
        };

        let initial_diff = if config.target_difficulty > 0.0 {
            config.target_difficulty
        } else {
            1.0
        };

        Self {
            prev_thread_hashes: vec![0; config.num_threads],
            thread_hashes: Arc::new(thread_hashes),
            config,
            state,
            running: Arc::new(AtomicBool::new(false)),
            active_work: Arc::new(RwLock::new(None)),
            found_shares: Arc::new(Mutex::new(Vec::new())),
            best_diff_bits: Arc::new(AtomicU64::new(0.0f64.to_bits())),
            worker_handles: Vec::new(),
            extranonce1: String::new(),
            extranonce2_size: 4,
            extranonce2_counter: 0,
            current_difficulty: initial_diff,
            current_notify: None,
        }
    }

    /// Access current dashboard state.
    pub fn dashboard_state(&self) -> &DashboardState {
        &self.state
    }

    /// Mutable access to dashboard state.
    pub fn dashboard_state_mut(&mut self) -> &mut DashboardState {
        &mut self.state
    }

    /// Update displayed Stratum endpoint URL.
    pub fn set_stratum_url(&mut self, url: String) {
        self.config.stratum_url = url.clone();
        self.state.stratum_url = url;
    }

    /// Update `best_difficulty` if an external miner (e.g. ESP32) exceeded the current best.
    pub fn record_external_difficulty(&mut self, diff: f64) {
        if diff.is_finite() && diff > self.state.best_difficulty {
            self.state.best_difficulty = diff;
            Self::update_atomic_max_f64(&self.best_diff_bits, diff);
        }
    }

    fn update_atomic_max_f64(slot: &AtomicU64, candidate: f64) {
        if !candidate.is_finite() {
            return;
        }
        let mut current = slot.load(Ordering::Relaxed);
        loop {
            let current_f64 = f64::from_bits(current);
            if candidate <= current_f64 {
                break;
            }
            match slot.compare_exchange_weak(
                current,
                candidate.to_bits(),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
    }

    /// Set current active work unit and job ID (with default extranonce2/ntime derived from tail).
    pub fn set_work(&mut self, work: WorkUnit, job_id: String) {
        let ntime = format!("{:08x}", work.tail.ntime());
        let extranonce2 = format_extranonce2(self.extranonce2_counter, self.extranonce2_size);
        self.set_work_with_stratum(work, job_id, extranonce2, ntime);
    }

    /// Set current active work unit alongside its Stratum submission metadata.
    pub fn set_work_with_stratum(
        &mut self,
        work: WorkUnit,
        job_id: String,
        extranonce2: String,
        ntime: String,
    ) {
        self.state.current_job_id = job_id.clone();
        let mut w = self.active_work.write().unwrap();
        *w = Some(ActiveWork {
            job_id,
            extranonce2,
            ntime,
            work,
            nonce_counter: Arc::new(AtomicU64::new(0)),
        });
        self.found_shares.lock().unwrap().clear();
    }

    /// Build a `WorkUnit` and fresh `extranonce2` from the current `notify`, `extranonce1`,
    /// and `current_difficulty`.
    pub fn build_work_from_notify(&mut self, notify: &MiningNotify) -> Result<(WorkUnit, String)> {
        self.extranonce2_counter = self.extranonce2_counter.wrapping_add(1);
        let extranonce2 = format_extranonce2(self.extranonce2_counter, self.extranonce2_size);
        let header = reconstruct_stratum_header(notify, &self.extranonce1, &extranonce2)?;
        let target = Target::from_difficulty(self.current_difficulty);
        Ok((WorkUnit::new(&header, target), extranonce2))
    }

    fn apply_current_notify(&mut self) {
        let Some(notify) = self.current_notify.clone() else {
            return;
        };
        match self.build_work_from_notify(&notify) {
            Ok((work, extranonce2)) => {
                self.set_work_with_stratum(
                    work,
                    notify.job_id.clone(),
                    extranonce2,
                    notify.ntime.clone(),
                );
            }
            Err(err) => {
                self.state.push_log(format!(
                    "Job {} Header-Rekonstruktion übersprungen: {}",
                    notify.job_id, err
                ));
            }
        }
    }

    /// Drain all found shares collected by worker threads.
    pub fn drain_found_shares(&self) -> Vec<FoundShare> {
        let mut shares = self.found_shares.lock().unwrap();
        std::mem::take(&mut *shares)
    }

    /// Start worker threads.
    pub fn start(&mut self) {
        if self.running.load(Ordering::SeqCst) {
            return;
        }

        self.running.store(true, Ordering::SeqCst);
        let chunk_size = self.config.chunk_size.max(1);

        for thread_id in 0..self.config.num_threads {
            let running = Arc::clone(&self.running);
            let active_work = Arc::clone(&self.active_work);
            let thread_hashes = Arc::clone(&self.thread_hashes);
            let found_shares = Arc::clone(&self.found_shares);
            let best_diff_bits = Arc::clone(&self.best_diff_bits);

            let handle = std::thread::spawn(move || {
                let engine = MiningEngine::new();

                while running.load(Ordering::Relaxed) {
                    let current_work = {
                        let guard = active_work.read().unwrap();
                        guard.clone()
                    };

                    let Some(active) = current_work else {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    };

                    // Each immutable work generation owns its nonce allocator.
                    // Exhaustion never wraps into already scanned nonces.
                    let limit = 1u64 << 32;
                    let allocation = active.nonce_counter.try_update(
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                        |next| {
                            (next < limit)
                                .then(|| next.saturating_add(chunk_size as u64).min(limit))
                        },
                    );
                    let Ok(start_nonce) = allocation else {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    let count = (limit - start_nonce).min(chunk_size as u64) as u32;
                    let result = engine.scan(&active.work, start_nonce as u32, count);
                    let computed = result
                        .as_ref()
                        .map(|res| res.hashes_computed)
                        .unwrap_or(count as u64);
                    thread_hashes[thread_id].fetch_add(computed, Ordering::Relaxed);
                    // Do not enqueue a result after a clean job/session transition.
                    let guard = active_work.read().unwrap();
                    if !guard.as_ref().is_some_and(|current| {
                        Arc::ptr_eq(&current.nonce_counter, &active.nonce_counter)
                    }) {
                        continue;
                    }

                    if let Some(res) = result {
                        let diff = hash_difficulty(&res.hash);
                        Self::update_atomic_max_f64(&best_diff_bits, diff);
                        let share = FoundShare {
                            job_id: active.job_id.clone(),
                            extranonce2: active.extranonce2.clone(),
                            ntime: active.ntime.clone(),
                            nonce: res.nonce,
                            hash: res.hash,
                            difficulty: diff,
                        };
                        let mut shares = found_shares.lock().unwrap();
                        shares.push(share);
                    }
                }
            });

            self.worker_handles.push(handle);
        }
    }

    /// Stop all worker threads.
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        for handle in self.worker_handles.drain(..) {
            let _ = handle.join();
        }
    }

    /// Update metrics, hashrate calculations, best difficulty, earnings, and uptime.
    pub fn update_metrics(&mut self, delta_secs: f64) {
        let mut total = 0u64;
        let mut current_period_hashes = 0u64;

        for (i, counter) in self.thread_hashes.iter().enumerate() {
            let h = counter.load(Ordering::Relaxed);
            let diff = h.saturating_sub(self.prev_thread_hashes[i]);
            self.prev_thread_hashes[i] = h;
            current_period_hashes += diff;
            total += h;

            if i < self.state.thread_metrics.len() {
                self.state.thread_metrics[i].hashes = h;
                if delta_secs > 0.0 {
                    self.state.thread_metrics[i].hashrate = (diff as f64) / delta_secs;
                }
            }
        }

        self.state.total_hashes = total;

        let atomic_best = f64::from_bits(self.best_diff_bits.load(Ordering::Relaxed));
        if atomic_best.is_finite() && atomic_best > self.state.best_difficulty {
            self.state.best_difficulty = atomic_best;
        }

        // Roll extranonce2 automatically if 32-bit nonce space nears wraparound.
        let exhausted = self
            .active_work
            .read()
            .unwrap()
            .as_ref()
            .is_some_and(|work| work.nonce_counter.load(Ordering::Relaxed) >= (1u64 << 32));
        if self.current_notify.is_some() && exhausted {
            self.apply_current_notify();
        }

        if delta_secs > 0.0 {
            let hr = (current_period_hashes as f64) / delta_secs;
            self.state.current_hashrate = hr;
            if hr > self.state.peak_hashrate {
                self.state.peak_hashrate = hr;
            }
            let added_secs = delta_secs.round() as u64;
            self.state.uptime_secs = self.state.uptime_secs.saturating_add(added_secs.max(1));
            self.state.accumulate_earnings(delta_secs);
        }
    }

    /// Process incoming Stratum events and update dashboard state and mining work accordingly.
    pub fn handle_stratum_event(&mut self, event: StratumEvent) {
        match event {
            StratumEvent::Connected => {
                self.state.stratum_connected = true;
                self.state
                    .push_log("Mit Stratum-Server verbunden (autorisiert)".to_string());
            }
            StratumEvent::Subscribed {
                extranonce1,
                extranonce2_size,
            } => {
                self.extranonce1 = extranonce1.clone();
                self.extranonce2_size = (extranonce2_size as usize).clamp(1, 32);
                self.extranonce2_counter = 0;
                self.state.push_log(format!(
                    "Stratum Subscribed: en1={}, en2_size={}",
                    extranonce1, self.extranonce2_size
                ));
                self.apply_current_notify();
            }
            StratumEvent::DifficultyChanged(diff) => {
                if diff > 0.0 && diff.is_finite() {
                    self.current_difficulty = diff;
                    self.state.target_difficulty = diff;
                    self.state
                        .push_log(format!("Pool-Difficulty gesetzt: {}", diff));
                    self.apply_current_notify();
                }
            }
            StratumEvent::Disconnected(reason) => {
                self.state.stratum_connected = false;
                self.current_notify = None;
                *self.active_work.write().unwrap() = None;
                self.found_shares.lock().unwrap().clear();
                self.extranonce1.clear();
                self.extranonce2_counter = 0;
                self.state.current_job_id.clear();
                self.state.current_hashrate = 0.0;
                self.state
                    .push_log(format!("Verbindung getrennt: {}", reason));
            }
            StratumEvent::ShareAccepted { job_id, nonce } => {
                self.state.shares_accepted += 1;
                self.state.push_log(format!(
                    "Share akzeptiert! Job: {}, Nonce: {}",
                    job_id, nonce
                ));
            }
            StratumEvent::ShareRejected {
                job_id,
                nonce,
                reason,
            } => {
                self.state.shares_rejected += 1;
                self.state.push_log(format!(
                    "Share abgelehnt ({}) Job: {}, Nonce: {}",
                    reason, job_id, nonce
                ));
            }
            StratumEvent::NewJob(notify) => {
                let job_id = notify.job_id.clone();
                self.current_notify = Some(notify);
                self.state.current_job_id = job_id.clone();
                self.state
                    .push_log(format!("Neuer Mining-Job empfangen: {}", job_id));
                self.apply_current_notify();
            }
            StratumEvent::Error(err) => {
                self.state.push_log(format!("Stratum-Fehler: {}", err));
            }
        }
    }
}

impl Drop for MiningCoordinator {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod correctness_tests {
    use super::*;

    #[test]
    fn count_only_hashes_actually_scanned_and_clear_disconnected_work() {
        let mut coordinator = MiningCoordinator::new(CoordinatorConfig {
            num_threads: 1,
            chunk_size: 1000,
            ..Default::default()
        });
        coordinator.set_work(
            WorkUnit::new(&[0; 80], Target::from_bytes([255; 32])),
            "job".into(),
        );
        let started = std::time::Instant::now();
        coordinator.start();
        // Worker scheduling can take longer than a fixed sleep under a busy
        // workspace build. Wait for the actual result with a bounded deadline.
        while coordinator.found_shares.lock().unwrap().is_empty()
            && started.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        coordinator.stop();
        coordinator.update_metrics(started.elapsed().as_secs_f64());
        let shares = coordinator.drain_found_shares();
        assert!(
            !shares.is_empty(),
            "worker produced no share within five seconds"
        );
        assert_eq!(
            coordinator.dashboard_state().total_hashes,
            shares.len() as u64
        );
        coordinator.handle_stratum_event(StratumEvent::Disconnected("offline".into()));
        assert!(coordinator.active_work.read().unwrap().is_none());
        assert!(coordinator.current_notify.is_none());
        assert!(coordinator.drain_found_shares().is_empty());
    }
}
