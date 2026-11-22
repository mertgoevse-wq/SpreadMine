//! SpreadMine Stratum - Stratum V1/V2 Mining Protocol
//!
//! Implements the Stratum mining protocol for communication with mining pools.

#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "std")]
extern crate std;

pub mod client;
pub mod optimizer;
pub mod protocol;
pub mod server;
