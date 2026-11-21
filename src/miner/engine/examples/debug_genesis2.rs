use sha2::{Digest, Sha256};

// Also test with the bitcoin crate's BlockHash
fn main() {
    // Test with bitcoin crate's Block type
    use bitcoin::block::Header;
    use bitcoin::consensus::encode::serialize;

    // Build a header manually using bitcoin crate types
    let header = Header {
        version: bitcoin::block::Version::ONE,
        prev_blockhash: bitcoin::BlockHash::from_raw_hash(
            bitcoin::hashes::Hash::from_slice(&[0u8; 32]).unwrap(),
        ),
        merkle_root: bitcoin::TxMerkleNode::from_raw_hash(
            bitcoin::hashes::Hash::from_slice(
                &hex::decode("4a5e1e4baab89f3a32518a88c31bc87f618f76673e2cc77ab2127b7afdeda33b")
                    .unwrap(),
            )
            .unwrap(),
        ),
        time: 1231006505,
        bits: bitcoin::CompactTarget::from_consensus(0x1d00ffff),
        nonce: 2083236893,
    };

    let serialized = serialize(&header);
    println!("Serialized header length: {}", serialized.len());
    println!("Serialized header: {}", hex::encode(&serialized));

    let first = Sha256::digest(&serialized);
    let second = Sha256::digest(first);
    let hash: [u8; 32] = second.into();

    println!("Computed hash: {}", hex::encode(hash));
    println!(
        "Reversed:      {}",
        hex::encode(hash.iter().rev().copied().collect::<Vec<_>>())
    );

    // What does bitcoin crate say the block hash is?
    let block_hash = header.block_hash();
    println!("Bitcoin crate block_hash: {}", block_hash);
}
