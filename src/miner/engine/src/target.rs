//! Target/Difficulty Handling for Bitcoin Mining
//!
//! Bitcoin uses a "target" threshold - a hash must be numerically less than
//! the target to be valid. The target is encoded compactly in the block header
//! as "nbits" (compact representation).
//!
//! This module handles:
//! - Compact target (nbits) encoding/decoding
//! - Full 256-bit target representation
//! - Hash comparison with proper endianness handling

/// Compact target representation (nbits) as found in block headers
///
/// Format: 1 byte exponent + 3 bytes mantissa (big-endian)
/// target = mantissa * 2^(8*(exponent-3))
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct CompactTarget(pub u32);

impl CompactTarget {
    /// Create from raw nbits value
    pub const fn new(nbits: u32) -> Self {
        Self(nbits)
    }

    /// Get the raw nbits value
    pub const fn as_u32(&self) -> u32 {
        self.0
    }

    /// Decode compact target to full 256-bit target
    ///
    /// Returns target as 32-byte big-endian array
    pub fn to_target(&self) -> Target {
        let nbits = self.0;
        let exponent = (nbits >> 24) as i32;
        let mantissa = nbits & 0x007fffff;

        if exponent <= 3 {
            // Target fits in mantissa directly
            let mut target_bytes = [0u8; 32];
            let mantissa_bytes = mantissa.to_be_bytes();
            // mantissa is 3 bytes, place at end
            let start = 32 - 3;
            target_bytes[start..].copy_from_slice(&mantissa_bytes[1..]);
            return Target::from_bytes(target_bytes);
        }

        // mantissa * 2^(8*(exponent-3))
        let shift_bits = 8 * (exponent - 3);
        let shift_bytes = shift_bits / 8;
        let shift_remaining = shift_bits % 8;

        let mut target_bytes = [0u8; 32];
        let mantissa_bytes = mantissa.to_be_bytes(); // 4 bytes, but only 3 used (top byte is 0)

        // Place mantissa bytes
        let pos: usize = (32 - 3 - shift_bytes) as usize;
        if pos < 32 {
            let copy_len = 3.min(32 - pos);
            target_bytes[pos..pos + copy_len].copy_from_slice(&mantissa_bytes[1..1 + copy_len]);
        }

        // Handle remaining bit shift if needed
        if shift_remaining != 0 {
            // Shift left by shift_remaining bits
            let mut carry = 0u8;
            for i in (0..32).rev() {
                let new_carry = target_bytes[i] >> (8 - shift_remaining);
                target_bytes[i] = (target_bytes[i] << shift_remaining) | carry;
                carry = new_carry;
            }
        }

        Target::from_bytes(target_bytes)
    }

    /// Encode a full target to compact representation (nbits)
    ///
    /// Bitcoin's compact format: 1 byte exponent + 3 bytes mantissa (24 bits)
    /// The mantissa's top bit (bit 23) is a sign bit. For positive targets,
    /// if the mantissa's top bit would be set, we shift right by 8 and increment exponent.
    pub fn from_target(target: &Target) -> Self {
        let bytes = target.as_bytes();

        // Find first non-zero byte
        let mut first_nonzero = 0;
        while first_nonzero < 32 && bytes[first_nonzero] == 0 {
            first_nonzero += 1;
        }

        if first_nonzero == 32 {
            // Zero target
            return Self(0);
        }

        // Number of significant bytes (nSize in Bitcoin's code)
        let n_size = 32 - first_nonzero;

        // Mantissa = first 3 significant bytes as 24-bit big-endian value
        let mut mantissa = ((bytes[first_nonzero] as u32) << 16)
            | ((bytes[first_nonzero + 1] as u32) << 8)
            | (bytes[first_nonzero + 2] as u32);

        // Check sign bit (bit 23 of the 24-bit mantissa)
        // If set, we need to shift right by 8 and increase exponent
        let mut exponent = n_size;
        if mantissa & 0x00800000 != 0 {
            mantissa >>= 8;
            exponent += 1;
        }

        // Mantissa is stored in lower 24 bits of nbits (including sign bit, which is now 0)
        let nbits = ((exponent as u32) << 24) | (mantissa & 0x00ffffff);
        Self(nbits)
    }

