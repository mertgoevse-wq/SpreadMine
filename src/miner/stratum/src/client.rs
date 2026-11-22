//! Stratum V1 Client Implementation
//!
//! Connects to mining pools, handles subscription, authorization,
//! job notifications, and share submission with reconnection logic.

use crate::protocol::{
    MiningAuthorize, MiningNotify, MiningSubmit, MiningSubscribe, StratumResponse, SubscribeResult,
};
use anyhow::Result;
use serde::{de::DeserializeOwned, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, Mutex, Notify, RwLock};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
#[cfg(feature = "tls")]
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
#[cfg(feature = "tls")]
use tokio_rustls::TlsConnector;
use tracing::{debug, error, info, warn};

// Type alias for our stream - concrete types work better than dyn traits
// For plain TCP: TcpStream
// For TLS: tokio_rustls::client::TlsStream<TcpStream>
// We use an enum to handle both cases
#[derive(Debug)]
enum StratumStream {
    Plain(TcpStream),
    #[cfg(feature = "tls")]
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for StratumStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            StratumStream::Plain(s) => AsyncRead::poll_read(std::pin::Pin::new(s), cx, buf),
            #[cfg(feature = "tls")]
            StratumStream::Tls(s) => AsyncRead::poll_read(std::pin::Pin::new(s.as_mut()), cx, buf),
        }
    }
}

impl AsyncWrite for StratumStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match &mut *self {
            StratumStream::Plain(s) => AsyncWrite::poll_write(std::pin::Pin::new(s), cx, buf),
            #[cfg(feature = "tls")]
            StratumStream::Tls(s) => {
                AsyncWrite::poll_write(std::pin::Pin::new(s.as_mut()), cx, buf)
            }
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            StratumStream::Plain(s) => AsyncWrite::poll_flush(std::pin::Pin::new(s), cx),
            #[cfg(feature = "tls")]
            StratumStream::Tls(s) => AsyncWrite::poll_flush(std::pin::Pin::new(s.as_mut()), cx),
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            StratumStream::Plain(s) => AsyncWrite::poll_shutdown(std::pin::Pin::new(s), cx),
            #[cfg(feature = "tls")]
            StratumStream::Tls(s) => AsyncWrite::poll_shutdown(std::pin::Pin::new(s.as_mut()), cx),
        }
    }
}

impl Unpin for StratumStream {}

/// Stratum client configuration
#[derive(Debug, Clone)]
pub struct StratumClientConfig {
    /// Pool host
    pub host: String,
    /// Pool port
    pub port: u16,
    /// Use TLS/SSL
    pub use_tls: bool,
    /// Worker username
    pub worker: String,
    /// Worker password
    pub password: String,
    /// User agent string
    pub user_agent: String,
    /// Reconnection base delay (milliseconds)
    pub reconnect_base_delay_ms: u64,
    /// Maximum reconnection delay (milliseconds)
    pub reconnect_max_delay_ms: u64,
    /// Maximum reconnection attempts (0 = infinite)
    pub max_reconnect_attempts: u32,
    /// Ping interval (seconds)
    pub ping_interval_secs: u64,
    /// Read timeout (seconds)
    pub read_timeout_secs: u64,
}

