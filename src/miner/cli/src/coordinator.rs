//! Coordinator for mining threads and stratum synchronization.

use crate::dashboard::{DashboardState, ThreadMetric};
use spreadmine_engine::cpu_features::ImplementationTier;
use spreadmine_engine::sha256d::{MiningEngine, WorkUnit};
use spreadmine_optimization::topology::detect_topology;
use spreadmine_stratum::client::StratumEvent;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

/// Configuration options for the mining coordinator
#[derive(Debug, Clone)]
pub struct CoordinatorConfig {
    /// Number of mining worker threads
    pub num_threads: usize,
    /// Chunk size of nonces per batch
    pub chunk_size: u32,
    /// Target Stratum endpoint URL
    pub stratum_url: String,
    /// Initial target difficulty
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

/// A share found by the mining threads that meets target difficulty
#[derive(Debug, Clone)]
pub struct FoundShare {
    /// Job ID the share belongs to
    pub job_id: String,
    /// Nonce that satisfied target
    pub nonce: u32,
    /// Resulting SHA-256d hash
    pub hash: [u8; 32],
    /// Solved difficulty
    pub difficulty: f64,
}

#[derive(Clone)]
struct ActiveWork {
    job_id: String,
    work: WorkUnit,
}

/// Multi-threaded mining coordinator managing CPU workers, dynamic nonce chunks,
/// and stratum synchronization.
pub struct MiningCoordinator {
    config: CoordinatorConfig,
    state: DashboardState,
    running: Arc<AtomicBool>,
    nonce_counter: Arc<AtomicU32>,
    active_work: Arc<RwLock<Option<ActiveWork>>>,
    thread_hashes: Arc<Vec<AtomicU64>>,
    prev_thread_hashes: Vec<u64>,
    found_shares: Arc<Mutex<Vec<FoundShare>>>,
    worker_handles: Vec<std::thread::JoinHandle<()>>,
}

impl MiningCoordinator {
    /// Create a new coordinator with given configuration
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

        Self {
            prev_thread_hashes: vec![0; config.num_threads],
            thread_hashes: Arc::new(thread_hashes),
            config,
            state,
            running: Arc::new(AtomicBool::new(false)),
            nonce_counter: Arc::new(AtomicU32::new(0)),
            active_work: Arc::new(RwLock::new(None)),
            found_shares: Arc::new(Mutex::new(Vec::new())),
            worker_handles: Vec::new(),
        }
    }

    /// Access current dashboard state
    pub fn dashboard_state(&self) -> &DashboardState {
        &self.state
    }

    /// Mutable access to dashboard state
    pub fn dashboard_state_mut(&mut self) -> &mut DashboardState {
        &mut self.state
    }

    /// Set current active work unit and job ID
    pub fn set_work(&mut self, work: WorkUnit, job_id: String) {
        self.state.current_job_id = job_id.clone();
        self.nonce_counter.store(0, Ordering::SeqCst);
        let mut w = self.active_work.write().unwrap();
        *w = Some(ActiveWork { job_id, work });
    }

    /// Drain all found shares collected by worker threads
    pub fn drain_found_shares(&self) -> Vec<FoundShare> {
        let mut shares = self.found_shares.lock().unwrap();
        std::mem::take(&mut *shares)
    }

    /// Start worker threads
    pub fn start(&mut self) {
        if self.running.load(Ordering::SeqCst) {
            return;
        }

        self.running.store(true, Ordering::SeqCst);
        let chunk_size = self.config.chunk_size;

        for thread_id in 0..self.config.num_threads {
            let running = Arc::clone(&self.running);
            let nonce_counter = Arc::clone(&self.nonce_counter);
            let active_work = Arc::clone(&self.active_work);
            let thread_hashes = Arc::clone(&self.thread_hashes);
            let found_shares = Arc::clone(&self.found_shares);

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

                    let start_nonce = nonce_counter.fetch_add(chunk_size, Ordering::Relaxed);
                    let result = engine.scan(&active.work, start_nonce, chunk_size);
                    thread_hashes[thread_id].fetch_add(chunk_size as u64, Ordering::Relaxed);

                    if let Some(res) = result {
                        let share = FoundShare {
                            job_id: active.job_id.clone(),
                            nonce: res.nonce,
                            hash: res.hash,
                            difficulty: 1.0,
                        };
                        let mut shares = found_shares.lock().unwrap();
                        shares.push(share);
                    }
                }
            });

            self.worker_handles.push(handle);
        }
    }

    /// Stop all worker threads
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        for handle in self.worker_handles.drain(..) {
            let _ = handle.join();
        }
    }

    /// Update metrics, hashrate calculations, and uptime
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

        if delta_secs > 0.0 {
            let hr = (current_period_hashes as f64) / delta_secs;
            self.state.current_hashrate = hr;
            if hr > self.state.peak_hashrate {
                self.state.peak_hashrate = hr;
            }
            let added_secs = delta_secs.round() as u64;
            self.state.uptime_secs = self.state.uptime_secs.saturating_add(added_secs.max(1));
        }
    }

    /// Process incoming stratum events and update dashboard state accordingly
    pub fn handle_stratum_event(&mut self, event: StratumEvent) {
        match event {
            StratumEvent::Connected => {
                self.state.stratum_connected = true;
                self.state.push_log("Connected to Stratum server".to_string());
            }
            StratumEvent::Disconnected(reason) => {
                self.state.stratum_connected = false;
                self.state.push_log(format!("Disconnected: {}", reason));
            }
            StratumEvent::ShareAccepted { job_id, nonce } => {
                self.state.shares_accepted += 1;
                self.state
                    .push_log(format!("Share accepted! job: {}, nonce: {}", job_id, nonce));
            }
            StratumEvent::ShareRejected {
                job_id,
                nonce,
                reason,
            } => {
                self.state.shares_rejected += 1;
                self.state.push_log(format!(
                    "Share rejected ({}) job: {}, nonce: {}",
                    reason, job_id, nonce
                ));
            }
            StratumEvent::NewJob(notify) => {
                self.state.current_job_id = notify.job_id.clone();
                self.state
                    .push_log(format!("New job received: {}", notify.job_id));
            }
            StratumEvent::Error(err) => {
                self.state.push_log(format!("Stratum error: {}", err));
            }
        }
    }
}

impl Drop for MiningCoordinator {
    fn drop(&mut self) {
        self.stop();
    }
}
