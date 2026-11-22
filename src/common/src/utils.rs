//! Utility functions for SpreadMine

use bitcoin::pow::CompactTarget;
use bitcoin::pow::Target;
use bitcoin::BlockHash;
use hex;
use std::str::FromStr;

/// Convert bytes to hex string
pub fn bytes_to_hex(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

/// Convert hex string to bytes
pub fn hex_to_bytes(hex_str: &str) -> Result<Vec<u8>, hex::FromHexError> {
    hex::decode(hex_str)
}

/// Reverse bytes (for endianness conversion)
pub fn reverse_bytes(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().rev().copied().collect()
}

/// Parse a BlockHash from hex string
pub fn parse_block_hash(hex_str: &str) -> Result<BlockHash, Box<dyn std::error::Error>> {
    let bytes = hex::decode(hex_str)?;
    BlockHash::from_str(&hex::encode(&bytes))
        .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as Box<dyn std::error::Error>)
}

/// Format a BlockHash as hex string (big-endian)
pub fn format_block_hash(hash: &BlockHash) -> String {
    hash.to_string()
}

/// Calculate target from nbits (compact target)
pub fn target_from_nbits(nbits: u32) -> Vec<u8> {
    let compact = CompactTarget::from_consensus(nbits);
    let target = Target::from_compact(compact);
    target.to_be_bytes().to_vec()
}

/// Parse a BlockHash from hex string using FromStr
pub fn parse_block_hash_str(hex_str: &str) -> Result<BlockHash, <BlockHash as FromStr>::Err> {
    BlockHash::from_str(hex_str)
}

/// Format hashrate as human-readable string
pub fn format_hashrate(hashes_per_sec: f64) -> String {
    const UNITS: &[&str] = &["H/s", "KH/s", "MH/s", "GH/s", "TH/s", "PH/s", "EH/s"];
    let mut rate = hashes_per_sec;
    let mut unit_idx = 0;

    while rate >= 1000.0 && unit_idx < UNITS.len() - 1 {
        rate /= 1000.0;
        unit_idx += 1;
    }

    format!("{:.2} {}", rate, UNITS[unit_idx])
}

/// Format difficulty as human-readable string
pub fn format_difficulty(difficulty: f64) -> String {
    if difficulty >= 1_000_000_000_000.0 {
        format!("{:.2} T", difficulty / 1_000_000_000_000.0)
    } else if difficulty >= 1_000_000_000.0 {
        format!("{:.2} G", difficulty / 1_000_000_000.0)
    } else if difficulty >= 1_000_000.0 {
        format!("{:.2} M", difficulty / 1_000_000.0)
    } else if difficulty >= 1_000.0 {
        format!("{:.2} K", difficulty / 1_000.0)
    } else {
        format!("{:.2}", difficulty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_hashrate() {
        assert_eq!(format_hashrate(500.0), "500.00 H/s");
        assert_eq!(format_hashrate(1500.0), "1.50 KH/s");
        assert_eq!(format_hashrate(2_500_000.0), "2.50 MH/s");
        assert_eq!(format_hashrate(3_500_000_000.0), "3.50 GH/s");
    }

    #[test]
    fn test_format_difficulty() {
        assert_eq!(format_difficulty(500.0), "500.00");
        assert_eq!(format_difficulty(1500.0), "1.50 K");
        assert_eq!(format_difficulty(2_500_000.0), "2.50 M");
        assert_eq!(format_difficulty(3_500_000_000.0), "3.50 G");
        assert_eq!(format_difficulty(4_500_000_000_000.0), "4.50 T");
    }

    #[test]
    fn test_reverse_bytes() {
        assert_eq!(reverse_bytes(&[1, 2, 3, 4]), vec![4, 3, 2, 1]);
        assert_eq!(reverse_bytes(&[]), Vec::<u8>::new());
    }
}