impl Default for StratumClientConfig {
    fn default() -> Self {
        StratumClientConfig {
            host: "localhost".to_string(),
            port: 3333,
            use_tls: false,
            worker: "worker".to_string(),
            password: "x".to_string(),
            user_agent: "SpreadMine/0.1".to_string(),
            reconnect_base_delay_ms: 1000,
            reconnect_max_delay_ms: 60000,
            max_reconnect_attempts: 0,
            ping_interval_secs: 30,
            read_timeout_secs: 60,
        }
    }
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Connect via TCP trying IPv4 addresses first with a 3-second connect timeout per address
/// to avoid Windows IPv6 fallback delays.
pub(crate) async fn connect_tcp_ipv4_first(addr: &str) -> Result<TcpStream> {
    let mut addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host(addr).await?.collect();
    if addrs.is_empty() {
        return Err(anyhow::anyhow!(
            "DNS lookup returned no addresses for {}",
            addr
        ));
    }

    addrs.sort_by_key(|a| if a.is_ipv4() { 0 } else { 1 });

    let mut last_err: Option<anyhow::Error> = None;
    for sock_addr in addrs {
        match timeout(Duration::from_secs(3), TcpStream::connect(sock_addr)).await {
            Ok(Ok(socket)) => {
                socket.set_nodelay(true)?;
                return Ok(socket);
            }
            Ok(Err(e)) => {
                last_err = Some(e.into());
            }
            Err(_) => {
                last_err = Some(anyhow::anyhow!(
                    "TCP connect to {} timed out after 3s",
                    sock_addr
                ));
            }
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Failed to connect to {}", addr)))
}

/// Events emitted by the Stratum client
#[derive(Debug, Clone)]
pub enum StratumEvent {
    /// Connected to pool
    Connected,
    /// Subscribed to pool with extranonce parameters
    Subscribed {
        extranonce1: String,
        extranonce2_size: u32,
    },
    /// Pool difficulty changed
    DifficultyChanged(f64),
    /// Disconnected from pool
    Disconnected(String),
    /// New mining job received
    NewJob(MiningNotify),
    /// Share accepted
    ShareAccepted { job_id: String, nonce: String },
    /// Share rejected
    ShareRejected {
        job_id: String,
        nonce: String,
        reason: String,
    },
    /// Error occurred
    Error(String),
}

/// Stratum V1 client
#[derive(Clone)]
pub struct StratumClient {
    config: Arc<RwLock<StratumClientConfig>>,
    event_tx: mpsc::UnboundedSender<StratumEvent>,
    writer_tx: Arc<Mutex<Option<mpsc::UnboundedSender<String>>>>,
    pending_requests: Arc<Mutex<HashMap<u64, oneshot::Sender<serde_json::Value>>>>,
    subscription_id: Arc<Mutex<Option<u64>>>,
    extranonce1: Arc<Mutex<Option<String>>>,
    extranonce2_size: Arc<Mutex<Option<u32>>>,
    current_job: Arc<Mutex<Option<MiningNotify>>>,
    difficulty: Arc<Mutex<Option<f64>>>,
    request_id: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    reconnect_requested: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
    reconnect_notify: Arc<Notify>,
    reconnect_attempts: Arc<Mutex<u32>>,
}

impl StratumClient {
    /// Create a new Stratum client
    pub fn new(config: StratumClientConfig) -> (Self, mpsc::UnboundedReceiver<StratumEvent>) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let client = StratumClient {
            config: Arc::new(RwLock::new(config)),
            event_tx,
            writer_tx: Arc::new(Mutex::new(None)),
            pending_requests: Arc::new(Mutex::new(HashMap::new())),
            subscription_id: Arc::new(Mutex::new(None)),
            extranonce1: Arc::new(Mutex::new(None)),
            extranonce2_size: Arc::new(Mutex::new(None)),
            current_job: Arc::new(Mutex::new(None)),
            difficulty: Arc::new(Mutex::new(None)),
            request_id: Arc::new(AtomicU64::new(1)),
            running: Arc::new(AtomicBool::new(false)),
            reconnect_requested: Arc::new(AtomicBool::new(false)),
            shutdown_notify: Arc::new(Notify::new()),
            reconnect_notify: Arc::new(Notify::new()),
            reconnect_attempts: Arc::new(Mutex::new(0)),
        };
        (client, event_rx)
    }

    /// Start the client
    pub async fn start(&self) -> Result<()> {
        self.running.store(true, Ordering::SeqCst);
        self.connect_loop().await
    }

    /// Stop the client
    pub async fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.shutdown_notify.notify_waiters();

        *self.writer_tx.lock().await = None;
        self.pending_requests.lock().await.clear();
    }

    /// Update configuration and trigger an immediate reconnect to the new pool
    pub async fn reconnect_now(&self, new_config: StratumClientConfig) {
        *self.config.write().await = new_config;
        *self.reconnect_attempts.lock().await = 0;
        *self.subscription_id.lock().await = None;
        *self.extranonce1.lock().await = None;
        *self.extranonce2_size.lock().await = None;
        *self.current_job.lock().await = None;
        *self.difficulty.lock().await = None;
        *self.writer_tx.lock().await = None;
        self.pending_requests.lock().await.clear();
        self.reconnect_requested.store(true, Ordering::SeqCst);
        self.reconnect_notify.notify_waiters();
    }

    /// Get a snapshot of the current client configuration
    pub async fn config(&self) -> StratumClientConfig {
        self.config.read().await.clone()
    }

    /// Get current pool difficulty if announced
    pub async fn difficulty(&self) -> Option<f64> {
        *self.difficulty.lock().await
    }

    /// Submit a share
    pub async fn submit_share(
        &self,
        job_id: String,
        extranonce2: String,
        ntime: String,
        nonce: String,
    ) -> Result<()> {
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);
        let cfg = self.config.read().await.clone();

        let submit = MiningSubmit {
            worker: cfg.worker,
            job_id: job_id.clone(),
            extranonce2,
            ntime,
            nonce: nonce.clone(),
        };

        let response: StratumResponse<bool> = self
            .send_request("mining.submit", &submit, request_id, cfg.read_timeout_secs)
            .await?;

        if let Some(err) = response.error {
            self.emit_event(StratumEvent::ShareRejected {
                job_id,
                nonce,
                reason: err.message.clone(),
            });
            return Err(anyhow::anyhow!("Share rejected: {}", err.message));
        }
        if response.result != Some(true) {
            self.emit_event(StratumEvent::ShareRejected {
                job_id,
                nonce,
                reason: "Pool did not explicitly accept share".to_string(),
            });
            return Err(anyhow::anyhow!("Pool did not explicitly accept share"));
        }
        self.emit_event(StratumEvent::ShareAccepted { job_id, nonce });
        Ok(())
    }

