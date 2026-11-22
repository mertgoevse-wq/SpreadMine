//! ESP32-C3 NerdMiner V2 Provisioner and SPIFFS Config Patcher.
//!
//! Patches `/config.json` directly inside SPIFFS sector 0 (`0x310000..0x311000`)
//! without disturbing WiFi credentials stored in NVS (`0x9000`), or patches a full
//! 4MB NerdMiner V2 image for complete device recovery and provisioning.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// Size of one SPIFFS sector in bytes.
pub const SPIFFS_SECTOR_SIZE: usize = 4096;
/// Offset within SPIFFS sector 0 storing the 32-bit little-endian `/config.json` length.
pub const SPIFFS_SIZE_OFFSET: usize = 0x208;
/// Start offset within SPIFFS sector 0 storing raw `/config.json` bytes.
pub const SPIFFS_DATA_OFFSET: usize = 0x305;
/// End offset (exclusive) of the SPIFFS data page within sector 0 (`0x305..0x400`).
pub const SPIFFS_PAGE_END: usize = 0x400;
/// Maximum safe JSON byte length (`0x400 - 0x305 = 251` bytes max; capped at 240 for margin).
pub const MAX_CONFIG_JSON_LEN: usize = 240;
/// Flash byte offset of SPIFFS sector 0 in the 4MB ESP32-C3 image.
pub const SPIFFS_FLASH_OFFSET: usize = 0x310000;
/// Baud rate used for ESP32-C3 flashing via esptool.
pub const DEFAULT_FLASH_BAUD: &str = "460800";

const SPIFFS_TEMPLATE_4K: &[u8] = include_bytes!("../../../../firmware/spiffs_template_4k.bin");
const PYTHON_CANDIDATES: &[&str] = &["python", "py", "python3"];

/// Configuration fields persisted to NerdMiner V2's SPIFFS `/config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NerdMinerConfig {
    pub pool_host: String,
    pub pool_port: u16,
    pub pool_password: String,
    pub btc_address: String,
    pub gmt_zone: i32,
    pub save_stats_to_nvs: bool,
}

impl Default for NerdMinerConfig {
    fn default() -> Self {
        Self {
            pool_host: "pool.nerdminer.io".to_string(),
            pool_port: 3333,
            pool_password: "x".to_string(),
            btc_address: "1PU8iDBeUtcd88M7gMuKyyXRF4Y28whd69".to_string(),
            gmt_zone: 1,
            save_stats_to_nvs: true,
        }
    }
}

#[derive(Serialize)]
#[allow(non_snake_case)]
struct SpiffsConfigJson<'a> {
    poolString: &'a str,
    portNumber: u16,
    poolPassword: &'a str,
    btcString: &'a str,
    gmtZone: i32,
    saveStatsToNVS: bool,
    invertColors: bool,
    Brightness: u8,
}

impl NerdMinerConfig {
    /// Serializes this configuration into the compact JSON format expected by NerdMiner V2.
    pub fn to_spiffs_json(&self) -> Result<String> {
        let payload = SpiffsConfigJson {
            poolString: &self.pool_host,
            portNumber: self.pool_port,
            poolPassword: &self.pool_password,
            btcString: &self.btc_address,
            gmtZone: self.gmt_zone,
            saveStatsToNVS: self.save_stats_to_nvs,
            invertColors: false,
            Brightness: 250,
        };
        serde_json::to_string(&payload).context("Failed to serialize NerdMiner SPIFFS JSON")
    }
}

/// Returns the embedded 4KB SPIFFS sector 0 template (`firmware/spiffs_template_4k.bin`).
pub fn embed_spiffs_template() -> &'static [u8] {
    SPIFFS_TEMPLATE_4K
}

/// Builds a patched 4,096-byte SPIFFS sector containing the supplied `NerdMinerConfig`.
///
/// Updates the little-endian file length at `0x208..0x20c`, fills `0x305..0x400` with `0xFF`,
/// and writes the serialized `/config.json` bytes starting at `0x305`.
pub fn build_spiffs_sector(config: &NerdMinerConfig, template_4k: &[u8]) -> Result<Vec<u8>> {
    if template_4k.len() != SPIFFS_SECTOR_SIZE {
        bail!(
            "Invalid SPIFFS template size: expected {} bytes, got {}",
            SPIFFS_SECTOR_SIZE,
            template_4k.len()
        );
    }

    let json = config.to_spiffs_json()?;
    let json_bytes = json.as_bytes();
    if json_bytes.len() > MAX_CONFIG_JSON_LEN {
        bail!(
            "Serialized NerdMiner config JSON exceeds {} bytes (got {} bytes): {}",
            MAX_CONFIG_JSON_LEN,
            json_bytes.len(),
            json
        );
    }

    let mut sector = template_4k.to_vec();
    let len_bytes = (json_bytes.len() as u32).to_le_bytes();
    sector[SPIFFS_SIZE_OFFSET..SPIFFS_SIZE_OFFSET + 4].copy_from_slice(&len_bytes);
    sector[SPIFFS_DATA_OFFSET..SPIFFS_PAGE_END].fill(0xFF);
    sector[SPIFFS_DATA_OFFSET..SPIFFS_DATA_OFFSET + json_bytes.len()].copy_from_slice(json_bytes);

    Ok(sector)
}

