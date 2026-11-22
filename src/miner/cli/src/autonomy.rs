//! Supervised CPU mining. Pool shares are evidence of work, never proof of payout.
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::{Child, Command};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// XMRig autosave replaces max-threads-hint with generated algorithm thread lists.
// Keep the inputs used to measure its algo-perf outside that normalized config.
fn calibration_metadata(config: &Config) -> Value {
    json!({"miner_path": config.miner_path, "max_cpu_percent": config.max_cpu_percent})
}

fn cached_calibration(config: &Config, runtime: &Value, metadata: &Value) -> Option<Value> {
    (metadata == &calibration_metadata(config) && runtime["algo-perf"].is_object())
        .then(|| runtime["algo-perf"].clone())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub miner_path: String,
    pub electricity_eur_kwh: f64,
    pub max_cpu_percent: u8,
    pub allow_unpriced: bool,
    pub min_run_secs: u64,
    pub switch_gain_percent: f64,
    pub quote_max_age_secs: u64,
    pub api_port: u16,
    pub profiles: Vec<Profile>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            miner_path: "tools/xmrig/xmrig.exe".into(),
            electricity_eur_kwh: 0.0,
            max_cpu_percent: 50,
            allow_unpriced: false,
            min_run_secs: 900,
            switch_gain_percent: 10.0,
            quote_max_age_secs: 600,
            api_port: 18088,
            profiles: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    pub coin: String,
    /// Empty only for a pool-managed algorithm-switching XMRig fork.
    pub algorithm: String,
    pub pool: String,
    pub user: String,
    pub password: String,
    pub tls: bool,
    pub pool_managed: bool,
    pub fee_percent: f64,
    pub hashrate_hs: f64,
    pub power_watts: f64,
    pub quote: Option<Quote>,
    /// Optional HTTPS JSON feed: {eur_per_khs_day, timestamp}.
    pub quote_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quote {
    pub eur_per_khs_day: f64,
    pub timestamp: u64,
}

pub fn net_per_day(profile: &Profile, config: &Config, now: u64) -> Option<f64> {
    let q = profile.quote.as_ref()?;
    if q.timestamp > now.saturating_add(30)
        || now.saturating_sub(q.timestamp) > config.quote_max_age_secs
        || !q.eur_per_khs_day.is_finite()
        || q.eur_per_khs_day < 0.0
        || profile.hashrate_hs <= 0.0
    {
        return None;
    }
    Some(
        q.eur_per_khs_day * profile.hashrate_hs / 1000.0 * (1.0 - profile.fee_percent / 100.0)
            - profile.power_watts / 1000.0 * 24.0 * config.electricity_eur_kwh,
    )
}

/// Pure policy; failed routes are excluded before selection by the supervisor.
pub fn choose_profile<'a>(
    config: &'a Config,
    active: Option<&str>,
    started: u64,
    now: u64,
    blocked: &HashSet<String>,
) -> Option<&'a Profile> {
    let eligible: Vec<_> = config
        .profiles
        .iter()
        .filter(|p| !blocked.contains(&p.id))
        .filter(|p| {
            net_per_day(p, config, now).is_some_and(|n| n > 0.0)
                || (config.allow_unpriced && net_per_day(p, config, now).is_none())
        })
        .collect();
    let current = eligible
        .iter()
        .copied()
        .find(|p| Some(p.id.as_str()) == active);
    let best = eligible.iter().copied().max_by(|a, b| {
        net_per_day(a, config, now)
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&net_per_day(b, config, now).unwrap_or(f64::NEG_INFINITY))
            .then_with(|| b.id.cmp(&a.id))
    })?;
    if let Some(cur) = current {
        if now.saturating_sub(started) < config.min_run_secs {
            return Some(cur);
        }
        match (
            net_per_day(cur, config, now),
            net_per_day(best, config, now),
        ) {
            (Some(c), Some(b)) if b <= c * (1.0 + config.switch_gain_percent / 100.0) => {
                return Some(cur)
            }
            (None, None) => return Some(cur),
            _ => {}
        }
    }
    Some(best)
}