    /// Get current mining job
    pub async fn get_current_job(&self) -> Option<MiningNotify> {
        self.current_job.lock().await.clone()
    }

    /// Get assigned extranonce1
    pub async fn extranonce1(&self) -> Option<String> {
        self.extranonce1.lock().await.clone()
    }

    /// Get extranonce2 size
    pub async fn extranonce2_size(&self) -> Option<u32> {
        *self.extranonce2_size.lock().await
    }

    /// Main connection loop with exponential backoff reconnection
    async fn connect_loop(&self) -> Result<()> {
        let mut delay = self.config.read().await.reconnect_base_delay_ms;

        loop {
            if !self.running.load(Ordering::SeqCst) {
                break;
            }

            let cfg = self.config.read().await.clone();
            let mut immediate_reconnect = false;

            tokio::select! {
                res = self.connect_and_run(&cfg) => {
                    match res {
                        Ok(_) => {
                            info!("Stratum session ended normally");
                            delay = cfg.reconnect_base_delay_ms;
                            *self.reconnect_attempts.lock().await = 0;
                        }
                        Err(e) => {
                            warn!("Connection lost or failed: {}", e);
                            self.emit_event(StratumEvent::Disconnected(e.to_string()));
                        }
                    }
                }
                _ = self.shutdown_notify.notified() => break,
                _ = self.reconnect_notify.notified() => {
                    immediate_reconnect = true;
                }
            }

            *self.writer_tx.lock().await = None;
            self.pending_requests.lock().await.clear();

            if !self.running.load(Ordering::SeqCst) {
                break;
            }

            if immediate_reconnect || self.reconnect_requested.swap(false, Ordering::SeqCst) {
                self.reconnect_requested.store(false, Ordering::SeqCst);
                delay = self.config.read().await.reconnect_base_delay_ms;
                *self.reconnect_attempts.lock().await = 0;
                self.emit_event(StratumEvent::Disconnected(
                    "Switching Stratum endpoint".to_string(),
                ));
                continue;
            }

            // Check reconnection limits
            let mut attempts = self.reconnect_attempts.lock().await;
            *attempts += 1;
            if cfg.max_reconnect_attempts > 0 && *attempts >= cfg.max_reconnect_attempts {
                error!("Max reconnection attempts reached");
                self.emit_event(StratumEvent::Error(
                    "Max reconnection attempts reached".to_string(),
                ));
                break;
            }

            // Exponential backoff with jitter
            let jitter = rand::random::<u64>() % 1000;
            let wait_time = delay + jitter;
            warn!("Reconnecting in {} ms (attempt {})", wait_time, *attempts);

            tokio::select! {
                _ = sleep(Duration::from_millis(wait_time)) => {}
                _ = self.shutdown_notify.notified() => break,
                _ = self.reconnect_notify.notified() => {
                    self.reconnect_requested.store(false, Ordering::SeqCst);
                    delay = self.config.read().await.reconnect_base_delay_ms;
                    *attempts = 0;
                    continue;
                }
            }

            // Increase delay for next attempt (exponential backoff)
            delay = (delay * 2).min(cfg.reconnect_max_delay_ms);
        }

        Ok(())
    }

