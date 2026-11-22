//! Thermal Management
//!
//! Monitors CPU temperature and adjusts mining intensity to prevent thermal throttling.
//! Implements adaptive workload scaling with hysteresis and a PID-style controller.

use core::fmt;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum ThermalError {
    #[error("Temperature sensor not available")]
    SensorUnavailable,
    #[error("Failed to read temperature: {0}")]
    ReadFailed(String),
    #[error("Thermal limit exceeded: {0}°C > {1}°C")]
    LimitExceeded(f32, f32),
    #[error("Invalid temperature reading: {0}")]
    InvalidReading(String),
}

/// Thermal zone representing a CPU package or core group
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThermalZone {
    /// Zone identifier
    pub zone_id: u32,
    /// Current temperature in Celsius
    pub current_temp: f32,
    /// Maximum temperature recorded
    pub max_temp: f32,
    /// Temperature at which throttling begins
    pub throttle_temp: f32,
    /// Critical temperature (emergency stop)
    pub critical_temp: f32,
    /// Whether throttling is active
    pub is_throttling: bool,
}

impl fmt::Display for ThermalZone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ThermalZone(id={}, temp={:.1}°C, max={:.1}°C, throttle={:.1}°C, critical={:.1}°C, throttling={})",
            self.zone_id,
            self.current_temp,
            self.max_temp,
            self.throttle_temp,
            self.critical_temp,
            self.is_throttling
        )
    }
}

/// Thermal management configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThermalConfig {
    /// Target temperature (ideal operating temp)
    pub target_temp: f32,
    /// Throttle start temperature
    pub throttle_temp: f32,
    /// Critical temperature (emergency stop)
    pub critical_temp: f32,
    /// Hysteresis to prevent oscillation
    pub hysteresis: f32,
    /// Sample interval
    pub sample_interval: Duration,
    /// Minimum workload factor (0.0 - 1.0)
    pub min_workload: f32,
    /// Maximum workload factor (0.0 - 1.0)
    pub max_workload: f32,
}

impl Default for ThermalConfig {
    fn default() -> Self {
        ThermalConfig {
            target_temp: 70.0,
            throttle_temp: 80.0,
            critical_temp: 95.0,
            hysteresis: 3.0,
            sample_interval: Duration::from_secs(1),
            min_workload: 0.1,
            max_workload: 1.0,
        }
    }
}

/// Thermal manager state
#[derive(Debug)]
pub struct ThermalManager {
    /// Thermal zones
    pub zones: Vec<ThermalZone>,
    /// Configuration
    pub config: ThermalConfig,
    /// Current workload factor (0.0 - 1.0)
    pub workload_factor: f32,
    /// Whether thermal monitoring is active
    pub monitoring: bool,
    /// Last temperature read time
    pub last_read: Option<Instant>,
    /// Total temperature samples
    pub sample_count: AtomicU64,
    /// Emergency stop flag
    pub emergency_stop: AtomicBool,
}

impl ThermalManager {
    /// Create a new thermal manager with default config
    pub fn new(zone_count: usize) -> Self {
        let config = ThermalConfig::default();
        let zones = (0..zone_count as u32)
            .map(|i| ThermalZone {
                zone_id: i,
                current_temp: 0.0,
                max_temp: 0.0,
                throttle_temp: config.throttle_temp,
                critical_temp: config.critical_temp,
                is_throttling: false,
            })
            .collect();

        ThermalManager {
            zones,
            config,
            workload_factor: 1.0,
            monitoring: false,
            last_read: None,
            sample_count: AtomicU64::new(0),
            emergency_stop: AtomicBool::new(false),
        }
    }

    /// Create thermal manager with custom config
    pub fn with_config(zone_count: usize, config: ThermalConfig) -> Self {
        let mut manager = ThermalManager {
            zones: (0..zone_count as u32)
                .map(|i| ThermalZone {
                    zone_id: i,
                    current_temp: 0.0,
                    max_temp: 0.0,
                    throttle_temp: config.throttle_temp,
                    critical_temp: config.critical_temp,
                    is_throttling: false,
                })
                .collect(),
            config,
            workload_factor: 1.0,
            monitoring: false,
            last_read: None,
            sample_count: AtomicU64::new(0),
            emergency_stop: AtomicBool::new(false),
        };
        manager.config = manager.config.clone();
        manager
    }

