//! CPU Feature Detection for SIMD Optimizations
//!
//! Detects Intel SHA-NI, AVX2, SSE4.1, SSSE3 support for optimal
//! mining engine selection.

use raw_cpuid::CpuId;

/// Detected CPU features relevant for SHA-256d mining
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuFeatures {
    /// Intel SHA Extensions (SHA-NI): sha256rnds2, sha256msg1, sha256msg2
    pub sha_ni: bool,
    /// AVX2 (Advanced Vector Extensions 2)
    pub avx2: bool,
    /// SSE4.1 (Streaming SIMD Extensions 4.1)
    pub sse41: bool,
    /// SSSE3 (Supplemental SSE3)
    pub ssse3: bool,
    /// AES-NI (sometimes useful for related crypto)
    pub aes_ni: bool,
    /// CPU vendor string
    pub vendor: [u8; 12],
    /// CPU brand string
    pub brand: [u8; 48],
    /// Family/Model/Stepping
    pub family: u8,
    pub model: u8,
    pub stepping: u8,
}

impl Default for CpuFeatures {
    fn default() -> Self {
        Self {
            sha_ni: false,
            avx2: false,
            sse41: false,
            ssse3: false,
            aes_ni: false,
            vendor: [0; 12],
            brand: [0; 48],
            family: 0,
            model: 0,
            stepping: 0,
        }
    }
}

impl CpuFeatures {
    /// Detect CPU features at runtime
    #[cfg(feature = "std")]
    pub fn detect() -> Self {
        let cpuid = CpuId::new();
        let mut features = Self::default();

        // Vendor ID
        if let Some(vendor_info) = cpuid.get_vendor_info() {
            let vendor_str = vendor_info.as_str();
            let bytes = vendor_str.as_bytes();
            let len = bytes.len().min(12);
            features.vendor[..len].copy_from_slice(&bytes[..len]);
        }

        // Brand string
        if let Some(brand_info) = cpuid.get_processor_brand_string() {
            let brand_str = brand_info.as_str();
            let bytes = brand_str.as_bytes();
            let len = bytes.len().min(48);
            features.brand[..len].copy_from_slice(&bytes[..len]);
        }

        // Feature detection via CPUID leaf 1 (ECX/EDX) and leaf 7 (EBX/ECX)
        if let Some(feature_info) = cpuid.get_feature_info() {
            // EDX features
            features.sse41 = feature_info.has_sse41();
            features.ssse3 = feature_info.has_ssse3();

            // ECX features
            features.aes_ni = feature_info.has_aesni();

            // Family/Model/Stepping
            features.family = feature_info.family_id() as u8;
            features.model = feature_info.model_id() as u8;
            features.stepping = feature_info.stepping_id() as u8;
        }

        // Extended feature detection (CPUID leaf 7, subleaf 0)
        // SHA-NI is in EBX bit 29 (SHA)
        // AVX2 is in EBX bit 5
        if let Some(ext_features) = cpuid.get_extended_feature_info() {
            features.sha_ni = ext_features.has_sha();
            features.avx2 = ext_features.has_avx2();
        }

        features
    }

    /// Check if SHA-NI accelerated path is available
    pub fn has_sha_ni(&self) -> bool {
        self.sha_ni
    }

    /// Check if AVX2 path is available
    pub fn has_avx2(&self) -> bool {
        self.avx2
    }

    /// Check if SSE4.1 path is available
    pub fn has_sse41(&self) -> bool {
        self.sse41
    }

    /// Get the best available implementation tier
    pub fn best_tier(&self) -> ImplementationTier {
        if self.sha_ni {
            ImplementationTier::ShaNi
        } else if self.avx2 {
            ImplementationTier::Avx2
        } else if self.sse41 {
            ImplementationTier::Sse41
        } else {
            ImplementationTier::Scalar
        }
    }

    /// Print a human-readable summary
    #[cfg(feature = "std")]
    pub fn print_summary(&self) {
        let vendor_str = std::str::from_utf8(&self.vendor).unwrap_or("Unknown").trim_end_matches('\0');
        let brand_str = std::str::from_utf8(&self.brand).unwrap_or("Unknown").trim_end_matches('\0');

        println!("CPU Features:");
        println!("  Vendor: {}", vendor_str);
        println!("  Brand:  {}", brand_str);
        println!("  Family: {}, Model: {}, Stepping: {}", self.family, self.model, self.stepping);
        println!("  SHA-NI:  {}", if self.sha_ni { "YES" } else { "NO" });
        println!("  AVX2:    {}", if self.avx2 { "YES" } else { "NO" });
        println!("  SSE4.1:  {}", if self.sse41 { "YES" } else { "NO" });
        println!("  SSSE3:   {}", if self.ssse3 { "YES" } else { "NO" });
        println!("  AES-NI:  {}", if self.aes_ni { "YES" } else { "NO" });
        println!("  Best Tier: {:?}", self.best_tier());
    }
}

/// Implementation tier for mining engine
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImplementationTier {
    /// Intel SHA-NI (fastest - hardware SHA instructions)
    ShaNi,
    /// AVX2 vectorized (fast)
    Avx2,
    /// SSE4.1 vectorized (moderate)
    Sse41,
    /// Scalar fallback (slowest)
    Scalar,
}

impl Default for ImplementationTier {
    fn default() -> Self {
        ImplementationTier::Scalar
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cpu_features_detect() {
        let features = CpuFeatures::detect();
        // Just verify it runs without panic
        #[cfg(feature = "std")]
        features.print_summary();
    }

    #[test]
    fn test_best_tier() {
        let mut features = CpuFeatures::default();
        assert_eq!(features.best_tier(), ImplementationTier::Scalar);

        features.sse41 = true;
        assert_eq!(features.best_tier(), ImplementationTier::Sse41);

        features.avx2 = true;
        assert_eq!(features.best_tier(), ImplementationTier::Avx2);

        features.sha_ni = true;
        assert_eq!(features.best_tier(), ImplementationTier::ShaNi);
    }
}