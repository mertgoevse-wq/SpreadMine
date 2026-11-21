//! SpreadMine Wallet - HD Wallet Management (BIP-32/39/44/84)
//!
//! Implements hierarchical deterministic wallet for Bitcoin mining rewards.

#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "std")]
extern crate std;

pub mod bip39;
pub mod bip44;
pub mod bip84;
pub mod hd;
