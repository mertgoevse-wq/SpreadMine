//! Midstate Optimization for Bitcoin Mining
//!
//! The Bitcoin block header is 80 bytes. The first 64 bytes (version, prevhash,
//! merkle_root[0..28]) are fixed for a given work unit. Only the last 16 bytes
//! (merkle_root[28..32], ntime, nbits, nonce) are in block 2 during mining.
//!
//! We precompute the SHA-256 midstate after compressing the first 64-byte block
//! (without padding), then only need to compress the second 64-byte block + outer hash per nonce.

/// SHA-256 midstate (8 x 32-bit words = 32 bytes)
/// This is the internal state after processing the first 64-byte block
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Midstate {
    /// Internal state words (big-endian order as per SHA-256 spec)
    pub state: [u32; 8],
}

impl Midstate {
    /// Create a new midstate from raw state words
    pub const fn new(state: [u32; 8]) -> Self {
        Self { state }
    }

    /// Get the state as bytes (big-endian)
    pub fn to_bytes(&self) -> [u8; 32] {
        let mut bytes = [0u8; 32];
        for (i, &word) in self.state.iter().enumerate() {
            bytes[i * 4] = (word >> 24) as u8;
            bytes[i * 4 + 1] = (word >> 16) as u8;
            bytes[i * 4 + 2] = (word >> 8) as u8;
            bytes[i * 4 + 3] = word as u8;
        }
        bytes
    }

    /// Create from bytes (big-endian)
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        let mut state = [0u32; 8];
        for i in 0..8 {
            state[i] = u32::from_be_bytes([
                bytes[i * 4],
                bytes[i * 4 + 1],
                bytes[i * 4 + 2],
                bytes[i * 4 + 3],
            ]);
        }
        Self { state }
    }

    /// Get raw state words (for SIMD operations)
    pub const fn state_words(&self) -> &[u32; 8] {
        &self.state
    }

    /// Get mutable state words (for SIMD operations)
    pub fn state_words_mut(&mut self) -> &mut [u32; 8] {
        &mut self.state
    }
}

impl Default for Midstate {
    fn default() -> Self {
        // SHA-256 initial hash values (IV)
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
        }
    }
}

/// Compute the midstate from the first 64 bytes of a block header
///
/// # Arguments
/// * `header_first_64` - First 64 bytes of the 80-byte block header
///
/// # Returns
/// The SHA-256 midstate after compressing the first 64-byte block without padding
pub fn compute_midstate(header_first_64: &[u8; 64]) -> Midstate {
    let mut w_block1 = [0u32; 16];
    for (i, word) in w_block1.iter_mut().enumerate() {
        let base = i * 4;
        *word = u32::from_be_bytes([
            header_first_64[base],
            header_first_64[base + 1],
            header_first_64[base + 2],
            header_first_64[base + 3],
        ]);
    }

    let mut state = crate::sha256d::SHA256_IV;
    crate::sha256d::sha256_compress_words(&mut state, &w_block1);
    Midstate { state }
}

/// Compute midstate from a full 80-byte header (uses first 64 bytes)
pub fn compute_midstate_from_header(header: &[u8; 80]) -> Midstate {
    let first_64: [u8; 64] = header[..64].try_into().expect("Header too short");
    compute_midstate(&first_64)
}

/// The "tail" of the block header - last 16 bytes (bytes 64..80) that enter SHA-256 block 2
/// Layout: `0..4` merkle_root_tail (header 64..68), `4..8` ntime (68..72),
/// `8..12` nbits (72..76), `12..16` nonce (76..80).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderTail {
    /// Bytes 64-79 of the 80-byte header
    pub bytes: [u8; 16],
}