    /// Get difficulty (ratio of max target to current target)
    /// Max target is for nbits = 0x1d00ffff
    pub fn difficulty(&self) -> f64 {
        const MAX_TARGET_NBITS: u32 = 0x1d00ffff;
        let max_target = CompactTarget(MAX_TARGET_NBITS).to_target();
        let current_target = self.to_target();

        max_target.to_f64() / current_target.to_f64()
    }
}

/// Full 256-bit target for hash comparison
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Target {
    /// 32 bytes, big-endian (most significant byte first)
    pub bytes: [u8; 32],
}

impl Target {
    /// Create from 32-byte big-endian array
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self { bytes }
    }

    /// Create from compact target (nbits)
    pub fn from_compact(compact: CompactTarget) -> Self {
        compact.to_target()
    }

    /// Create a target from a pool/network difficulty (`65535 * 256^26 / difficulty`)
    ///
    /// Clamps `difficulty <= 0.0`, `NaN`, or targets overflowing 256 bits to `[0xff; 32]`.
    pub fn from_difficulty(difficulty: f64) -> Self {
        if difficulty.is_nan() || difficulty <= 0.0 {
            return Self { bytes: [0xff; 32] };
        }

        // Diff-1 target = 0x00ffff * 2^208 = 65535.0 * 256^26
        let mut diff1_target = 65535.0_f64;
        for _ in 0..26 {
            diff1_target *= 256.0;
        }

        let mut two_256 = 1.0_f64;
        for _ in 0..32 {
            two_256 *= 256.0;
        }

        let val = diff1_target / difficulty;
        if !val.is_finite() || val >= two_256 {
            return Self { bytes: [0xff; 32] };
        }

        // Extract 32 big-endian bytes starting at 256^31
        let mut place = 1.0_f64;
        for _ in 0..31 {
            place *= 256.0;
        }

        let mut bytes = [0u8; 32];
        let mut rem = val;
        for byte in &mut bytes {
            if rem >= place {
                let q = ((rem / place) as u32).min(255) as u8;
                *byte = q;
                rem -= (q as f64) * place;
                if rem < 0.0 {
                    rem = 0.0;
                }
            }
            place /= 256.0;
        }

        Self { bytes }
    }

    /// Get the maximum target (difficulty 1)
    /// nbits = 0x1d00ffff
    pub const fn max() -> Self {
        // Mantissa = 0x00ffff, exponent = 0x1d = 29
        // target = 0x00ffff * 2^(8*(29-3)) = 0x00ffff * 2^208
        // = 0x00000000ffff0000000000000000000000000000000000000000000000000000
        Self {
            bytes: [
                0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00,
            ],
        }
    }

    /// Get the minimum target (maximum difficulty)
    pub const fn min() -> Self {
        Self { bytes: [0xff; 32] }
    }

    /// Get raw bytes (big-endian)
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.bytes
    }

    /// Check if a hash (32 bytes, big-endian) meets this target
    /// Hash must be <= target (numerically)
    pub fn meets_target(&self, hash: &[u8; 32]) -> bool {
        // Compare big-endian byte arrays
        for i in 0..32 {
            if hash[i] < self.bytes[i] {
                return true;
            } else if hash[i] > self.bytes[i] {
                return false;
            }
        }
        // Equal is valid
        true
    }

    /// Check if a hash meets target using u32 words (for SIMD)
    /// Both hash and target in big-endian word order
    pub fn meets_target_words(&self, hash_words: &[u32; 8]) -> bool {
        let target_words = self.to_words();
        for i in 0..8 {
            if hash_words[i] < target_words[i] {
                return true;
            } else if hash_words[i] > target_words[i] {
                return false;
            }
        }
        true
    }

    /// Convert to u32 words (big-endian)
    pub fn to_words(&self) -> [u32; 8] {
        let mut words = [0u32; 8];
        for i in 0..8 {
            words[i] = u32::from_be_bytes([
                self.bytes[i * 4],
                self.bytes[i * 4 + 1],
                self.bytes[i * 4 + 2],
                self.bytes[i * 4 + 3],
            ]);
        }
        words
    }

    /// Approximate as f64 for difficulty calculation
    pub fn to_f64(&self) -> f64 {
        // Use first 8 bytes for approximation
        let mut result = 0.0;
        for &byte in self.bytes.iter().take(8) {
            result = result * 256.0 + byte as f64;
        }
        // Scale by remaining bytes
        for &byte in self.bytes.iter().skip(8) {
            result = result * 256.0 + byte as f64;
        }
        result
    }
}