/// Reads a full 4MB NerdMiner V2 firmware image and patches SPIFFS sector 0 (`0x310000..0x311000`).
pub fn build_full_firmware(config: &NerdMinerConfig, full_fw_path: &Path) -> Result<Vec<u8>> {
    let mut firmware = std::fs::read(full_fw_path).with_context(|| {
        format!(
            "Failed to read full NerdMiner firmware from {}",
            full_fw_path.display()
        )
    })?;

    let min_required = SPIFFS_FLASH_OFFSET + SPIFFS_SECTOR_SIZE;
    if firmware.len() < min_required {
        bail!(
            "Full firmware image {} is too small ({} bytes); expected at least {} bytes",
            full_fw_path.display(),
            firmware.len(),
            min_required
        );
    }

    let sector = build_spiffs_sector(config, embed_spiffs_template())?;
    firmware[SPIFFS_FLASH_OFFSET..min_required].copy_from_slice(&sector);

    Ok(firmware)
}

/// Flashes only the 4KB SPIFFS configuration sector at `0x310000` to update pool and wallet
/// settings without erasing WiFi credentials stored in NVS (`0x9000`).
pub async fn flash_spiffs_config(port_name: &str, config: &NerdMinerConfig) -> Result<String> {
    let sector = build_spiffs_sector(config, embed_spiffs_template())?;
    flash_image_to_port(port_name, "0x310000", "spreadmine_spiffs", sector, false).await
}

/// Erases the entire ESP32-C3 flash chip (`--erase-all`) and flashes the full 4MB NerdMiner V2
/// firmware image (with `0x310000..0x311000` patched) at `0x0`.
pub async fn flash_full_nerdminer(
    port_name: &str,
    config: &NerdMinerConfig,
    full_fw_path: &Path,
) -> Result<String> {
    let fw_path = full_fw_path.to_path_buf();
    let cfg = config.clone();
    let firmware = tokio::task::spawn_blocking(move || build_full_firmware(&cfg, &fw_path))
        .await
        .context("Firmware image preparation task panicked")??;

    flash_image_to_port(port_name, "0x0", "spreadmine_full", firmware, true).await
}

async fn flash_image_to_port(
    port_name: &str,
    flash_offset: &str,
    temp_prefix: &str,
    payload: Vec<u8>,
    erase_all: bool,
) -> Result<String> {
    let port = port_name.trim().to_string();
    if port.is_empty() {
        bail!("Serial port name must not be empty");
    }

    let offset = flash_offset.to_string();
    let prefix = temp_prefix.to_string();

    tokio::task::spawn_blocking(move || {
        let temp_file = TempFileGuard::create(&prefix, &payload)?;
        let flash_log = run_esptool_write_flash(&port, &offset, &temp_file.path, erase_all)?;
        let reset_note = verify_hard_reset(&port, &flash_log);
        Ok(format!("{}\n{}", flash_log.trim_end(), reset_note))
    })
    .await
    .context("Flashing blocking task panicked")?
}

struct TempFileGuard {
    path: PathBuf,
}