    /// Update temperature for a specific zone and recompute the workload factor.
    pub fn update_temperature(&mut self, zone_id: u32, temp: f32) -> Result<(), ThermalError> {
        if !(-50.0..=200.0).contains(&temp) {
            return Err(ThermalError::InvalidReading(format!(
                "Temperature {temp}°C out of range"
            )));
        }

        // Copy the config so the zone borrow stays independent of `self`.
        let config = self.config.clone();

        let zone = self
            .zones
            .iter_mut()
            .find(|z| z.zone_id == zone_id)
            .ok_or(ThermalError::SensorUnavailable)?;

        zone.current_temp = temp;
        zone.max_temp = zone.max_temp.max(temp);

        // Throttle transitions use hysteresis against the previous state.
        let (new_factor, critical_hit) = Self::evaluate_zone(zone, &config);
        self.workload_factor = new_factor;

        self.last_read = Some(Instant::now());
        self.sample_count.fetch_add(1, Ordering::Relaxed);

        if critical_hit {
            self.emergency_stop.store(true, Ordering::Relaxed);
        }

        Ok(())
    }

    /// Evaluate a zone against the thermal thresholds and return
    /// (workload factor, emergency stop requested).
    fn evaluate_zone(zone: &mut ThermalZone, config: &ThermalConfig) -> (f32, bool) {
        if zone.current_temp >= config.critical_temp {
            zone.is_throttling = true;
            return (config.min_workload, true);
        }

        if zone.current_temp >= config.throttle_temp {
            zone.is_throttling = true;
            // Linear ramp between throttle and critical temperature.
            let over_temp = zone.current_temp - config.throttle_temp;
            let range = (config.critical_temp - config.throttle_temp).max(f32::EPSILON);
            let reduction = (over_temp / range) * (config.max_workload - config.min_workload);
            return (
                (config.max_workload - reduction).max(config.min_workload),
                false,
            );
        }

        // Recover only once the temperature dropped below throttle - hysteresis.
        if zone.is_throttling && zone.current_temp <= config.throttle_temp - config.hysteresis {
            zone.is_throttling = false;
        }

        if zone.is_throttling {
            (config.min_workload, false)
        } else {
            (config.max_workload, false)
        }
    }

