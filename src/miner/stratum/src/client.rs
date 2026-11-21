//! Stratum V1 Client Implementation
//!
//! Connects to mining pools, handles subscription, authorization,
//! job notifications, and share submission with reconnection logic.

use crate::protocol::{
    MiningAuthorize, MiningNotify, MiningSubmit, MiningSubscribe, StratumResponse, SubscribeResult,
};
use anyhow::Result;
use serde::{de::DeserializeOwned, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Mutex, Notify};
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
    Tls(tokio_rustls::client::TlsStream<TcpStream>),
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
            StratumStream::Tls(s) => AsyncRead::poll_read(std::pin::Pin::new(s), cx, buf),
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
            StratumStream::Tls(s) => AsyncWrite::poll_write(std::pin::Pin::new(s), cx, buf),
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            StratumStream::Plain(s) => AsyncWrite::poll_flush(std::pin::Pin::new(s), cx),
            #[cfg(feature = "tls")]
            StratumStream::Tls(s) => AsyncWrite::poll_flush(std::pin::Pin::new(s), cx),
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            StratumStream::Plain(s) => AsyncWrite::poll_shutdown(std::pin::Pin::new(s), cx),
            #[cfg(feature = "tls")]
            StratumStream::Tls(s) => AsyncWrite::poll_shutdown(std::pin::Pin::new(s), cx),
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

/// Events emitted by the Stratum client
#[derive(Debug, Clone)]
pub enum StratumEvent {
    /// Connected to pool
    Connected,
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
pub struct StratumClient {
    config: StratumClientConfig,
    event_tx: mpsc::UnboundedSender<StratumEvent>,
    stream: Arc<Mutex<Option<StratumStream>>>,
    subscription_id: Arc<Mutex<Option<u64>>>,
    extranonce1: Arc<Mutex<Option<String>>>,
    extranonce2_size: Arc<Mutex<Option<u32>>>,
    current_job: Arc<Mutex<Option<MiningNotify>>>,
    request_id: AtomicU64,
    running: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
    reconnect_attempts: Arc<Mutex<u32>>,
}

impl StratumClient {
    /// Create a new Stratum client
    pub fn new(config: StratumClientConfig) -> (Self, mpsc::UnboundedReceiver<StratumEvent>) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let client = StratumClient {
            config,
            event_tx,
            stream: Arc::new(Mutex::new(None)),
            subscription_id: Arc::new(Mutex::new(None)),
            extranonce1: Arc::new(Mutex::new(None)),
            extranonce2_size: Arc::new(Mutex::new(None)),
            current_job: Arc::new(Mutex::new(None)),
            request_id: AtomicU64::new(1),
            running: Arc::new(AtomicBool::new(false)),
            shutdown_notify: Arc::new(Notify::new()),
            reconnect_attempts: Arc::new(Mutex::new(0)),
        };
        (client, event_rx)
    }

    /// Start the client
    pub async fn start(&self) -> Result<()> {
        self.running.store(true, Ordering::Relaxed);
        self.connect_loop().await
    }

    /// Stop the client
    pub async fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
        self.shutdown_notify.notify_waiters();

        let mut stream = self.stream.lock().await;
        if let Some(mut s) = stream.take() {
            let _ = s.shutdown().await;
        }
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

        let submit = MiningSubmit {
            worker: self.config.worker.clone(),
            job_id,
            extranonce2,
            ntime,
            nonce,
        };

        let response: StratumResponse<bool> = self
            .send_request("mining.submit", &submit, request_id)
            .await?;

