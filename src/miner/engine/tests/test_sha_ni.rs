use spreadmine_engine::cpu_features::{CpuFeatures, ImplementationTier};
use spreadmine_engine::sha256d::{
    sha256_compress_words, sha256d_midstate_words, MiningEngine,
};
use spreadmine_engine::target::Target;
use spreadmine_engine::{Midstate, WorkUnit, SHA256_IV};

#[test]
fn test_cpu_sha_ni_detected_on_host() {
    let features = CpuFeatures::detect();
    #[cfg(target_arch = "x86_64")]
    {
        // On Intel Core i5-1245U Alder Lake, SHA-NI is natively supported
        println!("Host CPU SHA-NI support: {}", features.sha_ni);
        assert!(
            features.sha_ni,
            "Host CPU must support Intel SHA-NI hardware acceleration"
        );
        assert_eq!(features.best_tier(), ImplementationTier::ShaNi);
    }
}

#[test]
fn test_sha_ni_compress_matches_scalar() {
    let mut state_scalar = SHA256_IV;
    let mut state_sha_ni = SHA256_IV;

    let mut w_block = [0u32; 16];
    for (i, item) in w_block.iter_mut().enumerate() {
        *item = 0x12345678u32.wrapping_mul((i as u32) + 1);
    }

    sha256_compress_words(&mut state_scalar, &w_block);

    // Call SHA-NI hardware compressed version
    spreadmine_engine::sha256d::sha256_compress_sha_ni(&mut state_sha_ni, &w_block);

    assert_eq!(
        state_sha_ni, state_scalar,
        "SHA-NI block compression must produce bit-exact output identical to scalar reference"
    );
}

#[test]
fn test_sha_ni_midstate_matches_scalar() {
    let midstate = Midstate {
        state: [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ],
    };

    let mut w_block2 = [0u32; 16];
    w_block2[0] = 0x364b6320;
    w_block2[1] = 0x1d00ffff;
    w_block2[2] = 0x12345678; // nonce
    w_block2[3] = 0x00000000;
    w_block2[4] = 0x80000000;
    w_block2[15] = 0x00000280;

    let hash_scalar = sha256d_midstate_words(&midstate, &w_block2);
    let hash_sha_ni = spreadmine_engine::sha256d::sha256d_midstate_sha_ni(&midstate, &w_block2);

    assert_eq!(
        hash_sha_ni, hash_scalar,
        "SHA-NI midstate SHA-256d must produce bit-exact output identical to scalar reference"
    );
}

#[test]
fn test_mining_engine_sha_ni_scan_finds_share() {
    let header: [u8; 80] = [
        0x01, 0x00, 0x00, 0x00, // Version
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, // PrevHash
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, // MerkleRoot
        0x11, 0x22, 0x33, 0x44, // Time
        0xff, 0xff, 0x00, 0x1d, // Bits
        0x00, 0x00, 0x00, 0x00, // Nonce
    ];

    // Easy share target (first byte 0x00, second 0xff)
    let target = Target::from_bytes([
        0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff,
    ]);

    let work = WorkUnit::new(&header, target);

    let engine_scalar = MiningEngine::with_tier(ImplementationTier::Scalar);
    let engine_sha_ni = MiningEngine::with_tier(ImplementationTier::ShaNi);

    let res_scalar = engine_scalar.scan(&work, 0, 5000);
    let res_sha_ni = engine_sha_ni.scan(&work, 0, 5000);

    assert!(res_scalar.is_some(), "Scalar engine should find share");
    assert!(res_sha_ni.is_some(), "SHA-NI engine should find share");

    let scalar = res_scalar.unwrap();
    let sha_ni = res_sha_ni.unwrap();

    assert_eq!(
        sha_ni.nonce, scalar.nonce,
        "SHA-NI engine must find the exact same winning nonce"
    );
    assert_eq!(
        sha_ni.hash, scalar.hash,
        "SHA-NI engine must produce the exact same winning hash"
    );
    assert_eq!(
        sha_ni.hashes_computed, scalar.hashes_computed,
        "Hash counts must match"
    );
}

#[test]
fn test_genesis_block_mining_scan() {
    let genesis_header: [u8; 80] = [
        0x01, 0x00, 0x00, 0x00, // Version: 1
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // PrevHash
        0x3b, 0xa3, 0xed, 0xfd, 0x7a, 0x7b, 0x12, 0xb2, 0x7a, 0xc7, 0x2c, 0x3e,
        0x67, 0x76, 0x8f, 0x61, 0x7f, 0xc8, 0x1b, 0xc3, 0x88, 0x8a, 0x51, 0x32,
        0x3a, 0x9f, 0xb8, 0xaa, 0x4b, 0x1e, 0x5e, 0x4a, // MerkleRoot
        0x29, 0xab, 0x5f, 0x49, // Time
        0xff, 0xff, 0x00, 0x1d, // Bits
        0x00, 0x00, 0x00, 0x00, // Nonce placeholder
    ];

    let work = WorkUnit::new(&genesis_header, Target::max());
    let engine = MiningEngine::with_tier(ImplementationTier::ShaNi);
    let res = engine
        .scan(&work, 2083236890, 10)
        .expect("SHA-NI engine should find genesis nonce 2083236893");

    assert_eq!(res.nonce, 2083236893);
    assert_eq!(
        hex::encode(res.hash),
        "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f"
    );
    assert!(work.target.meets_target(&res.hash));
}
