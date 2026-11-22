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

#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::{
    __m128i, _mm_add_epi32, _mm_alignr_epi8, _mm_blend_epi16, _mm_loadu_si128, _mm_set_epi32,
    _mm_sha256msg1_epu32, _mm_sha256msg2_epu32, _mm_sha256rnds2_epu32, _mm_shuffle_epi32,
    _mm_storeu_si128,
};

/// SHA-256 initial hash values (IV)
pub const SHA256_IV: [u32; 8] = [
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

/// Scalar SHA-256 block compression
#[inline(always)]
pub fn sha256_compress_words(state: &mut [u32; 8], w_in: &[u32; 16]) {
    let mut w = [0u32; 64];
    w[..16].copy_from_slice(w_in);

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

/// Computes double SHA-256 state words directly using midstate optimization (zero-copy)
#[inline(always)]
pub fn sha256d_midstate_words(midstate: &Midstate, w_block2: &[u32; 16]) -> [u32; 8] {
    // Inner hash: start from midstate, process block2 words
    let mut inner_state = midstate.state;
    sha256_compress_words(&mut inner_state, w_block2);

    // Outer hash: process inner_state + padding directly in word domain
    let mut w_outer = [0u32; 16];
    w_outer[..8].copy_from_slice(&inner_state);
    w_outer[8] = 0x80000000;
    // w_outer[9..15] are already 0
    w_outer[15] = 0x00000100; // 256 bits = 0x100

    let mut outer_state = SHA256_IV;
    sha256_compress_words(&mut outer_state, &w_outer);

    outer_state
}

/// Scalar double SHA-256 with midstate optimization
pub fn sha256d_scalar_midstate(midstate: &Midstate, tail: &HeaderTail) -> [u8; 32] {
    let mut w_block2 = [0u32; 16];
    w_block2[0] = u32::from_be_bytes([tail.bytes[0], tail.bytes[1], tail.bytes[2], tail.bytes[3]]);
    w_block2[1] = u32::from_be_bytes([tail.bytes[4], tail.bytes[5], tail.bytes[6], tail.bytes[7]]);
    w_block2[2] =
        u32::from_be_bytes([tail.bytes[8], tail.bytes[9], tail.bytes[10], tail.bytes[11]]);
    w_block2[3] = u32::from_be_bytes([
        tail.bytes[12],
        tail.bytes[13],
        tail.bytes[14],
        tail.bytes[15],
    ]);
    w_block2[4] = 0x80000000;
    w_block2[15] = 0x00000280;

    let outer_state = sha256d_midstate_words(midstate, &w_block2);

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
#[inline(always)]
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

/// SHA-256 round constants packed for SHA-NI (K32X4 format)
/// Each __m128i holds 4 consecutive 32-bit constants: [K[i+3], K[i+2], K[i+1], K[i]]
/// This matches the _mm_sha256rnds2_epu32 instruction's expected key ordering
/// Initialized at runtime since __m128i cannot be used in const context
#[cfg(target_arch = "x86_64")]
fn k32x4() -> [__m128i; 16] {
    // _mm_set_epi32(e3, e2, e1, e0) sets lanes from high to low: e3=e3, e2=e2, e1=e1, e0=e0
    // We want lanes [K[i+3], K[i+2], K[i+1], K[i]] in that order
    // So we call _mm_set_epi32(K[i+3], K[i+2], K[i+1], K[i])
    unsafe {
        [
            _mm_set_epi32(K[3] as i32, K[2] as i32, K[1] as i32, K[0] as i32),
            _mm_set_epi32(K[7] as i32, K[6] as i32, K[5] as i32, K[4] as i32),
            _mm_set_epi32(K[11] as i32, K[10] as i32, K[9] as i32, K[8] as i32),
            _mm_set_epi32(K[15] as i32, K[14] as i32, K[13] as i32, K[12] as i32),
            _mm_set_epi32(K[19] as i32, K[18] as i32, K[17] as i32, K[16] as i32),
            _mm_set_epi32(K[23] as i32, K[22] as i32, K[21] as i32, K[20] as i32),
            _mm_set_epi32(K[27] as i32, K[26] as i32, K[25] as i32, K[24] as i32),
            _mm_set_epi32(K[31] as i32, K[30] as i32, K[29] as i32, K[28] as i32),
            _mm_set_epi32(K[35] as i32, K[34] as i32, K[33] as i32, K[32] as i32),
            _mm_set_epi32(K[39] as i32, K[38] as i32, K[37] as i32, K[36] as i32),
            _mm_set_epi32(K[43] as i32, K[42] as i32, K[41] as i32, K[40] as i32),
            _mm_set_epi32(K[47] as i32, K[46] as i32, K[45] as i32, K[44] as i32),
            _mm_set_epi32(K[51] as i32, K[50] as i32, K[49] as i32, K[48] as i32),
            _mm_set_epi32(K[55] as i32, K[54] as i32, K[53] as i32, K[52] as i32),
            _mm_set_epi32(K[59] as i32, K[58] as i32, K[57] as i32, K[56] as i32),
            _mm_set_epi32(K[63] as i32, K[62] as i32, K[61] as i32, K[60] as i32),
        ]
    }
}

// SHA-NI inner functions - compiled with target_feature but always available to call at runtime
// when the CPU supports the features (checked via is_x86_feature_detected! in safe wrappers)

#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn schedule(v0: __m128i, v1: __m128i, v2: __m128i, v3: __m128i) -> __m128i {
    let t1 = _mm_sha256msg1_epu32(v0, v1);
    let t2 = _mm_alignr_epi8(v3, v2, 4);
    let t3 = _mm_add_epi32(t1, t2);
    _mm_sha256msg2_epu32(t3, v3)
}

#[cfg(target_arch = "x86_64")]
macro_rules! rounds4 {
    ($abef:ident, $cdgh:ident, $rest:expr, $k:expr) => {{
        let t1 = _mm_add_epi32($rest, $k);
        $cdgh = _mm_sha256rnds2_epu32($cdgh, $abef, t1);
        let t2 = _mm_shuffle_epi32(t1, 0x0E);
        $abef = _mm_sha256rnds2_epu32($abef, $cdgh, t2);
    }};
}

#[cfg(target_arch = "x86_64")]
macro_rules! schedule_rounds4 {
    (
        $abef:ident, $cdgh:ident,
        $w0:expr, $w1:expr, $w2:expr, $w3:expr, $w4:ident,
        $k:expr
    ) => {{
        $w4 = schedule($w0, $w1, $w2, $w3);
        rounds4!($abef, $cdgh, $w4, $k);
    }};
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sha,sse2,ssse3,sse4.1")]
unsafe fn sha256_compress_sha_ni_inner(state: &mut [u32; 8], w_block: &[u32; 16]) {
    let state_ptr = state.as_ptr() as *const __m128i;
    let dcba = _mm_loadu_si128(state_ptr.add(0));
    let efgh = _mm_loadu_si128(state_ptr.add(1));

    let cdab = _mm_shuffle_epi32(dcba, 0xB1);
    let efgh = _mm_shuffle_epi32(efgh, 0x1B);
    let mut abef = _mm_alignr_epi8(cdab, efgh, 8);
    let mut cdgh = _mm_blend_epi16(efgh, cdab, 0xF0);

    let abef_save = abef;
    let cdgh_save = cdgh;

    let k = k32x4();

    let data_ptr = w_block.as_ptr() as *const __m128i;
    let mut w0 = _mm_loadu_si128(data_ptr.add(0));
    let mut w1 = _mm_loadu_si128(data_ptr.add(1));
    let mut w2 = _mm_loadu_si128(data_ptr.add(2));
    let mut w3 = _mm_loadu_si128(data_ptr.add(3));
    let mut w4;

    rounds4!(abef, cdgh, w0, k[0]);
    rounds4!(abef, cdgh, w1, k[1]);
    rounds4!(abef, cdgh, w2, k[2]);
    rounds4!(abef, cdgh, w3, k[3]);
    schedule_rounds4!(abef, cdgh, w0, w1, w2, w3, w4, k[4]);
    schedule_rounds4!(abef, cdgh, w1, w2, w3, w4, w0, k[5]);
    schedule_rounds4!(abef, cdgh, w2, w3, w4, w0, w1, k[6]);
    schedule_rounds4!(abef, cdgh, w3, w4, w0, w1, w2, k[7]);
    schedule_rounds4!(abef, cdgh, w4, w0, w1, w2, w3, k[8]);
    schedule_rounds4!(abef, cdgh, w0, w1, w2, w3, w4, k[9]);
    schedule_rounds4!(abef, cdgh, w1, w2, w3, w4, w0, k[10]);
    schedule_rounds4!(abef, cdgh, w2, w3, w4, w0, w1, k[11]);
    schedule_rounds4!(abef, cdgh, w3, w4, w0, w1, w2, k[12]);
    schedule_rounds4!(abef, cdgh, w4, w0, w1, w2, w3, k[13]);
    schedule_rounds4!(abef, cdgh, w0, w1, w2, w3, w4, k[14]);
    schedule_rounds4!(abef, cdgh, w1, w2, w3, w4, w0, k[15]);

    abef = _mm_add_epi32(abef, abef_save);
    cdgh = _mm_add_epi32(cdgh, cdgh_save);

    let feba = _mm_shuffle_epi32(abef, 0x1B);
    let dchg = _mm_shuffle_epi32(cdgh, 0xB1);
    let dcba = _mm_blend_epi16(feba, dchg, 0xF0);
    let hgef = _mm_alignr_epi8(dchg, feba, 8);

    let state_ptr_mut = state.as_mut_ptr() as *mut __m128i;
    _mm_storeu_si128(state_ptr_mut.add(0), dcba);
    _mm_storeu_si128(state_ptr_mut.add(1), hgef);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sha,sse2,ssse3,sse4.1")]
unsafe fn sha256d_midstate_sha_ni_inner(midstate: &Midstate, w_block2: &[u32; 16]) -> [u32; 8] {
    // Inner hash: start from midstate, process block2
    let mut inner_state = midstate.state;
    sha256_compress_sha_ni_inner(&mut inner_state, w_block2);

    // Outer hash: process inner_state + padding
    let mut w_outer = [0u32; 16];
    w_outer[..8].copy_from_slice(&inner_state);
    w_outer[8] = 0x80000000;
    w_outer[15] = 0x00000100; // 256 bits = 0x100

    let mut outer_state = SHA256_IV;
    sha256_compress_sha_ni_inner(&mut outer_state, &w_outer);

    outer_state
}

/// Safe wrapper for SHA-NI block compression with runtime CPU feature detection
#[cfg(target_arch = "x86_64")]
pub fn sha256_compress_sha_ni(state: &mut [u32; 8], w_block: &[u32; 16]) {
    if is_x86_feature_detected!("sha") {
        unsafe { sha256_compress_sha_ni_inner(state, w_block) };
    } else {
        // Fallback to scalar
        sha256_compress_words(state, w_block);
    }
}

/// Safe wrapper for SHA-NI midstate SHA-256d with runtime CPU feature detection
#[cfg(target_arch = "x86_64")]
pub fn sha256d_midstate_sha_ni(midstate: &Midstate, w_block2: &[u32; 16]) -> [u32; 8] {
    if is_x86_feature_detected!("sha") {
        unsafe { sha256d_midstate_sha_ni_inner(midstate, w_block2) }
    } else {
        sha256d_midstate_words(midstate, w_block2)
    }
}

#[inline(always)]
fn build_block2_words(tail: &HeaderTail) -> [u32; 16] {
    let mut w_block2 = [0u32; 16];
    w_block2[0] = u32::from_be_bytes([tail.bytes[0], tail.bytes[1], tail.bytes[2], tail.bytes[3]]);
    w_block2[1] = u32::from_be_bytes([tail.bytes[4], tail.bytes[5], tail.bytes[6], tail.bytes[7]]);
    w_block2[2] =
        u32::from_be_bytes([tail.bytes[8], tail.bytes[9], tail.bytes[10], tail.bytes[11]]);
    // w_block2[3] holds the nonce (updated per iteration)
    w_block2[4] = 0x80000000;
    w_block2[15] = 0x00000280;
    w_block2
}

#[inline(always)]
fn check_outer_state_candidate(
    nonce: u32,
    index: u32,
    outer_state: &[u32; 8],
    target_words: &[u32; 8],
) -> Option<HashResult> {
    // Convert SHA-256 state words to 256-bit big-endian Bitcoin hash order
    let mut hash_be_words = [0u32; 8];
    for j in 0..8 {
        hash_be_words[j] = outer_state[7 - j].swap_bytes();
    }

    if hash_meets_target_scalar(&hash_be_words, target_words) {
        let mut hash = [0u8; 32];
        for (j, &word) in hash_be_words.iter().enumerate() {
            hash[j * 4..j * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        return Some(HashResult {
            nonce,
            hash,
            hashes_computed: (index as u64) + 1,
        });
    }

    None
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sha,sse2,ssse3,sse4.1")]
unsafe fn scan_nonces_sha_ni_inner(
    work: &WorkUnit,
    start_nonce: u32,
    count: u32,
) -> Option<HashResult> {
    let mut w_block2 = build_block2_words(&work.tail);

    for i in 0..count {
        let nonce = start_nonce.wrapping_add(i);
        w_block2[3] = nonce.swap_bytes();

        let outer_state = sha256d_midstate_sha_ni_inner(&work.midstate, &w_block2);
        if let Some(res) = check_outer_state_candidate(nonce, i, &outer_state, &work.target_words) {
            return Some(res);
        }
    }

    None
}

/// Scan nonce range with SHA-NI implementation
#[cfg(target_arch = "x86_64")]
pub fn scan_nonces_sha_ni(work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
    if !is_x86_feature_detected!("sha") {
        return scan_nonces_scalar(work, start_nonce, count);
    }

    unsafe { scan_nonces_sha_ni_inner(work, start_nonce, count) }
}

/// Scan nonce range with scalar implementation
pub fn scan_nonces_scalar(work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
    let mut w_block2 = build_block2_words(&work.tail);

    for i in 0..count {
        let nonce = start_nonce.wrapping_add(i);
        w_block2[3] = nonce.swap_bytes();

        let outer_state = sha256d_midstate_words(&work.midstate, &w_block2);
        if let Some(res) = check_outer_state_candidate(nonce, i, &outer_state, &work.target_words) {
            return Some(res);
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

    // SHA-NI implementation using safe runtime-detected wrapper
    #[cfg(target_arch = "x86_64")]
    fn scan_sha_ni(&self, work: &WorkUnit, start_nonce: u32, count: u32) -> Option<HashResult> {
        scan_nonces_sha_ni(work, start_nonce, count)
    }

    #[cfg(not(target_arch = "x86_64"))]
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

    #[test]
    fn test_genesis_block_mining_scan() {
        let genesis_header: [u8; 80] = [
            0x01, 0x00, 0x00, 0x00, // Version: 1
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, // PrevHash
            0x3b, 0xa3, 0xed, 0xfd, 0x7a, 0x7b, 0x12, 0xb2, 0x7a, 0xc7, 0x2c, 0x3e, 0x67, 0x76,
            0x8f, 0x61, 0x7f, 0xc8, 0x1b, 0xc3, 0x88, 0x8a, 0x51, 0x32, 0x3a, 0x9f, 0xb8, 0xaa,
            0x4b, 0x1e, 0x5e, 0x4a, // MerkleRoot
            0x29, 0xab, 0x5f, 0x49, // Time
            0xff, 0xff, 0x00, 0x1d, // Bits
            0x00, 0x00, 0x00, 0x00, // Nonce placeholder
        ];

        let work = WorkUnit::new(&genesis_header, Target::max());
        let res = scan_nonces_scalar(&work, 2083236890, 10)
            .expect("Genesis block nonce 2083236893 should be found");

        assert_eq!(res.nonce, 2083236893);
        assert_eq!(
            hex::encode(res.hash),
            "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f"
        );
        assert!(work.target.meets_target(&res.hash));
    }
}