        if let Some(err) = response.error {
            return Err(anyhow::anyhow!("Share rejected: {}", err.message));
        }
        if let Some(result) = response.result {
            if !result {
                return Err(anyhow::anyhow!("Share rejected by pool"));
            }
        }
        Ok(())
    }

    /// Get current mining job
    pub async fn get_current_job(&self) -> Option<MiningNotify> {
        self.current_job.lock().await.clone()
    }

    /// Main connection loop with exponential backoff reconnection
    async fn connect_loop(&self) -> Result<()> {
        let mut delay = self.config.reconnect_base_delay_ms;

        loop {
            if !self.running.load(Ordering::Relaxed) {
                break;
            }

            match self.connect().await {
                Ok(_) => {
                    info!("Successfully connected to pool");
                    delay = self.config.reconnect_base_delay_ms;
                    *self.reconnect_attempts.lock().await = 0;

                    // Handle messages until disconnected
                    if let Err(e) = self.handle_messages().await {
                        warn!("Connection lost: {}", e);
                        self.emit_event(StratumEvent::Disconnected(e.to_string()));
                    }
                }
                Err(e) => {
                    error!("Connection failed: {}", e);
                    self.emit_event(StratumEvent::Disconnected(e.to_string()));
                }
            }

            // Check reconnection limits
            let mut attempts = self.reconnect_attempts.lock().await;
            *attempts += 1;
            if self.config.max_reconnect_attempts > 0
                && *attempts >= self.config.max_reconnect_attempts
            {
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
            }

            // Increase delay for next attempt (exponential backoff)
            delay = (delay * 2).min(self.config.reconnect_max_delay_ms);
        }

        Ok(())
    }

    /// Establish connection to pool
    async fn connect(&self) -> Result<()> {
        let addr = format!("{}:{}", self.config.host, self.config.port);
        info!("Connecting to {}...", addr);

        let stream = if self.config.use_tls {
            self.connect_tls(&addr).await?
        } else {
            self.connect_plain(&addr).await?
        };

        // Store the stream for later use
        *self.stream.lock().await = Some(stream);

        // Send mining.subscribe
        self.subscribe().await?;

        // Send mining.authorize
        self.authorize().await?;

        self.emit_event(StratumEvent::Connected);
        Ok(())
    }

    /// Connect via plain TCP
    async fn connect_plain(&self, addr: &str) -> Result<StratumStream> {
        let socket = TcpStream::connect(addr).await?;
        socket.set_nodelay(true)?;
        Ok(StratumStream::Plain(socket))
    }

    /// Connect via TLS
    #[cfg(feature = "tls")]
    async fn connect_tls(&self, addr: &str) -> Result<StratumStream> {
        let mut root_store = RootCertStore::empty();
        // webpki-roots 0.25: TLS_SERVER_ROOTS is a slice &[TrustAnchor], extend from iterator
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter());

        let config = ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth();

        let connector = TlsConnector::from(Arc::new(config));
        let domain = self.config.host.clone();
        let socket = TcpStream::connect(addr).await?;
        socket.set_nodelay(true)?;
        let tls_stream = connector.connect(domain.try_into()?, socket).await?;
        Ok(StratumStream::Tls(tls_stream))
    }

    /// Connect via TLS (stub when tls feature disabled)
    #[cfg(not(feature = "tls"))]
    async fn connect_tls(&self, _addr: &str) -> Result<StratumStream> {
        Err(anyhow::anyhow!(
            "TLS support not compiled in. Enable 'tls' feature."
        ))
    }

    /// Send mining.subscribe request
    async fn subscribe(&self) -> Result<()> {
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);

        let subscribe = MiningSubscribe {
            user_agent: self.config.user_agent.clone(),
            session_id: None,
        };

        let response: StratumResponse<SubscribeResult> = self
            .send_request("mining.subscribe", &subscribe, request_id)
            .await?;

        if let Some(result) = response.result {
            let extranonce1 = result.extranonce1.clone();
            let extranonce2_size = result.extranonce2_size;
            *self.subscription_id.lock().await = Some(request_id);
            *self.extranonce1.lock().await = Some(result.extranonce1);
            *self.extranonce2_size.lock().await = Some(result.extranonce2_size);
            info!(
                "Subscribed: extranonce1={}, extranonce2_size={}",
                extranonce1, extranonce2_size
            );
        } else if let Some(err) = response.error {
            return Err(anyhow::anyhow!("Subscribe failed: {}", err.message));
        }

        Ok(())
    }

    /// Send mining.authorize request
    async fn authorize(&self) -> Result<()> {
        let request_id = self.request_id.fetch_add(1, Ordering::Relaxed);

        let authorize = MiningAuthorize {
            worker: self.config.worker.clone(),
            password: self.config.password.clone(),
        };

        let response: StratumResponse<bool> = self
            .send_request("mining.authorize", &authorize, request_id)
            .await?;

        if let Some(result) = response.result {
            if result {
                info!("Authorized as {}", self.config.worker);
            } else {
                return Err(anyhow::anyhow!("Authorization rejected"));
            }
        } else if let Some(err) = response.error {
            return Err(anyhow::anyhow!("Authorize failed: {}", err.message));
        }

        Ok(())
    }

    /// Send a JSON-RPC request and wait for response
    async fn send_request<T: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &T,
        id: u64,
    ) -> Result<StratumResponse<R>> {
        let mut stream = self.stream.lock().await;
        let stream = stream
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Not connected"))?;

        let request = serde_json::json!({
            "id": id,
            "method": method,
            "params": params,
        });

        let request_str = serde_json::to_string(&request)?;
        debug!("Sending: {}", request_str);
        stream.write_all(request_str.as_bytes()).await?;
        stream.write_all(b"\n").await?;
        stream.flush().await?;

        // Read response using BufReader
        let mut buf_reader = BufReader::new(&mut *stream);
        let mut line = String::new();
        let read_fut = buf_reader.read_line(&mut line);
        let response_str =
            timeout(Duration::from_secs(self.config.read_timeout_secs), read_fut).await??;

        if response_str == 0 {
            return Err(anyhow::anyhow!("Connection closed by peer"));
        }

        debug!("Received: {}", line);
        let response: StratumResponse<R> = serde_json::from_str(&line)?;
        Ok(response)
    }

    /// Handle incoming messages (notifications and responses)
    async fn handle_messages(&self) -> Result<()> {
        let mut stream = self.stream.lock().await;
        let stream = stream
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Not connected"))?;

        let mut buf_reader = BufReader::new(&mut *stream);
        let mut line = String::new();

        loop {
            if !self.running.load(Ordering::Relaxed) {
                break;
            }

            line.clear();
            let read_fut = buf_reader.read_line(&mut line);
            let n = tokio::select! {
                result = timeout(Duration::from_secs(self.config.read_timeout_secs), read_fut) => {
                    result??
                }
                _ = self.shutdown_notify.notified() => break,
            };

            if n == 0 {
                return Err(anyhow::anyhow!("Connection closed by peer"));
            }

            if line.trim().is_empty() {
                continue;
            }

            if let Err(e) = self.process_message(line.trim()).await {
                error!("Failed to process message: {}", e);
            }
        }

        Ok(())
    }

    /// Process a single message
    async fn process_message(&self, line: &str) -> Result<()> {
        // Try to parse as notification (no id field)
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
            if value.get("id").is_none() {
                // It's a notification
                if let Some(method) = value.get("method").and_then(|m| m.as_str()) {
                    match method {
                        "mining.notify" => {
                            if let Some(params) = value.get("params") {
                                let notify: MiningNotify = serde_json::from_value(params.clone())?;
                                info!("New job: {}", notify.job_id);
                                *self.current_job.lock().await = Some(notify.clone());
                                self.emit_event(StratumEvent::NewJob(notify));
                            }
                        }
                        "mining.set_difficulty" => {
                            // Handle difficulty adjustment
                            if let Some(params) = value.get("params") {
                                if let Some(diff) = params.as_array().and_then(|a| a.first()) {
                                    if let Some(diff_str) = diff.as_str() {
                                        info!("Difficulty set to: {}", diff_str);
                                    }
                                }
                            }
                        }
                        _ => {
                            debug!("Unknown notification: {}", method);
                        }
                    }
                }
            } else {
                // It's a response to our request - handled in send_request
                debug!("Response received: {}", line);
            }
        }

        Ok(())
    }

    /// Emit an event
    fn emit_event(&self, event: StratumEvent) {
        if self.event_tx.send(event).is_err() {
            // Receiver dropped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
