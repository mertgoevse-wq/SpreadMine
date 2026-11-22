//! SpreadMine Optimization - Adaptive Performance Optimization
//!
//! CPU topology awareness, P/E-core scheduling, thermal management for mining.

#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "std")]
extern crate std;

pub mod scheduler;
pub mod thermal;
pub mod topology;
