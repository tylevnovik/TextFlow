//! Targeted profile for co-occurrence. Time the public API including word
//! interning, window aggregation, stable ordering and shared output strings.
//! Fixture construction, checksum and deallocation are outside the timer.
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::Instant,
};
use textflow_kernels::{Request, runtime, shared_statistics};

fn main() {
    let rounds = std::env::args()
        .nth(1)
        .map_or(3, |s| s.parse::<usize>().expect("number of trials"));
    assert!(rounds > 0);
    println!("workers\tvocabulary\tdocuments\tlength\twindow\trows\tchecksum\tmedian_ms");
    for (terms, size, n, width) in [
        (80, 1800, 96, 5),
        (240, 2000, 96, 32),
        (240, 700, 192, 128),
        (20000, 900, 48, 5),
        (20000, 4000, 96, 5),
        (2000, 1800, 72, 32),
    ] {
        let words = (0..terms).map(|i| format!("词项{i}")).collect::<Vec<_>>();
        let mut seed = 13290501u64;
        let docs = (0..size)
            .map(|i| {
                (
                    i.to_string(),
                    (0..n)
                        .map(|_| {
                            seed ^= seed << 13;
                            seed ^= seed >> 7;
                            seed ^= seed << 17;
                            words[seed as usize % terms].as_str()
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>();
        let mut times = Vec::new();
        let mut check = None;
        for _ in 0..rounds {
            let start = Instant::now();
            let (_, _, _, pairs) = shared_statistics(
                docs.iter()
                    .map(|(id, terms)| (id, None, terms.iter().copied())),
                Request {
                    cooccurrence: Some((width, 2)),
                    ..Default::default()
                },
            );
            times.push(start.elapsed());
            let mut hasher = DefaultHasher::new();
            pairs.hash(&mut hasher);
            let signature = (pairs.len(), hasher.finish());
            assert_eq!(*check.get_or_insert(signature), signature);
        }
        times.sort_unstable();
        let (rows, checksum) = check.unwrap();
        println!(
            "{}\t{terms}\t{size}\t{n}\t{width}\t{rows}\t{checksum:x}\t{:.3}",
            runtime::threads(),
            times[rounds / 2].as_secs_f64() * 1000.
        );
    }
}
