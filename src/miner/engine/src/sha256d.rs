//! SHA-256d Implementation for Bitcoin Mining
//!
//! This module provides multiple implementation tiers:
//! 1. Scalar (portable, fallback)
//! 2. SSE4.1 optimized
//! 3. AVX2 optimized
//! 4. SHA-NI (Intel SHA Extensions) - fastest
//!
//! The mining hot loop uses midstate optimization: precompute SHA-256 state
//! after the first 64 bytes (fixed), then only process the tail (16 bytes + nonce)
//! and outer hash per nonce candidate.

use crate::cpu_features::{CpuFeatures, ImplementationTier};
use crate::midstate::{compute_midstate_from_header, HeaderTail, Midstate};
use crate::target::Target;

/// SHA-256 initial hash values (IV)
const SHA256_IV: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// SHA-256 round constants
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Mining work unit containing precomputed data
#[derive(Debug, Clone)]
pub struct WorkUnit {
    /// Precomputed midstate after first 64 bytes
    pub midstate: Midstate,
    /// Header tail (bytes 64-79): ntime, nbits, nonce(placeholder), padding
    pub tail: HeaderTail,
    /// Target threshold
    pub target: Target,
    /// Target as u32 words for fast comparison
    pub target_words: [u32; 8],
}

impl WorkUnit {
    /// Create a new work unit from an 80-byte header and target
    pub fn new(header: &[u8; 80], target: Target) -> Self {
        let midstate = compute_midstate_from_header(header);
        let tail = HeaderTail::from_header(header);
        let target_words = target.to_words();

        Self {
            midstate,
            tail,
            target,
            target_words,
        }
    }

    /// Create from components (for Stratum mining)
    pub fn from_parts(midstate: Midstate, tail: HeaderTail, target: Target) -> Self {
        let target_words = target.to_words();
        Self {
            midstate,
            tail,
            target,
            target_words,
        }
    }
}

/// Result of a hash computation
#[derive(Debug, Clone, Copy)]
pub struct HashResult {
    /// The winning nonce (if found)
    pub nonce: u32,
    /// The resulting hash (double SHA-256)
    pub hash: [u8; 32],
    /// Number of hashes computed
    pub hashes_computed: u64,
}

/// Main entry point: double SHA-256 of 80-byte header
pub fn sha256d(header: &[u8; 80]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let first = Sha256::digest(header);
    let second = Sha256::digest(first);
    second.into()
}

/// Verify the Bitcoin genesis block hash
pub fn sha256d_verify_genesis() -> bool {
    // Genesis block header (block 0)
    // Version: 1, PrevHash: 0, MerkleRoot: 4a5e1e4baab89f3a32518a88c31bc87f618f76673e2cc77ab2127b7afdeda33b
    // Time: 1231006505 (0x495fab29), Bits: 0x1d00ffff, Nonce: 2083236893 (0x7c2bac1d)
    let genesis_header: [u8; 80] = [
        // Version (4 bytes, little-endian): 1
        0x01, 0x00, 0x00, 0x00, // PrevHash (32 bytes, little-endian): all zeros
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, // MerkleRoot (32 bytes, little-endian - wire format)
        0x3b, 0xa3, 0xed, 0xfd, 0x7a, 0x7b, 0x12, 0xb2, 0x7a, 0xc7, 0x2c, 0x3e, 0x67, 0x76, 0x8f,
        0x61, 0x7f, 0xc8, 0x1b, 0xc3, 0x88, 0x8a, 0x51, 0x32, 0x3a, 0x9f, 0xb8, 0xaa, 0x4b, 0x1e,
        0x5e, 0x4a, // Time (4 bytes, little-endian): 1231006505 = 0x495fab29
        0x29, 0xab, 0x5f, 0x49, // Bits (4 bytes, little-endian): 0x1d00ffff
        0xff, 0xff, 0x00, 0x1d,
        // Nonce (4 bytes, little-endian): 2083236893 = 0x7c2bac1d
        0x1d, 0xac, 0x2b, 0x7c,
    ];

    let hash = sha256d(&genesis_header);

    // Expected genesis hash (big-endian display format):
    // 000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f
    // The sha2 crate outputs hash in little-endian byte order internally,
    // so we need to reverse it to compare with the standard big-endian format.
    let expected: [u8; 32] = [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x19, 0xd6, 0x68, 0x9c, 0x08, 0x5a, 0xe1, 0x65, 0x83, 0x1e,
        0x93, 0x4f, 0xf7, 0x63, 0xae, 0x46, 0xa2, 0xa6, 0xc1, 0x72, 0xb3, 0xf1, 0xb6, 0x0a, 0x8c,
        0xe2, 0x6f,
    ];

    // Reverse hash bytes for big-endian comparison
    let hash_be: [u8; 32] = hash
        .iter()
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    hash_be == expected
}

