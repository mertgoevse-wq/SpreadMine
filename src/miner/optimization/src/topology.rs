//! CPU Topology Detection
//!
//! Detects CPU topology including P-cores and E-cores for Intel hybrid architecture (Alder Lake, Raptor Lake).
//! Uses raw-cpuid crate for CPUID-based detection.

use core::fmt;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum TopologyError {
    #[error("CPUID not supported on this platform")]
    CpuidNotSupported,
    #[error("Failed to detect topology: {0}")]
    DetectionFailed(String),
}

/// CPU core type classification
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreType {
    /// Performance core (P-core)
    Performance,
    /// Efficiency core (E-core)
    Efficiency,
    /// Unknown/undifferentiated core
    Unknown,
}

impl fmt::Display for CoreType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreType::Performance => write!(f, "P-core"),
            CoreType::Efficiency => write!(f, "E-core"),
            CoreType::Unknown => write!(f, "Unknown"),
        }
    }
}

/// Information about a logical CPU core
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreInfo {
    /// Logical processor ID (OS-assigned)
    pub logical_id: u32,
    /// Physical core ID
    pub core_id: u32,
    /// Package/socket ID
    pub package_id: u32,
    /// Core type (P-core or E-core)
    pub core_type: CoreType,
    /// APIC ID
    pub apic_id: u32,
    /// Whether this is the first thread on the core (for SMT/HT)
    pub is_primary_thread: bool,
}

/// CPU topology information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuTopology {
    /// All logical processors
    pub cores: Vec<CoreInfo>,
    /// Number of physical cores
    pub physical_core_count: usize,
    /// Number of logical processors
    pub logical_processor_count: usize,
    /// Number of P-cores
    pub p_core_count: usize,
    /// Number of E-cores
    pub e_core_count: usize,
    /// Number of packages/sockets
    pub package_count: usize,
    /// Whether SMT/Hyper-Threading is enabled
    pub smt_enabled: bool,
}

impl CpuTopology {
    /// Get all P-cores
    pub fn p_cores(&self) -> Vec<&CoreInfo> {
        self.cores
            .iter()
            .filter(|c| c.core_type == CoreType::Performance)
            .collect()
    }

    /// Get all E-cores
    pub fn e_cores(&self) -> Vec<&CoreInfo> {
        self.cores
            .iter()
            .filter(|c| c.core_type == CoreType::Efficiency)
            .collect()
    }

    /// Get primary threads (first thread of each physical core)
    pub fn primary_threads(&self) -> Vec<&CoreInfo> {
        self.cores.iter().filter(|c| c.is_primary_thread).collect()
    }

    /// Get cores for a specific package
    pub fn cores_in_package(&self, package_id: u32) -> Vec<&CoreInfo> {
        self.cores
            .iter()
            .filter(|c| c.package_id == package_id)
            .collect()
    }
}

