//! SpreadMine Engine - Native SHA-256d Mining Engine
//!
//! This crate provides a high-performance SHA-256d implementation optimized for
//! Bitcoin mining with Intel SHA-NI hardware acceleration support.
//!
//! Key features:
//! - SHA-256d double hashing for 80-byte block headers
//! - Midstate optimization (pre-compute first 64 bytes)
//! - Dual-nonce SIMD processing for 2x throughput
//! - CPU feature detection (SHA-NI, AVX2, SSE4.1, SSSE3)
//! - Bitcoin test vector validation (genesis block)

#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "std")]
extern crate std;

pub mod cpu_features;
pub mod midstate;
pub mod sha256d;
pub mod target;

#[cfg(feature = "std")]
pub use cpu_features::{CpuFeatures, ImplementationTier};
#[cfg(feature = "std")]
pub use midstate::{compute_midstate, Midstate};
#[cfg(feature = "std")]
pub use sha256d::{
    scan_nonces_scalar, sha256_compress_sha_ni, sha256_compress_words, sha256d,
    sha256d_midstate_sha_ni, sha256d_midstate_words, sha256d_verify_genesis, HashResult,
    MiningEngine, WorkUnit, SHA256_IV,
};
#[cfg(feature = "std")]
pub use target::Target;