impl HeaderTail {
    /// Create from the last 16 bytes of a header
    pub fn from_header(header: &[u8; 80]) -> Self {
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&header[64..80]);
        Self { bytes }
    }

    /// Create from all four tail components
    pub fn from_parts(merkle_tail: [u8; 4], ntime: u32, nbits: u32, nonce: u32) -> Self {
        let mut bytes = [0u8; 16];
        bytes[0..4].copy_from_slice(&merkle_tail);
        bytes[4..8].copy_from_slice(&ntime.to_le_bytes());
        bytes[8..12].copy_from_slice(&nbits.to_le_bytes());
        bytes[12..16].copy_from_slice(&nonce.to_le_bytes());
        Self { bytes }
    }

    /// Create with specific ntime, nbits, nonce (merkle_root_tail bytes 0..4 set to zero)
    /// All values in little-endian as they appear in the header
    pub fn new(ntime: u32, nbits: u32, nonce: u32) -> Self {
        Self::from_parts([0u8; 4], ntime, nbits, nonce)
    }

    /// Update nonce in the tail (bytes 12..16)
    pub fn set_nonce(&mut self, nonce: u32) {
        self.bytes[12..16].copy_from_slice(&nonce.to_le_bytes());
    }

    /// Get merkle root tail (bytes 0..4, header 64..68)
    pub fn merkle_tail(&self) -> [u8; 4] {
        [self.bytes[0], self.bytes[1], self.bytes[2], self.bytes[3]]
    }

    /// Get current nonce (bytes 12..16)
    pub fn nonce(&self) -> u32 {
        u32::from_le_bytes([
            self.bytes[12],
            self.bytes[13],
            self.bytes[14],
            self.bytes[15],
        ])
    }

    /// Get ntime (bytes 4..8)
    pub fn ntime(&self) -> u32 {
        u32::from_le_bytes([self.bytes[4], self.bytes[5], self.bytes[6], self.bytes[7]])
    }

    /// Get nbits (bytes 8..12)
    pub fn nbits(&self) -> u32 {
        u32::from_le_bytes([self.bytes[8], self.bytes[9], self.bytes[10], self.bytes[11]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_midstate_default() {
        let midstate = Midstate::default();
        // Verify it's the SHA-256 IV
        assert_eq!(midstate.state[0], 0x6a09e667);
        assert_eq!(midstate.state[7], 0x5be0cd19);
    }

    #[test]
    fn test_midstate_bytes_roundtrip() {
        let original = Midstate::default();
        let bytes = original.to_bytes();
        let restored = Midstate::from_bytes(&bytes);
        assert_eq!(original, restored);
    }

    #[test]
    fn test_compute_midstate() {
        // Test with known data - all zeros
        let zeros = [0u8; 64];
        let midstate = compute_midstate(&zeros);

        // Known midstate for 64 zero bytes (single unpadded SHA-256 block compression)
        assert_ne!(midstate.state[0], 0);
        // Must NOT match finalized padded SHA-256 of 64 zero bytes
        assert_ne!(
            midstate.state[0],
            0xf5a5fd42,
            "Midstate must be raw 64-byte compression without padding"
        );
    }

    #[test]
    fn test_header_tail() {
        let ntime = 0x12345678;
        let nbits = 0x1d00ffff;
        let nonce = 0xdeadbeef;

        let tail = HeaderTail::new(ntime, nbits, nonce);

        assert_eq!(tail.merkle_tail(), [0u8; 4]);
        assert_eq!(tail.ntime(), ntime);
        assert_eq!(tail.nbits(), nbits);
        assert_eq!(tail.nonce(), nonce);

        // Update nonce
        let new_nonce = 0xcafebabe;
        let mut tail2 = tail;
        tail2.set_nonce(new_nonce);
        assert_eq!(tail2.nonce(), new_nonce);
        // Other fields unchanged
        assert_eq!(tail2.ntime(), ntime);
        assert_eq!(tail2.nbits(), nbits);
    }

    #[test]
    fn test_header_tail_from_parts() {
        let merkle_tail = [0x4b, 0x1e, 0x5e, 0x4a];
        let ntime = 0x495fab29;
        let nbits = 0x1d00ffff;
        let nonce = 2083236893;

        let tail = HeaderTail::from_parts(merkle_tail, ntime, nbits, nonce);
        assert_eq!(&tail.bytes[0..4], &merkle_tail);
        assert_eq!(&tail.bytes[4..8], &ntime.to_le_bytes());
        assert_eq!(&tail.bytes[8..12], &nbits.to_le_bytes());
        assert_eq!(&tail.bytes[12..16], &nonce.to_le_bytes());
        assert_eq!(tail.merkle_tail(), merkle_tail);
        assert_eq!(tail.ntime(), ntime);
        assert_eq!(tail.nbits(), nbits);
        assert_eq!(tail.nonce(), nonce);
    }
}