    /// Read temperatures from the system (platform-specific implementation).
    pub fn read_temperatures(&mut self) -> Result<(), ThermalError> {
        #[cfg(target_os = "linux")]
        {
            self.read_linux_temperatures()?;
        }
        #[cfg(not(target_os = "linux"))]
        {
            // Windows and other platforms: sensors require elevated APIs
            // (WMI / OpenHardwareMonitor / IOCTL), which are not wired up yet.
            // Fall back to a deterministic synthetic model so the control loop
            // stays testable without hardware access.
            self.simulate_temperatures();
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn read_linux_temperatures(&mut self) -> Result<(), ThermalError> {
        use std::fs;
        use std::path::Path;

        // Collect first: reading needs `&self`-style access without holding
        // the `zones` borrow across the `update_temperature` calls.
        let mut readings = Vec::new();
        for zone in &self.zones {
            let path = format!("/sys/class/hwmon/hwmon{}/temp1_input", zone.zone_id);
            if Path::new(&path).exists() {
                let content = fs::read_to_string(&path)
                    .map_err(|e| ThermalError::ReadFailed(e.to_string()))?;
                let millidegrees = content
                    .trim()
                    .parse::<i32>()
                    .map_err(|e| ThermalError::ReadFailed(e.to_string()))?;
                readings.push((zone.zone_id, millidegrees as f32 / 1000.0));
            }
        }

        if readings.is_empty() {
            return Err(ThermalError::SensorUnavailable);
        }

        for (zone_id, temp) in readings {
            self.update_temperature(zone_id, temp)?;
        }
        Ok(())
    }

    /// Synthetic temperature model (no hardware access).
    ///
    /// Uses a deterministic oscillation per zone so results are reproducible
    /// across runs.
    fn simulate_temperatures(&mut self) {
        let sample = self.sample_count.load(Ordering::Relaxed) as f32;
        let updates: Vec<(u32, f32)> = self
            .zones
            .iter()
            .map(|zone| {
                let base = 45.0 + zone.zone_id as f32 * 5.0;
                let phase = sample + zone.zone_id as f32;
                let temp = (base + 3.0 * libm_sin(phase)).clamp(30.0, 90.0);
                (zone.zone_id, temp)
            })
            .collect();

        for (zone_id, temp) in updates {
            let _ = self.update_temperature(zone_id, temp);
        }
    }

    /// Current workload factor (0.0 - 1.0)
    pub fn workload_factor(&self) -> f32 {
        self.workload_factor
    }

    /// Whether the emergency stop was triggered by a critical temperature.
    pub fn is_emergency_stop(&self) -> bool {
        self.emergency_stop.load(Ordering::Relaxed)
    }

    /// Clear the emergency stop latch.
    pub fn reset_emergency_stop(&self) {
        self.emergency_stop.store(false, Ordering::Relaxed);
    }

    /// Start thermal monitoring
    pub fn start_monitoring(&mut self) {
        self.monitoring = true;
    }

    /// Stop thermal monitoring
    pub fn stop_monitoring(&mut self) {
        self.monitoring = false;
    }

    /// Highest temperature across all zones
    pub fn max_temperature(&self) -> f32 {
        self.zones
            .iter()
            .map(|z| z.current_temp)
            .fold(f32::MIN, f32::max)
    }

    /// Average temperature across all zones
    pub fn avg_temperature(&self) -> f32 {
        if self.zones.is_empty() {
            return 0.0;
        }
        self.zones.iter().map(|z| z.current_temp).sum::<f32>() / self.zones.len() as f32
    }

    /// Hottest zone, if any
    pub fn hottest_zone(&self) -> Option<&ThermalZone> {
        self.zones
            .iter()
            .max_by(|a, b| a.current_temp.total_cmp(&b.current_temp))
    }

    /// Apply the current workload factor to a mining controller.
    pub fn apply_workload<F>(&self, mut apply_fn: F)
    where
        F: FnMut(f32),
    {
        apply_fn(self.workload_factor);
    }
}

impl fmt::Display for ThermalManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ThermalManager(zones={}, workload={:.2}, emergency={}, avg_temp={:.1}°C)",
            self.zones.len(),
            self.workload_factor,
            self.is_emergency_stop(),
            self.avg_temperature()
        )
    }
}

#[inline]
fn libm_sin(x: f32) -> f32 {
    // Taylor series approximation is unnecessary: f32::sin is provided by std.
    x.sin()
}

/// Adaptive thermal controller using a PID-like algorithm
pub struct ThermalController {
    config: ThermalConfig,
    integral: f32,
    last_error: f32,
    last_time: Option<Instant>,
}

impl ThermalController {
    /// Create new thermal controller
    pub fn new(config: ThermalConfig) -> Self {
        ThermalController {
            config,
            integral: 0.0,
            last_error: 0.0,
            last_time: None,
        }
    }

    /// Calculate the workload factor for the current temperature.
    pub fn update(&mut self, current_temp: f32) -> f32 {
        let now = Instant::now();
        let dt = self
            .last_time
            .map(|t| now.duration_since(t).as_secs_f32())
            .unwrap_or(1.0)
            .max(f32::EPSILON);
        self.last_time = Some(now);

        let error = self.config.target_temp - current_temp;

        // Proportional term
        let kp = 0.02;
        let proportional = kp * error;

        // Integral term (with anti-windup clamp)
        let ki = 0.001;
        self.integral = (self.integral + error * dt).clamp(-50.0, 50.0);
        let integral = ki * self.integral;

        // Derivative term
        let kd = 0.05;
        let derivative = kd * (error - self.last_error) / dt;
        self.last_error = error;

        let output = proportional + integral + derivative;

        // Convert to workload factor (0.0 - 1.0)
        (1.0 + output).clamp(self.config.min_workload, self.config.max_workload)
    }