impl Default for Target {
    fn default() -> Self {
        Self::max()
    }
}

/// Verify a block header hash meets the target
///
/// # Arguments
/// * `header` - 80-byte block header
/// * `target` - Target threshold
///
/// # Returns
/// (hash, meets_target)
pub fn verify_header(header: &[u8; 80], target: &Target) -> ([u8; 32], bool) {
    let hash = sha256d(header);
    let meets = target.meets_target(&hash);
    (hash, meets)
}

/// Double SHA-256 of 80-byte header
pub fn sha256d(data: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let first = Sha256::digest(data);
    let second = Sha256::digest(first);
    second.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compact_target_max() {
        let compact = CompactTarget(0x1d00ffff);
        let target = compact.to_target();
        assert_eq!(target, Target::max());
    }

    #[test]
    fn test_compact_target_roundtrip() {
        let original = CompactTarget(0x1d00ffff);
        let target = original.to_target();
        let encoded = CompactTarget::from_target(&target);
        // Should be close (within rounding)
        assert!((original.0 as i32 - encoded.0 as i32).abs() <= 1);
    }

    #[test]
    fn test_target_meets() {
        let target = Target::max();

        // Hash lower than max target should pass
        let low_hash = [0x00; 32];
        assert!(target.meets_target(&low_hash));

        // Hash equal to max target should pass
        assert!(target.meets_target(&target.bytes));

        // Hash higher than max target should fail
        let high_hash = [0xff; 32];
        assert!(!target.meets_target(&high_hash));
    }

    #[test]
    fn test_sha256d() {
        // Test with known data
        let data = [0u8; 80];
        let hash = sha256d(&data);
        assert_ne!(hash, [0u8; 32]);
    }

    #[test]
    fn test_genesis_block_target() {
        // Genesis block nbits = 0x1d00ffff
        let compact = CompactTarget(0x1d00ffff);
        let target = compact.to_target();

        // Genesis block hash should meet this target
        // Genesis hash: 000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f
        let genesis_hash =
            hex::decode("000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f")
                .unwrap();
        let mut hash_bytes = [0u8; 32];
        hash_bytes.copy_from_slice(&genesis_hash);

        assert!(target.meets_target(&hash_bytes));
    }

    #[test]
    fn test_from_difficulty_1() {
        let target = Target::from_difficulty(1.0);
        assert_eq!(target, Target::max());
    }

    #[test]
    fn test_from_difficulty_fractional_0_001() {
        let target = Target::from_difficulty(0.001);
        let max = Target::max();
        // Difficulty 0.001 target is 1000x larger than diff 1.0 target
        assert!(target.to_f64() > max.to_f64() * 999.0);
        assert!(target.to_f64() < max.to_f64() * 1001.0);
        // 65535 / 0.001 = 65535000 = 0x03e7fc18 at bytes[2..6]
        assert_eq!(&target.bytes[0..6], &[0x00, 0x00, 0x03, 0xe7, 0xfc, 0x18]);
    }

    #[test]
    fn test_from_difficulty_1000() {
        let target = Target::from_difficulty(1000.0);
        let max = Target::max();
        // Difficulty 1000.0 target is 1/1000th of diff 1.0 target
        let ratio = max.to_f64() / target.to_f64();
        assert!((ratio - 1000.0).abs() < 1e-6, "ratio was {}", ratio);
        assert_eq!(&target.bytes[0..6], &[0x00, 0x00, 0x00, 0x00, 0x00, 0x41]);
    }

    #[test]
    fn test_from_difficulty_clamping() {
        assert_eq!(Target::from_difficulty(0.0), Target::min());
        assert_eq!(Target::from_difficulty(-1.0), Target::min());
        assert_eq!(Target::from_difficulty(f64::NAN), Target::min());
        assert_eq!(Target::from_difficulty(1e-20), Target::min());
    }
}
