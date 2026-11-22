use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use spreadmine_engine::sha256d::{scan_nonces_scalar, WorkUnit};
use spreadmine_engine::target::Target;

fn run_thread_benchmark(threads: usize, duration: Duration, work: &WorkUnit) -> (u64, f64) {
    let running = Arc::new(AtomicBool::new(true));
    let total_hashes = Arc::new(AtomicU64::new(0));
    let mut handles = Vec::with_capacity(threads);

    let batch_size = 50_000u32;
    let start_time = Instant::now();

    for thread_idx in 0..threads {
        let running_clone = running.clone();
        let total_hashes_clone = total_hashes.clone();
        let work_clone = work.clone();

        let handle = thread::spawn(move || {
            let mut nonce = (thread_idx as u32).wrapping_mul(100_000_000);
            let mut local_hashes = 0u64;

            while running_clone.load(Ordering::Relaxed) {
                let _ = scan_nonces_scalar(&work_clone, nonce, batch_size);
                local_hashes += batch_size as u64;
                nonce = nonce.wrapping_add(batch_size);
            }

            total_hashes_clone.fetch_add(local_hashes, Ordering::Relaxed);
        });

        handles.push(handle);
    }

    thread::sleep(duration);
    running.store(false, Ordering::Relaxed);

    for handle in handles {
        handle.join().unwrap();
    }

    let elapsed = start_time.elapsed().as_secs_f64();
    let hashes = total_hashes.load(Ordering::Relaxed);
    let hash_rate = (hashes as f64) / elapsed;

    (hashes, hash_rate)
}

fn main() {
    println!("============================================================");
    println!("        SpreadMine SHA-256d Engine Throughput Benchmark     ");
    println!("============================================================");

    let logical_cpus = std::thread::available_parallelism()
        .map(|p| p.get())
        .unwrap_or(8);
    println!("Logical Threads: {}", logical_cpus);
    println!("------------------------------------------------------------");

    // Standard 80-byte Bitcoin test header
    let header: [u8; 80] = [
        0x01, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x3b, 0xa3, 0xed, 0xfd, 0x7a, 0x7b, 0x12, 0xb2, 0x7a, 0xc7, 0x2c, 0x3e,
        0x67, 0x76, 0x8f, 0x61, 0x7f, 0xc8, 0x1b, 0xc3, 0x88, 0x8a, 0x51, 0x32,
        0x3a, 0x9f, 0xb8, 0xaa, 0x4b, 0x1e, 0x5e, 0x4a,
        0x29, 0xab, 0x5f, 0x49,
        0xff, 0xff, 0x00, 0x1d,
        0x1d, 0xac, 0x2b, 0x7c,
    ];

    // Minimal target so that scanning runs continuously without early exit
    let target = Target::from_bytes([0u8; 32]);
    let work = WorkUnit::new(&header, target);

    let test_configs = vec![1, 2, 4, 8, logical_cpus];
    let duration = Duration::from_secs(2);

    println!("{:<12} | {:<16} | {:<16} | {:<12}", "Threads", "Total Hashes", "kH/s", "MH/s");
    println!("------------------------------------------------------------");

    let mut deduplicated_configs = Vec::new();
    for cfg in test_configs {
        if !deduplicated_configs.contains(&cfg) && cfg <= logical_cpus {
            deduplicated_configs.push(cfg);
        }
    }
    if !deduplicated_configs.contains(&logical_cpus) {
        deduplicated_configs.push(logical_cpus);
    }
    deduplicated_configs.sort();

    for threads in deduplicated_configs {
        print!("{:<12} | ", format!("{} Threads", threads));
        let (hashes, rate) = run_thread_benchmark(threads, duration, &work);
        let khs = rate / 1_000.0;
        let mhs = rate / 1_000_000.0;
        println!("{:<16} | {:<16.2} | {:<12.3}", hashes, khs, mhs);
    }

    println!("============================================================");
    println!("Benchmark completed successfully.");
}