/// Detect CPU topology
#[cfg(feature = "cpu-topology")]
pub fn detect_topology() -> Result<CpuTopology, TopologyError> {
    use raw_cpuid::CpuId;

    let cpuid = CpuId::new();

    // Check if CPUID is supported
    if !cpuid.has_feature(raw_cpuid::CpuId::FEATURE_INFO) {
        return Err(TopologyError::CpuidNotSupported);
    }

    // Get basic CPU info
    let feature_info = cpuid
        .get_feature_info()
        .ok_or_else(|| TopologyError::DetectionFailed("Failed to get feature info".into()))?;

    // Get extended topology info (leaf 0x1F or 0xB)
    let topology_info = cpuid.get_processor_topology_info();

    // Get hybrid info (leaf 0x1A for Intel hybrid)
    let hybrid_info = cpuid.get_hybrid_info();

    let mut cores = Vec::new();
    let mut logical_id = 0u32;

    // If we have topology info, use it to enumerate cores
    if let Some(topo) = topology_info {
        for level in topo.levels() {
            let level_type = level.level_type();
            let core_type = match level_type {
                raw_cpuid::TopologyLevelType::Thread => CoreType::Unknown,
                raw_cpuid::TopologyLevelType::Core => CoreType::Unknown,
                raw_cpuid::TopologyLevelType::Module => CoreType::Unknown,
                raw_cpuid::TopologyLevelType::Tile => CoreType::Unknown,
                raw_cpuid::TopologyLevelType::Die => CoreType::Unknown,
                raw_cpuid::TopologyLevelType::Package => CoreType::Unknown,
                _ => CoreType::Unknown,
            };

            // This is a simplified enumeration - in practice we'd use
            // the x2APIC ID and topology levels to properly enumerate
        }
    }

    // Fallback: use logical processor count from feature info
    let logical_count = feature_info.max_logical_processor_count() as usize;

    // Try to detect hybrid architecture via hybrid info (Intel Thread Director)
    let (p_count, e_count) = if let Some(hybrid) = hybrid_info {
        // Intel hybrid: enumerate P-cores and E-cores
        let p_cores = hybrid.performance_cores().count();
        let e_cores = hybrid.efficient_cores().count();
        (p_cores, e_cores)
    } else {
        // Non-hybrid or undetected
        (logical_count, 0)
    };

    // Create basic core info for each logical processor
    for i in 0..logical_count as u32 {
        let core_type = if i < p_count as u32 {
            CoreType::Performance
        } else {
            CoreType::Efficiency
        };

        cores.push(CoreInfo {
            logical_id: i,
            core_id: i / 2, // Simplified: assume 2 threads per core if SMT
            package_id: 0,
            core_type,
            apic_id: i,
            is_primary_thread: i % 2 == 0,
        });
    }

    let physical_count = if logical_count > 0 && feature_info.has_hyperthreading() {
        logical_count / 2
    } else {
        logical_count
    };

    Ok(CpuTopology {
        cores,
        physical_core_count: physical_count,
        logical_processor_count: logical_count,
        p_core_count: p_count,
        e_core_count: e_count,
        package_count: 1,
        smt_enabled: feature_info.has_hyperthreading(),
    })
}

/// Detect CPU topology (fallback when cpu-topology feature is disabled)
#[cfg(not(feature = "cpu-topology"))]
pub fn detect_topology() -> Result<CpuTopology, TopologyError> {
    // Basic fallback using std::thread::available_parallelism
    #[cfg(feature = "std")]
    {
        let logical_count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);

        let mut cores = Vec::new();
        for i in 0..logical_count as u32 {
            cores.push(CoreInfo {
                logical_id: i,
                core_id: i,
                package_id: 0,
                core_type: CoreType::Unknown,
                apic_id: i,
                is_primary_thread: true,
            });
        }

        Ok(CpuTopology {
            cores,
            physical_core_count: logical_count,
            logical_processor_count: logical_count,
            p_core_count: logical_count,
            e_core_count: 0,
            package_count: 1,
            smt_enabled: false,
        })
    }
    #[cfg(not(feature = "std"))]
    {
        Err(TopologyError::DetectionFailed(
            "std feature required for fallback topology detection".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_core_type_display() {
        assert_eq!(CoreType::Performance.to_string(), "P-core");
        assert_eq!(CoreType::Efficiency.to_string(), "E-core");
        assert_eq!(CoreType::Unknown.to_string(), "Unknown");
    }

    #[test]
    fn test_topology_filters() {
        let topology = CpuTopology {
            cores: vec![
                CoreInfo {
                    logical_id: 0,
                    core_id: 0,
                    package_id: 0,
                    core_type: CoreType::Performance,
                    apic_id: 0,
                    is_primary_thread: true,
                },
                CoreInfo {
                    logical_id: 1,
                    core_id: 0,
                    package_id: 0,
                    core_type: CoreType::Performance,
                    apic_id: 1,
                    is_primary_thread: false,
                },
                CoreInfo {
                    logical_id: 2,
                    core_id: 1,
                    package_id: 0,
                    core_type: CoreType::Efficiency,
                    apic_id: 2,
                    is_primary_thread: true,
                },
                CoreInfo {
                    logical_id: 3,
                    core_id: 1,
                    package_id: 0,
                    core_type: CoreType::Efficiency,
                    apic_id: 3,
                    is_primary_thread: false,
                },
            ],
            physical_core_count: 2,
            logical_processor_count: 4,
            p_core_count: 1,
            e_core_count: 1,
            package_count: 1,
            smt_enabled: true,
        };

        assert_eq!(topology.p_cores().len(), 2);
        assert_eq!(topology.e_cores().len(), 2);
        assert_eq!(topology.primary_threads().len(), 2);
    }
}