pub struct AutonomyManager {
    config: Config,
    config_path: PathBuf,
    child: Option<Child>,
    active: Option<String>,
    started: u64,
    last_feed: u64,
    failures: HashMap<String, u64>,
    token: String,
    state: String,
    reason: String,
    last_error: Option<String>,
    hashrate: Option<f64>,
    current_algorithm: Option<String>,
    accepted: u64,
    rejected: u64,
    last_sample: Option<u64>,
    last_progress: u64,
    active_launch_key: Option<String>,
    pool_report: Option<Value>,
    pool_report_error: Option<String>,
    session_accepted: u64,
    session_rejected: u64,
    client: reqwest::Client,
}

impl Default for AutonomyManager {
    fn default() -> Self {
        Self::load(PathBuf::from("config/autonomy.local.json"))
    }
}

impl AutonomyManager {
    fn load(config_path: PathBuf) -> Self {
        let loaded = match std::fs::read(&config_path) {
            Ok(bytes) => serde_json::from_slice::<Config>(&bytes)
                .context("Ungültige CPU-Konfiguration")
                .and_then(|c| {
                    validate(&c)?;
                    Ok(c)
                }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e.into()),
        };
        let (config, last_error) = match loaded {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(e.to_string())),
        };
        Self {
            config,
            config_path,
            child: None,
            active: None,
            started: 0,
            last_feed: 0,
            failures: HashMap::new(),
            token: format!("{:032x}", rand::random::<u128>()),
            state: "idle".into(),
            reason: "CPU-Automatik noch nicht eingerichtet".into(),
            last_error,
            hashrate: None,
            current_algorithm: None,
            accepted: 0,
            rejected: 0,
            last_sample: None,
            last_progress: 0,
            active_launch_key: None,
            pool_report: None,
            pool_report_error: None,
            session_accepted: 0,
            session_rejected: 0,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(8))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("HTTP client"),
        }
    }

    pub fn status(&self) -> Value {
        let now = now_secs();
        let profiles: Vec<_> = self
            .config
            .profiles
            .iter()
            .map(|p| {
                json!({
                    "id":p.id,"coin":p.coin,"algorithm":p.algorithm,"pool":p.pool,
                    "pool_managed":p.pool_managed,"net_eur_day":net_per_day(p,&self.config,now),
                    "quote_timestamp":p.quote.as_ref().map(|q|q.timestamp),
                    "cooldown_until":self.failures.get(&p.id),
                })
            })
            .collect();
        // Passwords and the local miner API token never leave the supervisor.
        let mut config = serde_json::to_value(&self.config).unwrap_or(json!({}));
        if let Some(profiles) = config["profiles"].as_array_mut() {
            for profile in profiles {
                profile.as_object_mut().unwrap().remove("password");
            }
        }
        json!({"enabled":self.config.enabled,"state":self.state,"reason":self.reason,
            "active_profile":self.active,"profiles":profiles,"hashrate_hs":self.hashrate,"current_algorithm":self.current_algorithm,
            "accepted":self.accepted,"rejected":self.rejected,"last_error":self.last_error,
            "last_sample":self.last_sample,"config_path":self.config_path,"config":config,
            "pool_credit":Value::Null,"paid_out":Value::Null,"pool_report":self.pool_report,"pool_report_error":self.pool_report_error,
            "evidence":"local_miner_api_pool_responses", "temperature_c":Value::Null,
            "power_measured":false})
    }

    pub fn configure(&mut self, value: Value) -> Result<()> {
        let incoming = value.as_object().context("JSON-Objekt erwartet")?;
        let mut merged = serde_json::to_value(&self.config)?;
        for (key, val) in incoming {
            merged[key] = val.clone();
        }
        let mut candidate: Config = serde_json::from_value(merged)?;
        // Status deliberately omits passwords; preserve them when editing a profile.
        for profile in &mut candidate.profiles {
            if profile.password.is_empty() {
                if let Some(old) = self.config.profiles.iter().find(|p| p.id == profile.id) {
                    profile.password = old.password.clone();
                }
            }
        }
        validate(&candidate)?;
        if let Some(parent) = self.config_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = self.config_path.with_extension("tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(&candidate)?)?;
        // rename on Windows cannot replace an existing destination through std::fs::rename.
        #[cfg(windows)]
        {
            std::fs::copy(&temporary, &self.config_path)?;
            std::fs::remove_file(&temporary)?;
        }
        #[cfg(not(windows))]
        std::fs::rename(&temporary, &self.config_path)?;
        self.config = candidate;
        self.pool_report = None;
        self.last_feed = 0;
        self.reason = "Konfiguration gespeichert; nächster Prüfzyklus übernimmt".into();
        Ok(())
    }

    pub async fn stop(&mut self) -> Result<()> {
        if let Some(mut child) = self.child.take() {
            if child.try_wait()?.is_none() {
                child.kill().await?;
            }
            let _ = child.wait().await;
        }
        self.active = None;
        self.active_launch_key = None;
        self.hashrate = None;
        self.current_algorithm = None;
        self.last_sample = None;
        self.state = "idle".into();
        Ok(())
    }

    /// An operator stop must take effect even if the configuration disk is unwritable.
    pub async fn disable(&mut self) -> Result<()> {
        self.config.enabled = false;
        let saved = self.configure(json!({"enabled":false}));
        self.stop().await?;
        self.reason = "CPU-Automatik vom Nutzer gestoppt".into();
        saved
    }

    async fn refresh_feeds(&mut self, now: u64) {
        if now.saturating_sub(self.last_feed) < 120 {
            return;
        }
        self.last_feed = now;
        let mut requests = tokio::task::JoinSet::new();
        for profile in &self.config.profiles {
            let Some(url) = &profile.quote_url else {
                continue;
            };
            let (id, url, client) = (profile.id.clone(), url.clone(), self.client.clone());
            requests.spawn(async move {
                let result = async {
                    client
                        .get(url)
                        .send()
                        .await?
                        .error_for_status()?
                        .json::<Quote>()
                        .await
                }
                .await;
                (id, result)
            });
        }
        while let Some(Ok((id, result))) = requests.join_next().await {
            match result {
                Ok(q) => {
                    if let Some(p) = self.config.profiles.iter_mut().find(|p| p.id == id) {
                        p.quote = Some(q);
                    }
                }
                Err(e) => self.last_error = Some(format!("Preisfeed {}: {}", id, e)),
            }
        }
    }

    async fn refresh_pool_report(&mut self, now: u64) {
        if self
            .pool_report
            .as_ref()
            .and_then(|p| p["fetched_at"].as_u64())
            .is_some_and(|last| now.saturating_sub(last) < 120)
        {
            return;
        }
        let Some(p) = self.config.profiles.iter().find(|p| {
            p.pool.ends_with(".moneroocean.stream:20128")
                || p.pool.ends_with(".moneroocean.stream:443")
                || p.pool.ends_with(".moneroocean.stream:10128")
        }) else {
            return;
        };
        if p.user.len() != 95 || !p.user.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return;
        }
        let url = format!("https://api.moneroocean.stream/miner/{}/stats", p.user);
        let result = async {
            self.client
                .get(&url)
                .send()
                .await?
                .error_for_status()?
                .json::<Value>()
                .await
        }
        .await;
        if let Err(e) = &result {
            self.pool_report_error = Some(format!("{:#}", e));
        }
        if let Ok(report) = result {
            if let (Some(due), Some(paid), Some(count)) = (
                report["amtDue"].as_f64(),
                report["amtPaid"].as_f64(),
                report["txnCount"].as_u64(),
            ) {
                if due.is_finite() && paid.is_finite() && due >= 0.0 && paid >= 0.0 {
                    self.pool_report = Some(json!({"provider":"MoneroOcean","coin":"XMR",
                        "due_xmr":due/1e12,"paid_xmr":paid/1e12,"transaction_count":count,
                        "fetched_at":now,"source_url":url,"independent_onchain_verification":false}));
                    self.pool_report_error = None;
                }
            }
        }
    }

    async fn sample(&mut self, now: u64) -> Result<()> {
        let summary: Value = self
            .client
            .get(format!(
                "http://127.0.0.1:{}/2/summary",
                self.config.api_port
            ))
            .bearer_auth(&self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if summary["id"].as_str() != Some("spreadmine-managed") {
            bail!("Fremde Miner-API");
        }
        self.hashrate = summary["hashrate"]["total"][0]
            .as_f64()
            .filter(|r| r.is_finite() && *r >= 0.0);
        let accepted = summary["results"]["shares_good"].as_u64().unwrap_or(0);
        let total = summary["results"]["shares_total"]
            .as_u64()
            .unwrap_or(accepted);
        let accepted_delta = accepted.saturating_sub(self.session_accepted);
        let rejected_delta = total
            .saturating_sub(accepted)
            .saturating_sub(self.session_rejected);
        if accepted_delta > 0 || rejected_delta > 0 {
            std::fs::create_dir_all("logs")?;
            let mut evidence = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("logs/cpu-evidence.jsonl")?;
            writeln!(
                evidence,
                "{}",
                json!({"timestamp":now,"profile":self.active,
                "source":"managed_xmrig_pool_responses","accepted_delta":accepted_delta,
                "rejected_delta":rejected_delta,"hashrate_hs":self.hashrate,
                "pool_credit_proven":false,"payout_proven":false})
            )?;
        }
        if accepted > self.session_accepted {
            self.last_progress = now;
        }
        self.accepted += accepted.saturating_sub(self.session_accepted);
        self.rejected += total
            .saturating_sub(accepted)
            .saturating_sub(self.session_rejected);
        self.session_accepted = accepted;
        self.session_rejected = total.saturating_sub(accepted);
        self.last_sample = Some(now);
        self.current_algorithm = summary["algo"].as_str().map(str::to_owned);
        self.last_error = None;
        self.state = if self.hashrate.unwrap_or(0.0) > 0.0 {
            "running"
        } else {
            "starting"
        }
        .into();
        Ok(())
    }

    async fn start_profile(&mut self, profile: &Profile, now: u64) -> Result<()> {
        // Do not steal another miner's telemetry/control port.
        let port_check = tokio::net::TcpListener::bind(("127.0.0.1", self.config.api_port))
            .await
            .context("Miner-API-Port bereits belegt")?;
        drop(port_check);
        let mut pool = json!({"url":profile.pool,"user":profile.user,
            "pass":if profile.password.is_empty(){"x"}else{&profile.password},
            "tls":profile.tls,"keepalive":true,"enabled":true});
        if !profile.algorithm.is_empty() {
            pool["algo"] = json!(profile.algorithm);
        }
        let mut config = json!({"api":{"id":"spreadmine-managed","worker-id":"spreadmine-cpu"},
            "http":{"enabled":true,"host":"127.0.0.1","port":self.config.api_port,
                "access-token":self.token,"restricted":true},
            "autosave":true,"background":false,"donate-level":1,
            "cpu":{"enabled":true,"huge-pages":true,"yield":true,"priority":0,
                "max-threads-hint":self.config.max_cpu_percent},
            "randomx":{"mode":"auto","rdmsr":false,"wrmsr":false},
            "opencl":false,"cuda":false,"pause-on-battery":true,
            "pools":[pool],"retries":3,"retry-pause":5,"print-time":30,
            "log-file":"logs/cpu-miner.log","algo-perf":Value::Null});
        std::fs::create_dir_all("logs")?;
        let runtime_path = std::env::current_dir()?.join("logs/xmrig-runtime.json");
        let calibration_path = runtime_path.with_file_name("xmrig-calibration.meta.json");
        // Keep fork calibration across restarts when the resource budget is unchanged.
        if let (Ok(bytes), Ok(metadata)) = (
            std::fs::read(&runtime_path),
            std::fs::read(&calibration_path),
        ) {
            if let (Ok(old), Ok(metadata)) = (
                serde_json::from_slice::<Value>(&bytes),
                serde_json::from_slice::<Value>(&metadata),
            ) {
                if let Some(performance) = cached_calibration(&self.config, &old, &metadata) {
                    config["algo-perf"] = performance;
                }
            }
        }
        std::fs::write(&runtime_path, serde_json::to_vec_pretty(&config)?)?;
        std::fs::write(
            &calibration_path,
            serde_json::to_vec_pretty(&calibration_metadata(&self.config))?,
        )?;
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("logs/cpu-supervisor.log")?;
        let mut cmd = Command::new(&self.config.miner_path);
        cmd.arg("--config")
            .arg(runtime_path)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log));
        #[cfg(windows)]
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW; no elevated privileges.
        let child = cmd
            .kill_on_drop(true)
            .spawn()
            .context("XMRig konnte nicht starten; Installationspfad prüfen")?;
        self.child = Some(child);
        self.active = Some(profile.id.clone());
        self.started = now;
        self.active_launch_key = Some(self.launch_key(profile));
        self.last_progress = now;
        self.last_sample = None;
        self.session_accepted = 0;
        self.session_rejected = 0;
        self.hashrate = None;
        self.state = "starting".into();
        self.last_error = None;
        self.reason = if profile.pool_managed {
            "Pool steuert Coin/Algorithmus; lokal keine Gewinn-Garantie".into()
        } else if net_per_day(profile, &self.config, now).is_some() {
            "Profil mit höchstem frischem geschätztem Nettoertrag".into()
        } else {
            "Expliziter Betrieb ohne belastbare Ertragsbewertung".into()
        };
        Ok(())
    }

    pub async fn tick(&mut self) -> Result<()> {
        let now = now_secs();
        if !self.config.enabled {
            self.stop().await?;
            self.reason = "CPU-Automatik pausiert".into();
            return Ok(());
        }
        if let Some(child) = self.child.as_mut() {
            if let Some(exit) = child.try_wait()? {
                if let Some(id) = self.active.take() {
                    self.failures.insert(id, now + 120);
                }
                self.child = None;
                self.hashrate = None;
                self.last_sample = None;
                self.last_error = Some(format!("Miner beendet: {}", exit));
            } else {
                if let Err(e) = self.sample(now).await {
                    self.hashrate = None;
                    if self.last_sample.is_none() && now.saturating_sub(self.started) < 900 {
                        self.state = "starting".into();
                        self.reason =
                            "Miner initialisiert und kalibriert Algorithmen; API noch nicht bereit"
                                .into();
                    } else {
                        self.state = "waiting".into();
                        self.last_error = Some(format!("Telemetrie: {}", e));
                    }
                }
                // Boot-time benchmarks may take minutes; then fail over if no confirmed work.
                let no_work_limit = if self.last_sample.is_none() {
                    1800
                } else {
                    900
                };
                if now.saturating_sub(self.last_progress) > no_work_limit {
                    if let Some(id) = self.active.clone() {
                        self.failures.insert(id, now + 300);
                    }
                    self.stop().await?;
                    self.last_error = Some(
                        "Keine bestätigte Arbeit innerhalb der Start-/Share-Frist; Route abgekühlt"
                            .into(),
                    );
                }
            }
        }
        self.refresh_feeds(now).await;
        if self.last_feed == now {
            self.refresh_pool_report(now).await;
        }
        let blocked: HashSet<_> = self
            .failures
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(id, _)| id.clone())
            .collect();
        let selected = choose_profile(
            &self.config,
            self.active.as_deref(),
            self.started,
            now,
            &blocked,
        )
        .cloned();
        let Some(profile) = selected else {
            self.stop().await?;
            self.state = "waiting".into();
            self.reason =
                "Kein freigegebenes, frisches rentables Profil oder alle Routen in Abkühlzeit"
                    .into();
            return Ok(());
        };
        if self.active.as_deref() == Some(&profile.id)
            && self.active_launch_key.as_ref() == Some(&self.launch_key(&profile))
        {
            return Ok(());
        }
        self.stop().await?;
        match self.start_profile(&profile, now).await {
            Ok(()) => Ok(()),
            Err(e) => {
                self.failures.insert(profile.id, now + 120);
                self.state = "error".into();
                self.last_error = Some(e.to_string());
                Err(e)
            }
        }
    }

    fn launch_key(&self, profile: &Profile) -> String {
        json!([
            self.config.miner_path,
            self.config.max_cpu_percent,
            self.config.api_port,
            profile.id,
            profile.pool,
            profile.user,
            profile.password,
            profile.algorithm,
            profile.tls,
            profile.pool_managed
        ])
        .to_string()
    }
}

