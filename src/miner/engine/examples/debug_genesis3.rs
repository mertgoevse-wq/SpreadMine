use bitcoin::block::Header;
use bitcoin::consensus::encode::serialize;
use sha2::{Digest, Sha256};

fn main() {
    // Test: pass merkle root in LITTLE-ENDIAN (wire format) to bitcoin crate
    let merkle_le =
        hex::decode("3ba3edfd7a7b12b27ac72c3e67768f617fc81bc3888a51323a9fb8aa4b1e5e4a").unwrap();

    let header = Header {
        version: bitcoin::block::Version::ONE,
        prev_blockhash: bitcoin::BlockHash::from_raw_hash(
            bitcoin::hashes::Hash::from_slice(&[0u8; 32]).unwrap(),
        ),
        merkle_root: bitcoin::TxMerkleNode::from_raw_hash(
            bitcoin::hashes::Hash::from_slice(&merkle_le).unwrap(),
        ),
        time: 1231006505,
        bits: bitcoin::CompactTarget::from_consensus(0x1d00ffff),
        nonce: 2083236893,
    };

    let serialized = serialize(&header);
    println!("Serialized header: {}", hex::encode(&serialized));

    let first = Sha256::digest(&serialized);
    let second = Sha256::digest(first);
    let hash: [u8; 32] = second.into();

    println!("Computed hash: {}", hex::encode(hash));
    println!(
        "Reversed:      {}",
        hex::encode(hash.iter().rev().copied().collect::<Vec<_>>())
    );

    let block_hash = header.block_hash();
    println!("Bitcoin crate block_hash: {}", block_hash);
}
