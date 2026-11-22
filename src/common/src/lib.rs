//! SpreadMine Common - Shared Types and Utilities
//!
//! Common types, error handling, and utilities used across all crates.

#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "std")]
extern crate std;

pub mod error;
pub mod types;
pub mod utils;