impl TempFileGuard {
    fn create(prefix: &str, bytes: &[u8]) -> Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("{}_{}_{}.bin", prefix, pid, seq));
        std::fs::write(&path, bytes).with_context(|| {
            format!(
                "Failed to write temporary firmware binary at {}",
                path.display()
            )
        })?;
        Ok(Self { path })
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn run_esptool_write_flash(
    port_name: &str,
    address: &str,
    bin_path: &Path,
    erase_all: bool,
) -> Result<String> {
    let bin_str = bin_path
        .to_str()
        .ok_or_else(|| anyhow!("Temporary binary path is not valid UTF-8"))?;

    let mut args = vec![
        "-m",
        "esptool",
        "--chip",
        "esp32c3",
        "--port",
        port_name,
        "--baud",
        DEFAULT_FLASH_BAUD,
        "--after",
        "hard_reset",
        "write_flash",
    ];
    if erase_all {
        args.push("--erase-all");
    }
    args.push(address);
    args.push(bin_str);

    let mut attempt_errors = Vec::new();

    for py_cmd in PYTHON_CANDIDATES {
        info!(
            "Running `{} {}` on port {} at offset {}",
            py_cmd,
            args.join(" "),
            port_name,
            address
        );

        match Command::new(py_cmd).args(&args).output() {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout).to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).to_string();
                let combined = if stderr.trim().is_empty() {
                    stdout.clone()
                } else if stdout.trim().is_empty() {
                    stderr.clone()
                } else {
                    format!("{}\n{}", stdout.trim_end(), stderr.trim_end())
                };

                if output.status.success() {
                    return Ok(combined);
                }

                // Windows Microsoft Store alias or Python without esptool: try next launcher.
                let lower_err = stderr.to_ascii_lowercase();
                if lower_err.contains("no module named esptool")
                    || lower_err.contains("python was not found")
                {
                    attempt_errors.push(format!("{}: {}", py_cmd, combined.trim()));
                    continue;
                }

                bail!(
                    "esptool failed on {} (exit {:?}):\n{}",
                    port_name,
                    output.status.code(),
                    combined
                );
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                debug!("Python launcher '{}' not found, trying fallback", py_cmd);
                attempt_errors.push(format!("{}: not found", py_cmd));
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("Failed to spawn '{}' for esptool", py_cmd));
            }
        }
    }

    bail!(
        "Unable to invoke `python -m esptool` using candidates {:?}: {}",
        PYTHON_CANDIDATES,
        attempt_errors.join("; ")
    )
}