fn validate(config: &Config) -> Result<()> {
    if config.max_cpu_percent == 0 || config.max_cpu_percent > 85 {
        bail!("CPU-Limit muss 1–85 % sein");
    }
    if !config.electricity_eur_kwh.is_finite()
        || config.electricity_eur_kwh < 0.0
        || !config.switch_gain_percent.is_finite()
        || config.switch_gain_percent < 0.0
        || config.min_run_secs < 60
        || config.quote_max_age_secs == 0
        || config.api_port == 0
    {
        bail!("Ungültige Wirtschaftlichkeits-/Zeit-/Portparameter");
    }
    if config.profiles.len() > 16 {
        bail!("Maximal 16 Profile");
    }
    let mut ids = HashSet::new();
    for p in &config.profiles {
        if p.id.is_empty() || !ids.insert(&p.id) {
            bail!("Profil-ID fehlt oder ist doppelt");
        }
        if p.user.len() < 16 || p.user.contains("://") || p.user.chars().any(char::is_whitespace) {
            bail!(
                "Profil {} braucht eine öffentliche Wallet-/Poolkennung, keine URL",
                p.id
            );
        }
        if p.pool.contains("://")
            || p.pool.chars().any(char::is_whitespace)
            || p.pool
                .rsplit_once(':')
                .is_none_or(|(h, p)| h.is_empty() || p.parse::<u16>().unwrap_or(0) == 0)
        {
            bail!("Pool als host:port angeben");
        }
        if p.algorithm.is_empty() && !p.pool_managed {
            bail!("Algorithmus fehlt");
        }
        if !p.algorithm.is_empty()
            && ![
                "rx/0",
                "rx/wow",
                "rx/arq",
                "rx/keva",
                "gr",
                "cn-heavy/xhv",
                "cn/r",
                "cn/2",
                "argon2/chukwav2",
            ]
            .contains(&p.algorithm.as_str())
        {
            bail!("Nicht freigegebener CPU-Algorithmus: {}", p.algorithm);
        }
        if !p.fee_percent.is_finite()
            || !(0.0..100.0).contains(&p.fee_percent)
            || !p.hashrate_hs.is_finite()
            || p.hashrate_hs < 0.0
            || !p.power_watts.is_finite()
            || p.power_watts < 0.0
        {
            bail!("Ungültige Profil-Kosten/Leistung");
        }
        if let Some(url) = &p.quote_url {
            let parsed = reqwest::Url::parse(url)?;
            if parsed.scheme() != "https" {
                bail!("Preisfeeds benötigen HTTPS");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn operator_stop_disables_even_when_persistence_fails() {
        let root = std::env::temp_dir().join(format!("spreadmine-stop-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&root).unwrap();
        let mut manager = AutonomyManager::load(root.join("blocked/config.json"));
        manager.config.enabled = true;
        std::fs::write(root.join("blocked"), "not a directory").unwrap();
        assert!(manager.disable().await.is_err());
        assert!(!manager.status()["enabled"].as_bool().unwrap());
        manager.tick().await.unwrap();
        assert!(manager.child.is_none());
        std::fs::remove_file(root.join("blocked")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn calibration_survives_xmrig_normalization_only_for_matching_launch_inputs() {
        let config = Config::default();
        let normalized = json!({
            "cpu": {"enabled": true, "rx": [0, 2, 4]},
            "algo-perf": {"rx/0": 1200.0, "cn/r": 250.0}
        });
        let metadata = calibration_metadata(&config);
        assert_eq!(
            cached_calibration(&config, &normalized, &metadata),
            Some(normalized["algo-perf"].clone())
        );
        let mut changed = config.clone();
        changed.max_cpu_percent = 75;
        assert!(cached_calibration(&changed, &normalized, &metadata).is_none());
        changed = config.clone();
        changed.miner_path = "tools/another-miner.exe".into();
        assert!(cached_calibration(&changed, &normalized, &metadata).is_none());
        assert!(cached_calibration(&config, &normalized, &Value::Null).is_none());
        assert!(cached_calibration(&config, &json!({}), &metadata).is_none());
    }

    fn profile(id: &str, eur: f64) -> Profile {
        Profile {
            id: id.into(),
            coin: "XMR".into(),
            algorithm: "rx/0".into(),
            pool: "pool.example:443".into(),
            user: "4validPublicWalletPlaceholder".into(),
            hashrate_hs: 1000.0,
            power_watts: 20.0,
            fee_percent: 2.0,
            quote: Some(Quote {
                eur_per_khs_day: eur,
                timestamp: 1000,
            }),
            ..Default::default()
        }
    }
    #[test]
    fn economics_subtracts_fees_and_power() {
        let c = Config {
            electricity_eur_kwh: 0.5,
            ..Default::default()
        };
        assert!((net_per_day(&profile("x", 1.0), &c, 1000).unwrap() - 0.74).abs() < 1e-9);
    }
    #[test]
    fn stale_and_future_quotes_never_choose_mining() {
        let c = Config {
            profiles: vec![profile("x", 1.0)],
            ..Default::default()
        };
        assert!(choose_profile(&c, None, 0, 2000, &HashSet::new()).is_none());
        assert!(choose_profile(&c, None, 0, 900, &HashSet::new()).is_none());
    }
    #[test]
    fn cooldown_hysteresis_and_minimum_runtime() {
        let mut c = Config {
            profiles: vec![profile("a", 1.0), profile("b", 1.05)],
            ..Default::default()
        };
        assert_eq!(
            choose_profile(&c, Some("a"), 0, 1000, &HashSet::new())
                .unwrap()
                .id,
            "a"
        );
        c.profiles[1].quote.as_mut().unwrap().eur_per_khs_day = 2.0;
        assert_eq!(
            choose_profile(&c, Some("a"), 500, 1000, &HashSet::new())
                .unwrap()
                .id,
            "a"
        );
        assert_eq!(
            choose_profile(&c, Some("a"), 0, 1000, &HashSet::new())
                .unwrap()
                .id,
            "b"
        );
        assert_eq!(
            choose_profile(&c, Some("a"), 0, 1000, &HashSet::from(["b".into()]))
                .unwrap()
                .id,
            "a"
        );
    }
    #[test]
    fn negative_net_stops_even_inside_minimum_runtime() {
        let c = Config {
            electricity_eur_kwh: 5.0,
            profiles: vec![profile("a", 0.01)],
            ..Default::default()
        };
        assert!(choose_profile(&c, Some("a"), 999, 1000, &HashSet::new()).is_none());
    }
    #[test]
    fn unpriced_requires_opt_in_and_keeps_active_route() {
        let mut p = profile("a", 1.0);
        p.quote = None;
        let mut c = Config {
            profiles: vec![p.clone()],
            ..Default::default()
        };
        assert!(choose_profile(&c, None, 0, 1000, &HashSet::new()).is_none());
        c.allow_unpriced = true;
        p.id = "b".into();
        c.profiles.push(p);
        assert_eq!(
            choose_profile(&c, Some("b"), 0, 1000, &HashSet::new())
                .unwrap()
                .id,
            "b"
        );
    }
    #[test]
    fn rejects_url_wallet_duplicate_ids_and_invalid_numbers() {
        let mut c = Config {
            profiles: vec![profile("a", 1.0)],
            ..Default::default()
        };
        assert!(validate(&c).is_ok());
        c.profiles[0].user = "http://127.0.0.1:8080".into();
        assert!(validate(&c).is_err());
        c.profiles[0] = profile("a", 1.0);
        c.profiles.push(profile("a", 1.0));
        assert!(validate(&c).is_err());
        c.profiles.pop();
        c.profiles[0].power_watts = f64::NAN;
        assert!(validate(&c).is_err());
    }
    #[test]
    fn configuration_persists_and_redacts_passwords() {
        let root =
            std::env::temp_dir().join(format!("spreadmine-autonomy-{}", rand::random::<u64>()));
        let mut manager = AutonomyManager::load(root.join("config.json"));
        let mut p = profile("a", 1.0);
        p.password = "private-test-password".into();
        manager
            .configure(json!({"profiles":[p],"electricity_eur_kwh":0.0}))
            .unwrap();
        assert!(!manager
            .status()
            .to_string()
            .contains("private-test-password"));
        assert_eq!(
            AutonomyManager::load(root.join("config.json"))
                .config
                .profiles
                .len(),
            1
        );
        std::fs::remove_file(root.join("config.json")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