    /// Reset controller state
    pub fn reset(&mut self) {
        self.integral = 0.0;
        self.last_error = 0.0;
        self.last_time = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thermal_manager_creation() {
        let manager = ThermalManager::new(4);
        assert_eq!(manager.zones.len(), 4);
        assert_eq!(manager.workload_factor, 1.0);
        assert!(!manager.is_emergency_stop());
    }

    #[test]
    fn test_thermal_config_default() {
        let config = ThermalConfig::default();
        assert_eq!(config.target_temp, 70.0);
        assert_eq!(config.throttle_temp, 80.0);
        assert_eq!(config.critical_temp, 95.0);
    }

    #[test]
    fn test_update_temperature() {
        let mut manager = ThermalManager::new(1);
        manager.update_temperature(0, 65.0).unwrap();
        assert_eq!(manager.zones[0].current_temp, 65.0);
        assert_eq!(manager.zones[0].max_temp, 65.0);
        assert!(!manager.zones[0].is_throttling);
        assert_eq!(manager.workload_factor, 1.0);
    }

    #[test]
    fn test_throttle_activation() {
        let mut manager = ThermalManager::new(1);
        manager.update_temperature(0, 85.0).unwrap();
        assert!(manager.zones[0].is_throttling);
        assert!(manager.workload_factor < 1.0);
        assert!(!manager.is_emergency_stop());
    }

    #[test]
    fn test_hysteresis_recovery() {
        let mut manager = ThermalManager::new(1);
        manager.update_temperature(0, 85.0).unwrap();
        assert!(manager.zones[0].is_throttling);

        // Between throttle-hysteresis and throttle: still throttling.
        manager.update_temperature(0, 78.0).unwrap();
        assert!(manager.zones[0].is_throttling);

        // Below throttle - hysteresis: recovered.
        manager.update_temperature(0, 74.0).unwrap();
        assert!(!manager.zones[0].is_throttling);
        assert_eq!(manager.workload_factor, 1.0);
    }

    #[test]
    fn test_critical_temp_emergency_stop() {
        let mut manager = ThermalManager::new(1);
        manager.update_temperature(0, 100.0).unwrap();
        assert!(manager.is_emergency_stop());
        assert_eq!(manager.workload_factor, manager.config.min_workload);

        manager.reset_emergency_stop();
        assert!(!manager.is_emergency_stop());
    }

    #[test]
    fn test_unknown_zone() {
        let mut manager = ThermalManager::new(1);
        assert!(manager.update_temperature(7, 60.0).is_err());
    }

    #[test]
    fn test_invalid_temperature() {
        let mut manager = ThermalManager::new(1);
        assert!(manager.update_temperature(0, 300.0).is_err());
    }

    #[test]
    fn test_thermal_controller() {
        let config = ThermalConfig::default();
        let mut controller = ThermalController::new(config.clone());

        // At target temperature: nominal workload.
        let workload = controller.update(70.0);
        assert!((workload - 1.0).abs() < 0.05);

        // Below target: workload saturates at max.
        let workload = controller.update(50.0);
        assert!((workload - config.max_workload).abs() < f32::EPSILON);

        // Above target: workload drops.
        controller.reset();
        let workload = controller.update(85.0);
        assert!(workload < 1.0);
        assert!(workload >= config.min_workload);
    }

    #[test]
    fn test_avg_temperature() {
        let mut manager = ThermalManager::new(3);
        manager.update_temperature(0, 60.0).unwrap();
        manager.update_temperature(1, 70.0).unwrap();
        manager.update_temperature(2, 80.0).unwrap();
        assert!((manager.avg_temperature() - 70.0).abs() < 0.1);
    }

    #[test]
    fn test_hottest_zone() {
        let mut manager = ThermalManager::new(2);
        manager.update_temperature(0, 55.0).unwrap();
        manager.update_temperature(1, 75.0).unwrap();
        assert_eq!(manager.hottest_zone().unwrap().zone_id, 1);
        assert_eq!(manager.max_temperature(), 75.0);
    }
}