/// Scalar SHA-256 compression function (portable fallback)
fn sha256_compress_scalar(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];

    // Load message schedule (big-endian)
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            block[i * 4],
            block[i * 4 + 1],
            block[i * 4 + 2],
            block[i * 4 + 3],
        ]);
    }

    // Extend message schedule
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let mut a = state[0];
    let mut b = state[1];
    let mut c = state[2];
    let mut d = state[3];
    let mut e = state[4];
    let mut f = state[5];
    let mut g = state[6];
    let mut h = state[7];

    // 64 rounds
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// Scalar double SHA-256 with midstate optimization
fn sha256d_scalar_midstate(midstate: &Midstate, tail: &HeaderTail) -> [u8; 32] {
    // Build the second block: tail (16 bytes) + padding + length
    let mut block2 = [0u8; 64];
    block2[..16].copy_from_slice(&tail.bytes);
    block2[16] = 0x80;
    // Length = 80 * 8 = 640 bits = 0x280
    block2[60] = 0x02;
    block2[61] = 0x80;

    // Inner hash: start from midstate, process block2
    let mut inner_state = midstate.state;
    sha256_compress_scalar(&mut inner_state, &block2);

    // Outer hash: hash the inner result + padding
    let mut outer_block = [0u8; 64];
    for i in 0..8 {
        outer_block[i * 4] = (inner_state[i] >> 24) as u8;
        outer_block[i * 4 + 1] = (inner_state[i] >> 16) as u8;
        outer_block[i * 4 + 2] = (inner_state[i] >> 8) as u8;
        outer_block[i * 4 + 3] = inner_state[i] as u8;
    }
    outer_block[32] = 0x80;
    outer_block[60] = 0x01;
    outer_block[61] = 0x00; // 256 bits = 0x100

    let mut outer_state = SHA256_IV;
    sha256_compress_scalar(&mut outer_state, &outer_block);

    // Convert to bytes (big-endian)
    let mut result = [0u8; 32];
    for i in 0..8 {
        result[i * 4] = (outer_state[i] >> 24) as u8;
        result[i * 4 + 1] = (outer_state[i] >> 16) as u8;
        result[i * 4 + 2] = (outer_state[i] >> 8) as u8;
        result[i * 4 + 3] = outer_state[i] as u8;
    }
    result
}

/// Check if hash meets target (scalar)
fn hash_meets_target_scalar(hash_words: &[u32; 8], target_words: &[u32; 8]) -> bool {
    for i in 0..8 {
        if hash_words[i] < target_words[i] {
            return true;
        } else if hash_words[i] > target_words[i] {
            return false;
        }
    }
    true
}

/// Scan nonce range with scalar implementation
pub fn scan_nonces_scalar(work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
    let mut tail = work.tail;

    for (hashes_count, i) in (0..count).enumerate() {
        let nonce = start_nonce.wrapping_add(i);
        tail.set_nonce(nonce);

        let hash = sha256d_scalar_midstate(&work.midstate, &tail);

        // Convert hash to words for comparison
        let mut hash_words = [0u32; 8];
        for j in 0..8 {
            hash_words[j] = u32::from_be_bytes([
                hash[j * 4],
                hash[j * 4 + 1],
                hash[j * 4 + 2],
                hash[j * 4 + 3],
            ]);
        }

        if hash_meets_target_scalar(&hash_words, &work.target_words) {
            let hashes = hashes_count as u64 + 1;
            return Some(HashResult {
                nonce,
                hash,
                hashes_computed: hashes,
            });
        }
    }

    None
}

/// Mining engine dispatcher - selects best available implementation
pub struct MiningEngine {
    tier: ImplementationTier,
    cpu_features: CpuFeatures,
}

impl MiningEngine {
    /// Create new mining engine with auto-detected best tier
    pub fn new() -> Self {
        let cpu_features = CpuFeatures::detect();
        let tier = cpu_features.best_tier();
        Self { tier, cpu_features }
    }

    /// Create with specific tier (for testing)
    pub fn with_tier(tier: ImplementationTier) -> Self {
        let cpu_features = CpuFeatures::detect();
        Self { tier, cpu_features }
    }

