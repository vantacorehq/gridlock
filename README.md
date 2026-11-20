![gridlock](banner.svg)

# gridlock

Queued RTGS with an exact liquidity-saving offset. Amounts are minor units (`u64`). One batch settles, or nothing in it does.

`mxmsg` parses the payment. `folio` books the posting. This crate answers the question those two do not: which queued payments can move together when no bank has the cash to go first.

Clearing houses, RTGS operators and correspondent banks pay for this step. It is the intraday offset, not a demo ledger.

## Rule

Banks are opened with a position and a credit line. Liquidity is `position + credit line`. It is never left negative.

A payment is `(id, sender, receiver, amount, priority)`. Priority `0` is more urgent than `1`. Each sender has a queue ordered by `(priority, submission)`. A batch may take only a **prefix** of that queue. A later payment cannot jump an earlier one from the same sender. There is no partial fill.

The batch is simultaneous. For every bank:

```
position + received − sent  ≥  −credit line
```

Gross settlement is the special case where each payment also has to stand alone, in queue order. A cycle or a bilateral net usually fails that test and passes this one. Money is reused inside the batch without a sequence.

Among feasible batches the choice is:

1. largest settled amount
2. then most payments
3. then the lexicographically smallest id list, in submission order

The search is branch-and-bound over the prefixes. It is exponential. `resolve` uses a node budget (`DEFAULT_BUDGET`, one million). If the budget runs out, **nothing is written**: the queue and the positions stay as they were. Raise the budget and call again. An unproven batch is not settled.

If every queued payment already fits as one batch, that batch is optimal and no search is run.

Settling does not change the sum of positions. Cancel drops a queued payment. Inject adds central-bank funds. Neither rewrites a settled payment. Payment ids are never reused.

## What it is not

Not a server, not ISO 20022, not multi-currency, not a general ledger. No clock, no interest on the credit line, no partial settlement, no gridlock auction. One thread: a `Clearing` is not safe to share without an external lock.

## API

```rust
let mut c = gridlock::Clearing::new();
c.open("A", 0, 0)?;
c.open("B", 0, 0)?;
c.open("C", 0, 0)?;
c.submit("1", "A", "B", 400, 0)?;
c.submit("2", "B", "C", 400, 0)?;
c.submit("3", "C", "A", 400, 0)?;
let report = c.resolve();
assert!(report.complete);
assert_eq!(report.amount, 1200);
assert_eq!(c.position("A")?, 0);
```

Names and ids are tokens: `A-Z a-z 0-9 . _ - :`, 1 to 64 bytes.

## Script

```sh
cargo run -- scenarios/cycle.txt
cargo run -- scenarios/offset.txt
cargo run -- scenarios/fifo.txt
```

```
open NAME BALANCE CREDIT_LIMIT
pay ID SENDER RECEIVER AMOUNT [PRIORITY]
cancel ID
inject NAME AMOUNT
resolve [BUDGET]
show
```

## Build

```sh
cargo test
```

No dependencies.

## License

MIT. Copyright 2026 vantacorehq.