/// Waits briefly after `esptool` finishes for USB-Serial/JTAG re-enumeration, ensures
/// `DTR=0, RTS=0` (and triggers a short RTS reset pulse if esptool did not log a reset),
/// and verifies the serial port opens cleanly before handing back to auto-discovery.
fn verify_hard_reset(port_name: &str, esptool_output: &str) -> String {
    std::thread::sleep(Duration::from_millis(400));

    let lower = esptool_output.to_ascii_lowercase();
    let esptool_reset_logged = lower.contains("hard resetting")
        || lower.contains("hard reset")
        || lower.contains("watchdog");

    for attempt in 0..6 {
        match serialport::new(port_name, 115_200)
            .timeout(Duration::from_millis(150))
            .open()
        {
            Ok(mut port) => {
                if !esptool_reset_logged {
                    let _ = port.write_request_to_send(true);
                    let _ = port.write_data_terminal_ready(false);
                    std::thread::sleep(Duration::from_millis(100));
                }

                // Clear DTR=0, RTS=0 so ESP32-C3 runs application firmware cleanly.
                let _ = port.write_data_terminal_ready(false);
                let _ = port.write_request_to_send(false);
                std::thread::sleep(Duration::from_millis(50));

                // Briefly drain initial boot bytes if any are already arriving.
                let start = Instant::now();
                let mut buf = [0u8; 256];
                let mut bytes_seen = 0usize;
                while start.elapsed() < Duration::from_millis(150) {
                    match port.read(&mut buf) {
                        Ok(n) if n > 0 => bytes_seen += n,
                        _ => break,
                    }
                }

                return format!(
                    "[hard-reset check] Port {} ready (attempt {}, DTR=0, RTS=0, boot_bytes={})",
                    port_name,
                    attempt + 1,
                    bytes_seen
                );
            }
            Err(err) => {
                debug!(
                    "Waiting for {} after hard reset (attempt {}): {}",
                    port_name,
                    attempt + 1,
                    err
                );
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    warn!(
        "Port {} did not reopen during short hard-reset check; auto-discovery will reconnect",
        port_name
    );
    format!(
        "[hard-reset check] Port {} still re-enumerating; auto-discovery will reconnect",
        port_name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_embed_spiffs_template_size() {
        let tmpl = embed_spiffs_template();
        assert_eq!(tmpl.len(), SPIFFS_SECTOR_SIZE);
    }

    #[test]
    fn test_build_spiffs_sector_default_matches_template() {
        let cfg = NerdMinerConfig::default();
        let tmpl = embed_spiffs_template();
        let sector = build_spiffs_sector(&cfg, tmpl).expect("Default config should build");

        assert_eq!(sector.len(), SPIFFS_SECTOR_SIZE);
        assert_eq!(sector, tmpl);
    }

    #[test]
    fn test_build_spiffs_sector_layout_and_padding() {
        let cfg = NerdMinerConfig {
            pool_host: "eusolo.ckpool.org".to_string(),
            pool_port: 3333,
            pool_password: "x".to_string(),
            btc_address: "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa".to_string(),
            gmt_zone: -4,
            save_stats_to_nvs: true,
        };

        let sector =
            build_spiffs_sector(&cfg, embed_spiffs_template()).expect("Custom config should build");
        assert_eq!(sector.len(), 4096);

        let expected_json = r#"{"poolString":"eusolo.ckpool.org","portNumber":3333,"poolPassword":"x","btcString":"1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa","gmtZone":-4,"saveStatsToNVS":true,"invertColors":false,"Brightness":250}"#;
        let expected_len = expected_json.len();
        assert!(expected_len <= MAX_CONFIG_JSON_LEN);

        let stored_len = u32::from_le_bytes(
            sector[SPIFFS_SIZE_OFFSET..SPIFFS_SIZE_OFFSET + 4]
                .try_into()
                .unwrap(),
        ) as usize;
        assert_eq!(stored_len, expected_len);

        let stored_json =
            std::str::from_utf8(&sector[SPIFFS_DATA_OFFSET..SPIFFS_DATA_OFFSET + expected_len])
                .expect("JSON slice should be valid UTF-8");
        assert_eq!(stored_json, expected_json);

        // Verify remaining bytes up to 0x400 are 0xFF padded
        assert!(sector[SPIFFS_DATA_OFFSET + expected_len..SPIFFS_PAGE_END]
            .iter()
            .all(|&b| b == 0xFF));
    }

    #[test]
    fn test_build_spiffs_sector_clears_previous_payload_bytes_with_ff() {
        let mut dirty_template = embed_spiffs_template().to_vec();
        dirty_template[SPIFFS_DATA_OFFSET..SPIFFS_PAGE_END].fill(b'A');

        let cfg = NerdMinerConfig::default();
        let sector =
            build_spiffs_sector(&cfg, &dirty_template).expect("Should overwrite dirty page");
        let expected_len = cfg.to_spiffs_json().unwrap().len();

        assert!(sector[SPIFFS_DATA_OFFSET + expected_len..SPIFFS_PAGE_END]
            .iter()
            .all(|&b| b == 0xFF));
    }

    #[test]
    fn test_build_spiffs_sector_rejects_invalid_template_size() {
        let cfg = NerdMinerConfig::default();
        let err = build_spiffs_sector(&cfg, &[0xFFu8; 1024]).unwrap_err();
        assert!(err.to_string().contains("4096"));
    }

    #[test]
    fn test_build_spiffs_sector_rejects_oversized_json() {
        let cfg = NerdMinerConfig {
            pool_host: "a".repeat(180),
            ..NerdMinerConfig::default()
        };
        let err = build_spiffs_sector(&cfg, embed_spiffs_template()).unwrap_err();
        assert!(err.to_string().contains("240"));
    }

    #[test]
    fn test_build_full_firmware_patches_spiffs_sector() {
        let temp_fw = TempFileGuard::create("test_fw_src", &vec![0xAAu8; 4 * 1024 * 1024])
            .expect("Should write mock firmware");

        let cfg = NerdMinerConfig {
            pool_host: "public-pool.io".to_string(),
            pool_port: 21496,
            pool_password: "x".to_string(),
            btc_address: "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh".to_string(),
            gmt_zone: 2,
            save_stats_to_nvs: false,
        };

        let patched = build_full_firmware(&cfg, &temp_fw.path).expect("Should patch 4MB image");
        assert_eq!(patched.len(), 4 * 1024 * 1024);

        // Bytes outside 0x310000..0x311000 remain untouched
        assert!(patched[..SPIFFS_FLASH_OFFSET].iter().all(|&b| b == 0xAA));
        assert!(patched[SPIFFS_FLASH_OFFSET + SPIFFS_SECTOR_SIZE..]
            .iter()
            .all(|&b| b == 0xAA));

        // Sector at 0x310000..0x311000 matches build_spiffs_sector
        let expected_sector = build_spiffs_sector(&cfg, embed_spiffs_template()).unwrap();
        assert_eq!(
            &patched[SPIFFS_FLASH_OFFSET..SPIFFS_FLASH_OFFSET + SPIFFS_SECTOR_SIZE],
            expected_sector.as_slice()
        );
    }

    #[test]
    fn test_build_full_firmware_rejects_too_small_image() {
        let temp_fw = TempFileGuard::create("test_fw_small", &[0u8; 4096]).unwrap();
        let err = build_full_firmware(&NerdMinerConfig::default(), &temp_fw.path).unwrap_err();
        assert!(err.to_string().contains("too small"));
    }
}