    /// Get the current implementation tier
    pub fn tier(&self) -> ImplementationTier {
        self.tier
    }

    /// Get CPU features
    pub fn cpu_features(&self) -> &CpuFeatures {
        &self.cpu_features
    }

    /// Scan nonce range for valid share
    pub fn scan(&self, work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
        match self.tier {
            ImplementationTier::ShaNi => self.scan_sha_ni(work, start_nonce, count),
            ImplementationTier::Avx2 => self.scan_avx2(work, start_nonce, count),
            ImplementationTier::Sse41 => self.scan_sse41(work, start_nonce, count),
            ImplementationTier::Scalar => scan_nonces_scalar(work, start_nonce, count),
        }
    }

    // SHA-NI implementation (requires target_feature)
    #[cfg(all(target_arch = "x86_64", target_feature = "sha"))]
    fn scan_sha_ni(&self, work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
        // TODO: Implement SHA-NI accelerated version
        // For now, fall back to scalar
        scan_nonces_scalar(work, start_nonce, count)
    }

    #[cfg(not(all(target_arch = "x86_64", target_feature = "sha")))]
    fn scan_sha_ni(&self, work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
        scan_nonces_scalar(work, start_nonce, count)
    }

    // AVX2 implementation
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    fn scan_avx2(&self, work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
        // TODO: Implement AVX2 version
        scan_nonces_scalar(work, start_nonce, count)
    }

    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
    fn scan_avx2(&self, work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
        scan_nonces_scalar(work, start_nonce, count)
    }

    // SSE4.1 implementation
    #[cfg(all(target_arch = "x86_64", target_feature = "sse4.1"))]
    fn scan_sse41(&self, work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
        // TODO: Implement SSE4.1 version
        scan_nonces_scalar(work, start_nonce, count)
    }

    #[cfg(not(all(target_arch = "x86_64", target_feature = "sse4.1")))]
    fn scan_sse41(&self, work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
        scan_nonces_scalar(work, start_nonce, count)
    }
}

impl Default for MiningEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sha256d_genesis() {
        assert!(
            sha256d_verify_genesis(),
            "Genesis block hash verification failed"
        );
    }

    #[test]
    fn test_sha256d_known() {
        // Test with known input
        let data = [0u8; 80];
        let hash = sha256d(&data);
        assert_ne!(hash, [0u8; 32]);
    }

    #[test]
    fn test_work_unit_creation() {
        let header = [0u8; 80];
        let target = Target::max();
        let work = WorkUnit::new(&header, target);

        // Midstate should not be default (IV)
        assert_ne!(work.midstate.state[0], SHA256_IV[0]);
    }

    #[test]
    fn test_mining_engine_creation() {
        let engine = MiningEngine::new();
        println!("Mining engine tier: {:?}", engine.tier());
        #[cfg(feature = "std")]
        engine.cpu_features().print_summary();
    }

    #[test]
    fn test_scalar_mining() {
        let header: [u8; 80] = [
            // Version: 1
            0x01, 0x00, 0x00, 0x00, // PrevHash: zeros
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, // MerkleRoot: zeros (simplified)
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, // Time: arbitrary
            0x00, 0x00, 0x00, 0x00, // Bits: max target (difficulty 1)
            0xff, 0xff, 0x00, 0x1d, // Nonce: 0
            0x00, 0x00, 0x00, 0x00,
        ];

        // Use a share target (easier than network target) for testing
        // Pool share difficulty is typically much lower - e.g., target with first word = 0x00ffffff
        // gives ~1/16 probability per hash
        let target = Target::from_bytes([
            0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0xff,
        ]);
        let work = WorkUnit::new(&header, target);

        let engine = MiningEngine::with_tier(ImplementationTier::Scalar);
        let result = engine.scan(&work, 0, 10000);

        // With share target, should find a share quickly
        assert!(result.is_some(), "Should find share with share target");
        let result = result.unwrap();
        println!(
            "Found nonce: {}, hashes: {}",
            result.nonce, result.hashes_computed
        );

        // Verify the hash meets target
        assert!(work.target.meets_target(&result.hash));
    }

    #[test]
    fn test_target_comparison() {
        let target = Target::max();
        let hash_low = [0x00; 32];
        let hash_high = [0xff; 32];

        assert!(target.meets_target(&hash_low));
        assert!(!target.meets_target(&hash_high));
        assert!(target.meets_target(&target.bytes)); // Equal should pass
    }
}
