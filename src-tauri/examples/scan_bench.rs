//! Read-only benchmark for the scanner.
//!
//! Run normally for a full scan:
//! `cargo run --release --example scan_bench`
//!
//! Run with `--cancel` to cancel after 100 ms from another thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use void_lib::scanner::{KnownFolders, RealFs, scan_all};

fn main() {
    let cancel_mode = std::env::args().any(|argument| argument == "--cancel");
    let fs = RealFs;
    let known = KnownFolders::resolve();
    let cancel = Arc::new(AtomicBool::new(false));

    let canceller = cancel_mode.then(|| {
        let cancel = Arc::clone(&cancel);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            cancel.store(true, Ordering::SeqCst);
        })
    });

    let started = Instant::now();
    let result = scan_all(&fs, &known, &cancel, &|_| {});
    let elapsed = started.elapsed();

    if let Some(canceller) = canceller {
        let _ = canceller.join();
    }

    println!(
        "{:<16} {:>14} {:>10} {:>8} {:>8}",
        "category", "bytes", "files", "skipped", "ms"
    );
    for item in &result.items {
        println!(
            "{:<16} {:>14} {:>10} {:>8} {:>8}",
            item.category_id, item.bytes, item.files, item.skipped, item.duration_ms
        );
    }

    let total_files: u64 = result.items.iter().map(|item| item.files).sum();
    let total_skipped: u64 = result.items.iter().map(|item| item.skipped).sum();
    println!(
        "{:<16} {:>14} {:>10} {:>8} {:>8}",
        "TOTAL",
        result.total_bytes,
        total_files,
        total_skipped,
        elapsed.as_millis()
    );
    println!("cancelled: {}", result.cancelled);
}