    /// Establish connection, start duplex processing, and handle session lifecycle
    async fn connect_and_run(&self, cfg: &StratumClientConfig) -> Result<()> {
        let addr = format!("{}:{}", cfg.host, cfg.port);
        info!("Connecting to {}...", addr);

        let stream = if cfg.use_tls {
            self.connect_tls(&addr, &cfg.host).await?
        } else {
            self.connect_plain(&addr).await?
        };

        let (reader, mut writer) = tokio::io::split(stream);
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        *self.writer_tx.lock().await = Some(tx);

        let shutdown_notify = self.shutdown_notify.clone();
        let reconnect_notify = self.reconnect_notify.clone();
        let writer_task = AbortOnDrop(tokio::spawn(async move {
            loop {
                tokio::select! {
                    msg = rx.recv() => {
                        match msg {
                            Some(m) => {
                                if writer.write_all(m.as_bytes()).await.is_err() { break; }
                                if writer.write_all(b"\n").await.is_err() { break; }
                                if writer.flush().await.is_err() { break; }
                            }
                            None => break,
                        }
                    }
                    _ = shutdown_notify.notified() => break,
                    _ = reconnect_notify.notified() => break,
                }
            }
        }));

        let pending_requests = self.pending_requests.clone();
        let event_tx = self.event_tx.clone();
        let current_job = self.current_job.clone();
        let difficulty_state = self.difficulty.clone();
        let running = self.running.clone();
        let shutdown_notify_reader = self.shutdown_notify.clone();
        let reconnect_notify_reader = self.reconnect_notify.clone();
        let read_timeout = cfg.read_timeout_secs;

        let mut reader_task = AbortOnDrop(tokio::spawn(async move {
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();

            loop {
                if !running.load(Ordering::SeqCst) {
                    break;
                }

                line.clear();
                let read_fut = buf_reader.read_line(&mut line);
                let n = tokio::select! {
                    res = timeout(Duration::from_secs(read_timeout), read_fut) => {
                        match res {
                            Ok(Ok(bytes)) => bytes,
                            Ok(Err(e)) => {
                                warn!("Read error: {}", e);
                                break;
                            }
                            Err(_) => {
                                warn!("Read timeout");
                                break;
                            }
                        }
                    }
                    _ = shutdown_notify_reader.notified() => break,
                    _ = reconnect_notify_reader.notified() => break,
                };

                if n == 0 {
                    info!("Connection closed by peer");
                    break;
                }

                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }

                if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
                    if let Some(method) = value.get("method").and_then(|m| m.as_str()) {
                        match method {
                            "mining.notify" => {
                                if let Some(params) = value.get("params") {
                                    if let Ok(notify) =
                                        serde_json::from_value::<MiningNotify>(params.clone())
                                    {
                                        info!("New job: {}", notify.job_id);
                                        *current_job.lock().await = Some(notify.clone());
                                        let _ = event_tx.send(StratumEvent::NewJob(notify));
                                    }
                                }
                            }
                            "mining.set_difficulty" => {
                                if let Some(diff_val) = value
                                    .get("params")
                                    .and_then(|p| p.as_array())
                                    .and_then(|a| a.first())
                                {
                                    let parsed = diff_val.as_f64().or_else(|| {
                                        diff_val.as_str().and_then(|s| s.parse::<f64>().ok())
                                    });
                                    if let Some(diff) = parsed {
                                        info!("Difficulty set to: {}", diff);
                                        *difficulty_state.lock().await = Some(diff);
                                        let _ =
                                            event_tx.send(StratumEvent::DifficultyChanged(diff));
                                    }
                                }
                            }
                            _ => {
                                debug!("Unknown notification: {}", method);
                            }
                        }
                    } else if let Some(id_num) = value.get("id").and_then(|id| id.as_u64()) {
                        let mut map = pending_requests.lock().await;
                        if let Some(tx) = map.remove(&id_num) {
                            let _ = tx.send(value);
                        }
                    }
                }
            }
        }));

        // Perform Stratum handshake
        self.subscribe(cfg).await?;
        let _ = self.suggest_difficulty(0.001).await;
        self.authorize(cfg).await?;

        self.emit_event(StratumEvent::Connected);

        // Wait for reader task to finish or encounter disconnect
        let _ = (&mut reader_task.0).await;
        drop(writer_task);

        Ok(())
    }

    /// Connect via plain TCP (IPv4-first with 3s connect timeout)
    async fn connect_plain(&self, addr: &str) -> Result<StratumStream> {
        let socket = connect_tcp_ipv4_first(addr).await?;
        Ok(StratumStream::Plain(socket))
    }

    /// Connect via TLS
    #[cfg(feature = "tls")]
    async fn connect_tls(&self, addr: &str, host: &str) -> Result<StratumStream> {
        let mut root_store = RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

        let config = ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth();

        let connector = TlsConnector::from(Arc::new(config));
        let domain = host.to_string();
        let socket = connect_tcp_ipv4_first(addr).await?;
        let tls_stream = connector.connect(domain.try_into()?, socket).await?;
        Ok(StratumStream::Tls(Box::new(tls_stream)))
    }

    /// Connect via TLS (stub when tls feature disabled)
    #[cfg(not(feature = "tls"))]
    async fn connect_tls(&self, _addr: &str, _host: &str) -> Result<StratumStream> {
        Err(anyhow::anyhow!(
            "TLS support not compiled in. Enable 'tls' feature."
        ))
    }

    /// Send mining.subscribe request
    async fn subscribe(&self, cfg: &StratumClientConfig) -> Result<()> {
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);

        let subscribe = MiningSubscribe {
            user_agent: cfg.user_agent.clone(),
            session_id: None,
        };

        let response: StratumResponse<SubscribeResult> = self
            .send_request(
                "mining.subscribe",
                &subscribe,
                request_id,
                cfg.read_timeout_secs,
            )
            .await?;

        if let Some(err) = response.error {
            return Err(anyhow::anyhow!("Subscribe failed: {}", err.message));
        }

        let result = response.result.ok_or_else(|| {
            anyhow::anyhow!("Subscribe response contained neither result nor error")
        })?;

        let extranonce1 = result.extranonce1.clone();
        let extranonce2_size = result.extranonce2_size;
        *self.subscription_id.lock().await = Some(request_id);
        *self.extranonce1.lock().await = Some(result.extranonce1);
        *self.extranonce2_size.lock().await = Some(result.extranonce2_size);
        info!(
            "Subscribed: extranonce1={}, extranonce2_size={}",
            extranonce1, extranonce2_size
        );
        self.emit_event(StratumEvent::Subscribed {
            extranonce1,
            extranonce2_size,
        });

        Ok(())
    }

    /// Send non-blocking mining.suggest_difficulty notification/request
    async fn suggest_difficulty(&self, difficulty: f64) -> Result<()> {
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);
        let request = serde_json::json!({
            "id": request_id,
            "method": "mining.suggest_difficulty",
            "params": [difficulty],
        });
        let request_str = serde_json::to_string(&request)?;
        debug!("Sending: {}", request_str);

        let writer = self.writer_tx.lock().await;
        let tx = writer
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Not connected"))?;
        tx.send(request_str)
            .map_err(|_| anyhow::anyhow!("Writer channel closed"))?;
        Ok(())
    }

    /// Send mining.authorize request
    async fn authorize(&self, cfg: &StratumClientConfig) -> Result<()> {
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);

        let authorize = MiningAuthorize {
            worker: cfg.worker.clone(),
            password: cfg.password.clone(),
        };

        let response: StratumResponse<bool> = self
            .send_request(
                "mining.authorize",
                &authorize,
                request_id,
                cfg.read_timeout_secs,
            )
            .await?;

        if let Some(err) = response.error {
            return Err(anyhow::anyhow!("Authorize failed: {}", err.message));
        }

        if let Some(result) = response.result {
            if result {
                info!("Authorized as {}", cfg.worker);
            } else {
                return Err(anyhow::anyhow!("Authorization rejected"));
            }
        } else {
            return Err(anyhow::anyhow!("Authorize returned empty result"));
        }

        Ok(())
    }

    /// Send a JSON-RPC request and wait for response
    async fn send_request<T: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &T,
        id: u64,
        read_timeout_secs: u64,
    ) -> Result<StratumResponse<R>> {
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self.pending_requests.lock().await;
            map.insert(id, tx);
        }

        let request = serde_json::json!({
            "id": id,
            "method": method,
            "params": params,
        });

        let request_str = serde_json::to_string(&request)?;
        debug!("Sending: {}", request_str);

        {
            let writer = self.writer_tx.lock().await;
            let tx = writer
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Not connected"))?;
            tx.send(request_str)
                .map_err(|_| anyhow::anyhow!("Writer channel closed"))?;
        }

        let resp_val = match timeout(Duration::from_secs(read_timeout_secs), rx).await {
            Ok(Ok(val)) => val,
            Ok(Err(_)) => {
                self.pending_requests.lock().await.remove(&id);
                return Err(anyhow::anyhow!(
                    "Response channel closed before receiving response"
                ));
            }
            Err(_) => {
                self.pending_requests.lock().await.remove(&id);
                return Err(anyhow::anyhow!("Request {} timed out", id));
            }
        };

        debug!("Received response for {}: {}", id, resp_val);
        let response: StratumResponse<R> = serde_json::from_value(resp_val)?;
        Ok(response)
    }

    /// Emit an event
    fn emit_event(&self, event: StratumEvent) {
        let _ = self.event_tx.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn null_share_response_is_not_accepted() {
        let (client, mut events) = StratumClient::new(StratumClientConfig::default());
        let client = Arc::new(client);
        let (tx, mut rx) = mpsc::unbounded_channel();
        *client.writer_tx.lock().await = Some(tx);
        let responder = Arc::clone(&client);
        let response = tokio::spawn(async move {
            let request: serde_json::Value =
                serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
            let id = request["id"].as_u64().unwrap();
            responder
                .pending_requests
                .lock()
                .await
                .remove(&id)
                .unwrap()
                .send(serde_json::json!({"id": id, "result": null, "error": null}))
                .unwrap();
        });
        assert!(client
            .submit_share(
                "job".into(),
                "00000000".into(),
                "00000000".into(),
                "00000000".into()
            )
            .await
            .is_err());
        response.await.unwrap();
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(event, StratumEvent::ShareAccepted { .. }));
        }
    }

    #[test]
    fn test_config_default() {
        let config = StratumClientConfig::default();
        assert_eq!(config.host, "localhost");
        assert_eq!(config.port, 3333);
        assert!(!config.use_tls);
    }

    #[test]
    fn test_client_creation() {
        let config = StratumClientConfig::default();
        let (_client, _rx) = StratumClient::new(config);
    }

    #[tokio::test]
    async fn test_stratum_v1_wire_protocol_and_reconnect_now() {
        use tokio::net::TcpListener;

        let listener1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port1 = listener1.local_addr().unwrap().port();

        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port2 = listener2.local_addr().unwrap().port();

        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<(String, serde_json::Value)>();

        let seen_tx1 = seen_tx.clone();
        let s1 = tokio::spawn(async move {
            if let Ok((stream, _)) = listener1.accept().await {
                let (r, mut w) = stream.into_split();
                let mut reader = BufReader::new(r);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                        let id = val.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                        let method = val
                            .get("method")
                            .and_then(|m| m.as_str())
                            .unwrap_or("")
                            .to_string();
                        let _ = seen_tx1.send((method.clone(), val["params"].clone()));
                        match method.as_str() {
                            "mining.subscribe" => {
                                let resp = format!(
                                    "{{\"id\":{},\"result\":[[[\"mining.set_difficulty\",\"s1\"],[\"mining.notify\",\"s1\"]],\"deadbeef\",4],\"error\":null}}\n",
                                    id
                                );
                                let _ = w.write_all(resp.as_bytes()).await;
                                let _ = w.flush().await;
                            }
                            "mining.authorize" => {
                                let diff_num = "{\"id\":null,\"method\":\"mining.set_difficulty\",\"params\":[0.001]}\n";
                                let diff_str = "{\"id\":null,\"method\":\"mining.set_difficulty\",\"params\":[\"0.25\"]}\n";
                                let notify = "{\"id\":null,\"method\":\"mining.notify\",\"params\":[\"j1\",\"0000\",\"0100\",\"ffff\",[],\"20000000\",\"1d00ffff\",\"65432100\",true]}\n";
                                let auth_resp =
                                    format!("{{\"id\":{},\"result\":true,\"error\":null}}\n", id);
                                let _ = w.write_all(diff_num.as_bytes()).await;
                                let _ = w.write_all(diff_str.as_bytes()).await;
                                let _ = w.write_all(notify.as_bytes()).await;
                                let _ = w.write_all(auth_resp.as_bytes()).await;
                                let _ = w.flush().await;
                            }
                            _ => {}
                        }
                    }
                    line.clear();
                }
            }
        });

        let s2 = tokio::spawn(async move {
            if let Ok((stream, _)) = listener2.accept().await {
                let (r, mut w) = stream.into_split();
                let mut reader = BufReader::new(r);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                        let id = val.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                        let method = val.get("method").and_then(|m| m.as_str()).unwrap_or("");
                        match method {
                            "mining.subscribe" => {
                                let resp = format!(
                                    "{{\"id\":{},\"result\":[[[\"mining.notify\",\"s2\"]],\"cafebabe\",8],\"error\":null}}\n",
                                    id
                                );
                                let _ = w.write_all(resp.as_bytes()).await;
                                let _ = w.flush().await;
                            }
                            "mining.authorize" => {
                                let auth_resp =
                                    format!("{{\"id\":{},\"result\":true,\"error\":null}}\n", id);
                                let _ = w.write_all(auth_resp.as_bytes()).await;
                                let _ = w.flush().await;
                            }
                            _ => {}
                        }
                    }
                    line.clear();
                }
            }
        });

        let cfg1 = StratumClientConfig {
            host: "127.0.0.1".to_string(),
            port: port1,
            worker: "1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69.w1".to_string(),
            password: "x".to_string(),
            read_timeout_secs: 5,
            ..Default::default()
        };
        let (client, mut rx) = StratumClient::new(cfg1.clone());
        let client_handle = {
            let c = client.clone();
            tokio::spawn(async move {
                let _ = c.start().await;
            })
        };

        let mut saw_sub1 = false;
        let mut saw_connected = false;
        let mut saw_job = false;
        let mut diffs = Vec::new();

        let _ = timeout(Duration::from_secs(3), async {
            while let Some(ev) = rx.recv().await {
                match ev {
                    StratumEvent::Subscribed {
                        extranonce1,
                        extranonce2_size,
                    } => {
                        assert_eq!(extranonce1, "deadbeef");
                        assert_eq!(extranonce2_size, 4);
                        saw_sub1 = true;
                    }
                    StratumEvent::DifficultyChanged(d) => diffs.push(d),
                    StratumEvent::NewJob(j) => {
                        assert_eq!(j.job_id, "j1");
                        saw_job = true;
                    }
                    StratumEvent::Connected => {
                        saw_connected = true;
                    }
                    _ => {}
                }
                if saw_sub1 && saw_connected && saw_job && diffs.len() >= 2 {
                    break;
                }
            }
        })
        .await;

        assert!(saw_sub1);
        assert!(saw_connected);
        assert!(saw_job);
        assert_eq!(diffs, vec![0.001, 0.25]);
        assert_eq!(client.difficulty().await, Some(0.25));

        // Verify wire format of subscribe, suggest_difficulty, authorize
        let mut wire_msgs = Vec::new();
        while let Ok(m) = seen_rx.try_recv() {
            wire_msgs.push(m);
        }
        assert_eq!(wire_msgs[0].0, "mining.subscribe");
        assert!(wire_msgs[0].1.is_array());
        assert_eq!(wire_msgs[1].0, "mining.suggest_difficulty");
        assert_eq!(wire_msgs[1].1, serde_json::json!([0.001]));
        assert_eq!(wire_msgs[2].0, "mining.authorize");
        assert_eq!(
            wire_msgs[2].1,
            serde_json::json!(["1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69.w1", "x"])
        );

        // Switch immediately to port2 via reconnect_now
        let mut cfg2 = cfg1;
        cfg2.port = port2;
        client.reconnect_now(cfg2).await;

        let mut saw_sub2 = false;
        let _ = timeout(Duration::from_secs(3), async {
            while let Some(ev) = rx.recv().await {
                if let StratumEvent::Subscribed {
                    extranonce1,
                    extranonce2_size,
                } = ev
                {
                    if extranonce1 == "cafebabe" && extranonce2_size == 8 {
                        saw_sub2 = true;
                        break;
                    }
                }
            }
        })
        .await;
        assert!(saw_sub2, "reconnect_now should connect to port2");

        client.stop().await;
        client_handle.abort();
        s1.abort();
        s2.abort();
    }
}
