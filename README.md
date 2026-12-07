<p align="center">
  <img src="banner.svg" alt="GRIDLOCK — liquidity-saving RTGS settlement" width="100%">
</p>

# GRIDLOCK

**A queued RTGS clearing engine with deterministic liquidity-saving offset.**

Gridlock evaluates queued payments as a simultaneous batch. A bank can receive funds inside the batch and reuse them to send another payment, allowing cycles to settle even when no participant has enough liquidity to go first in gross sequence.

Amounts are integer minor units (`u64`). A batch settles completely or not at all.

## Settlement model

Each bank has a position and a credit line. Available liquidity is constrained by:

```text
position + received − sent >= −credit_line
```

A payment consists of an id, sender, receiver, amount, and priority. Each sender's queue is ordered by `(priority, submission)`, where priority 0 is most urgent. A candidate batch may include only a prefix of each sender's queue; a later payment cannot bypass an earlier one from that sender. Partial fills are not supported.

## Deterministic objective

Among feasible batches, Gridlock selects:

1. The greatest total settled amount.
2. Then the greatest number of payments.
3. Then the lexicographically smallest id list in submission order.

The search uses branch-and-bound over queue prefixes and is exponential in the worst case. `resolve` has a node budget (default one million). If the budget is exhausted, the result is incomplete and **no state is written**: queued payments and bank positions remain unchanged. Increase the budget and retry; an unproven batch is never settled.

If all queued payments already fit into one batch, that batch is optimal and no search is needed.

## Example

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

## Script interface

Run included scenarios:

```sh
cargo run -- scenarios/cycle.txt
cargo run -- scenarios/offset.txt
cargo run -- scenarios/fifo.txt
```

Commands:

```text
open NAME BALANCE CREDIT_LIMIT
pay ID SENDER RECEIVER AMOUNT [PRIORITY]
cancel ID
inject NAME AMOUNT
resolve [BUDGET]
show
```

Names and ids are tokens containing `A-Z a-z 0-9 . _ - :`, from 1 to 64 bytes.

## State transitions

Settlement preserves the sum of all bank positions. `cancel` removes a queued payment; `inject` adds central-bank funds. Neither operation rewrites an already settled payment. Payment ids are never reused.

## Operating boundary

Gridlock is a single-threaded clearing component. It is not a network server, ISO 20022 implementation, multi-currency engine, general ledger, or full RTGS platform. It does not model clocks, credit-line interest, partial settlement, or a gridlock auction.

## Verification

```bash
cargo test
```

No runtime dependencies.

## License

MIT. Copyright 2026 vantacorehq.
