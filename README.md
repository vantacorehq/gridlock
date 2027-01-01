# GRIDLOCK

[![CI](https://github.com/vantacorehq/gridlock/actions/workflows/ci.yml/badge.svg)](https://github.com/vantacorehq/gridlock/actions/workflows/ci.yml) ![Rust](https://img.shields.io/badge/Rust-2021-DEA584?logo=rust&logoColor=white) ![License: MIT](https://img.shields.io/badge/License-MIT-8A7BDA)

<p align="center">
  <img src="docs/architecture.svg" alt="RTGS liquidity-saving settlement" width="100%">
</p>
A deterministic queued-clearing engine for liquidity-saving batch settlement.

Gridlock evaluates queued payments as a simultaneous batch. Funds received inside a candidate batch can be reused to fund another payment, allowing cycles to settle even when no participant has enough liquidity to send first in gross sequence.

Amounts use integer minor units (`u64`). A batch either settles completely or leaves the state unchanged.

## Settlement model

Each bank has a position and a credit line. A candidate batch is feasible when every bank satisfies:

```text
position + received - sent >= -credit_line
```

Each payment has an id, sender, receiver, amount, and priority. A sender's queue is ordered by `(priority, submission)`, with priority 0 most urgent. A batch may include only a prefix of each sender's queue; later payments cannot bypass earlier payments from the same sender. Partial fills are not supported.

## Deterministic selection

Among feasible batches, Gridlock selects:

1. The greatest total settled amount.
2. Then the greatest number of payments.
3. Then the lexicographically smallest id list in submission order.

Search uses branch-and-bound over queue prefixes and is exponential in the worst case. `resolve` has a node budget (one million by default). If the budget is exhausted, the result is incomplete and **no state is written**. Increase the budget and retry; an unproven batch is never settled.

If all queued payments fit in one batch, that batch is optimal and no search is needed.

## Rust example

```rust
let mut clearing = gridlock::Clearing::new();

clearing.open("A", 0, 0)?;
clearing.open("B", 0, 0)?;
clearing.open("C", 0, 0)?;

clearing.submit("1", "A", "B", 400, 0)?;
clearing.submit("2", "B", "C", 400, 0)?;
clearing.submit("3", "C", "A", 400, 0)?;

let report = clearing.resolve();
assert!(report.complete);
assert_eq!(report.amount, 1200);
assert_eq!(clearing.position("A")?, 0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Scenario runner

Run the included scenarios:

```sh
cargo run -- scenarios/cycle.txt
cargo run -- scenarios/offset.txt
cargo run -- scenarios/fifo.txt
```

The command language supports:

```text
open NAME BALANCE CREDIT_LIMIT
pay ID SENDER RECEIVER AMOUNT [PRIORITY]
cancel ID
cancel-many ID [ID ...]
inject NAME AMOUNT
resolve [BUDGET]
show
```

Names and ids are 1–64 byte tokens containing letters, digits, `. _ - :`.

## State invariants and scope

Settlement preserves the sum of all bank positions. `cancel` removes one queued payment. `cancel-many` atomically removes several queued payments; if any id is missing or no longer queued, nothing is removed. Duplicate ids are treated as one request. `inject` adds central-bank funds. Payment ids are never reused.

Gridlock is a single-threaded clearing component. It is not a network server, ISO 20022 implementation, multi-currency engine, general ledger, or complete RTGS platform. It does not model clocks, credit-line interest, partial settlement, or a gridlock auction.

## Verification

```bash
cargo test
cargo bench --bench solve
```

No runtime dependencies. The benchmark measures the full-cycle shortcut and offset branch-and-bound path over 51 deterministic rounds, reporting nearest-rank p50/p99 resolution latency over 51 rounds, resolutions per second, and explored nodes (p99 is the maximum sample, not a production SLO estimate). CI archives release measurements from Ubuntu; the fixture is in-memory and does not represent network or settlement-system I/O.

## License

MIT. Copyright 2026 vantacorehq.
