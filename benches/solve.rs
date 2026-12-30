use gridlock::Clearing;
use std::time::{Duration, Instant};

const ROUNDS: usize = 51;

fn cycle() -> Clearing {
    let mut clearing = Clearing::new();
    for bank in ["A", "B", "C"] {
        clearing.open(bank, 0, 0).unwrap();
    }
    clearing.submit("ab", "A", "B", 400, 0).unwrap();
    clearing.submit("bc", "B", "C", 400, 0).unwrap();
    clearing.submit("ca", "C", "A", 400, 0).unwrap();
    clearing
}

fn offset_search() -> Clearing {
    let mut clearing = Clearing::new();
    clearing.open("A", 100, 0).unwrap();
    clearing.open("B", 0, 0).unwrap();
    clearing.open("C", 0, 0).unwrap();
    clearing.open("D", 0, 0).unwrap();
    clearing.submit("1", "A", "B", 100, 0).unwrap();
    clearing.submit("2", "B", "A", 60, 0).unwrap();
    clearing.submit("3", "A", "C", 100, 0).unwrap();
    clearing.submit("4", "C", "D", 50, 0).unwrap();
    clearing.submit("5", "D", "C", 50, 0).unwrap();
    clearing
}

fn percentile(samples: &mut [Duration], p: usize) -> Duration {
    samples.sort_unstable();
    samples[((samples.len() - 1) * p).div_ceil(100)]
}

fn measure(name: &str, build: fn() -> Clearing) {
    let mut samples = Vec::with_capacity(ROUNDS);
    let mut nodes = 0u64;
    let mut amount = 0u128;
    for _ in 0..ROUNDS {
        let mut clearing = build();
        let started = Instant::now();
        let report = clearing.resolve_with(100_000);
        samples.push(started.elapsed());
        assert!(report.complete);
        nodes = report.nodes;
        amount = report.amount;
    }
    let mut sorted = samples.clone();
    let p50 = percentile(&mut sorted, 50);
    let p99 = percentile(&mut sorted, 99);
    println!(
        "{name}: resolves_per_second_p50={:.0} latency_p50={:.3} us latency_p99={:.3} us nodes={nodes} settled_minor_units={amount}",
        1.0 / p50.as_secs_f64(),
        p50.as_secs_f64() * 1e6,
        p99.as_secs_f64() * 1e6,
    );
}

fn main() {
    println!("gridlock solver benchmark: rounds={ROUNDS} budget=100000 scope=in-memory deterministic fixtures");
    measure("full-cycle-shortcut", cycle);
    measure("offset-branch-and-bound", offset_search);
}
