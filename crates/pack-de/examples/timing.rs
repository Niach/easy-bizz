//! What the profiles cost: embedded bytes, time to build each validator, time per
//! document.
//!
//! `cargo run --release -p pack-de --example timing`

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ROUNDS: u32 = 5;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn xml_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .expect("fixture directory")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "xml"))
        .collect();
    files.sort();
    files
}

fn main() {
    let pack = pack_de::pack();
    let auto = pack.auto_validator();
    println!("| profile | embedded | build | documents | median | slowest |");
    println!("|---|---:|---:|---:|---:|---:|");
    for profile in &pack.profiles {
        let bytes: usize = pack_de::files_under(&format!("{}/", profile.dir))
            .map(|(_, b)| b.len())
            .sum();
        let start = Instant::now();
        auto.validator(&profile.id).expect("profile");
        let build = start.elapsed();

        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = match profile.id.strip_prefix("factur-x-1.10.0-") {
            Some(name) => root
                .join("../einvoice/tests/fixtures/easy-bizz/zugferd")
                .join(name),
            None => root.join("fixtures/kosit-testsuite/standard"),
        };
        let mut times: Vec<Duration> = xml_files(&dir)
            .iter()
            .map(|path| {
                let document = std::fs::read(path).expect("fixture");
                let start = Instant::now();
                for _ in 0..ROUNDS {
                    std::hint::black_box(auto.validate(&document));
                }
                start.elapsed() / ROUNDS
            })
            .collect();
        times.sort_unstable();
        println!(
            "| {} | {:.1} MB | {:.0} ms | {} | {:.1} ms | {:.1} ms |",
            profile.id,
            bytes as f64 / 1e6,
            ms(build),
            times.len(),
            ms(times[times.len() / 2]),
            ms(times[times.len() - 1]),
        );
    }
}
