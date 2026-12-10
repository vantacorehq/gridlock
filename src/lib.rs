//! Queued real-time gross settlement with an exact liquidity-saving offset.
//!
//! Amounts are minor units. A payment is either settled in full or left
//! queued. See the crate README for the batch rule.

mod solve;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Default node budget for [`Clearing::resolve`]. One million is enough for
/// the queues an intraday offset cycle actually sees (tens of banks, short
/// prefixes). Raise it with [`Clearing::resolve_with`] when it is not.
pub const DEFAULT_BUDGET: u64 = 1_000_000;

/// Why a mutation was refused. A refused call changes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Empty, too long, or not a token (`A-Z a-z 0-9 . _ - :`, 1 to 64 bytes).
    BadName,
    /// This participant is already open.
    DuplicateParticipant,
    /// No participant by that name.
    UnknownParticipant,
    /// Sender and receiver are the same bank.
    SameParty,
    /// Amount was zero.
    ZeroAmount,
    /// This payment id was already submitted, settled, or cancelled.
    DuplicatePayment,
    /// Cancel target is unknown or already settled.
    NotQueued,
    /// Opening balance is below `-credit_limit`, arithmetic overflows, or a counter is exhausted.
    Limit,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::BadName => "bad name",
            Error::DuplicateParticipant => "duplicate participant",
            Error::UnknownParticipant => "unknown participant",
            Error::SameParty => "sender and receiver are the same",
            Error::ZeroAmount => "amount is zero",
            Error::DuplicatePayment => "duplicate payment id",
            Error::NotQueued => "payment is not queued",
            Error::Limit => "balance, arithmetic, or sequence limit exceeded",
        })
    }
}

impl std::error::Error for Error {}

/// One payment instruction. Not a message, not a posting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payment {
    pub id: String,
    pub sender: String,
    pub receiver: String,
    pub amount: u64,
    pub priority: u8,
}

/// A payment that cleared in some batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settlement {
    pub batch: u64,
    pub payment: Payment,
}

/// Result of one offset attempt.
///
/// `complete` means the batch is the optimum under the rule in the README.
/// If it is false, nothing was settled: the queue and the positions are
/// unchanged, and the call should be repeated with a larger budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// `0` when nothing settled. Otherwise the batch number, starting at 1.
    pub batch: u64,
    pub settled: Vec<String>,
    pub amount: u128,
    pub nodes: u64,
    pub complete: bool,
}

#[derive(Clone, Debug)]
struct Slot {
    payment: Payment,
    seq: u64,
}

/// One currency, one thread, in memory.
///
/// Balances move only when a proven batch settles, or when funds are injected.
/// The sum of positions is unchanged by [`Clearing::resolve`].
#[derive(Clone, Debug)]
pub struct Clearing {
    names: Vec<String>,
    index: BTreeMap<String, usize>,
    position: Vec<i128>,
    limit: Vec<u64>,
    queue: Vec<Slot>,
    settled: Vec<Settlement>,
    seen: BTreeSet<String>,
    next_seq: u64,
    next_batch: u64,
}

fn incomplete_report(nodes: u64) -> Report {
    Report {
        batch: 0,
        settled: Vec::new(),
        amount: 0,
        nodes,
        complete: false,
    }
}

impl Default for Clearing {
    fn default() -> Self {
        Self::new()
    }
}

impl Clearing {
    pub fn new() -> Self {
        Self {
            names: Vec::new(),
            index: BTreeMap::new(),
            position: Vec::new(),
            limit: Vec::new(),
            queue: Vec::new(),
            settled: Vec::new(),
            seen: BTreeSet::new(),
            next_seq: 1,
            next_batch: 1,
        }
    }

    /// Open a bank. `balance` may be negative down to `-credit_limit`.
    pub fn open(&mut self, name: &str, balance: i64, credit_limit: u64) -> Result<(), Error> {
        check_token(name)?;
        if self.index.contains_key(name) {
            return Err(Error::DuplicateParticipant);
        }
        let position = i128::from(balance);
        let room = (credit_limit as i128)
            .checked_add(position)
            .ok_or(Error::Limit)?;
        if room < 0 {
            return Err(Error::Limit);
        }
        let id = self.names.len();
        self.names.push(name.to_string());
        self.index.insert(name.to_string(), id);
        self.position.push(position);
        self.limit.push(credit_limit);
        Ok(())
    }

    /// Queue a payment. `priority` 0 is settled ahead of a higher number from
    /// the same sender. Same priority keeps submission order.
    pub fn submit(
        &mut self,
        id: &str,
        sender: &str,
        receiver: &str,
        amount: u64,
        priority: u8,
    ) -> Result<(), Error> {
        check_token(id)?;
        if self.seen.contains(id) {
            return Err(Error::DuplicatePayment);
        }
        if amount == 0 {
            return Err(Error::ZeroAmount);
        }
        let s = self.lookup(sender)?;
        let r = self.lookup(receiver)?;
        if s == r {
            return Err(Error::SameParty);
        }
        let next_seq = self.next_seq.checked_add(1).ok_or(Error::Limit)?;
        self.seen.insert(id.to_string());
        self.queue.push(Slot {
            payment: Payment {
                id: id.to_string(),
                sender: sender.to_string(),
                receiver: receiver.to_string(),
                amount,
                priority,
            },
            seq: self.next_seq,
        });
        self.next_seq = next_seq;
        Ok(())
    }

    /// Drop a queued payment. Settled payments stay settled. The id is not reused.
    pub fn cancel(&mut self, id: &str) -> Result<(), Error> {
        let Some(pos) = self.queue.iter().position(|s| s.payment.id == id) else {
            return Err(Error::NotQueued);
        };
        self.queue.remove(pos);
        Ok(())
    }

    /// Cancel several queued payments atomically.
    ///
    /// Every requested id must still be queued. If any id is unknown or already
    /// settled/cancelled, the operation returns `Error::NotQueued` and
    /// leaves the entire queue unchanged. Duplicate ids in the input are
    /// treated as one request.
    pub fn cancel_many<'a>(
        &mut self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<usize, Error> {
        let ids: BTreeSet<&str> = ids.into_iter().collect();
        let queued: BTreeSet<&str> = self
            .queue
            .iter()
            .map(|slot| slot.payment.id.as_str())
            .collect();
        if !ids.is_subset(&queued) {
            return Err(Error::NotQueued);
        }
        let before = self.queue.len();
        self.queue
            .retain(|slot| !ids.contains(slot.payment.id.as_str()));
        Ok(before - self.queue.len())
    }

    /// Central-bank funds. Increases the position. Does not raise the credit line.
    pub fn inject(&mut self, name: &str, amount: u64) -> Result<(), Error> {
        if amount == 0 {
            return Err(Error::ZeroAmount);
        }
        let id = self.lookup(name)?;
        let next = self.position[id]
            .checked_add(i128::from(amount))
            .ok_or(Error::Limit)?;
        next.checked_add(i128::from(self.limit[id]))
            .ok_or(Error::Limit)?;
        self.position[id] = next;
        Ok(())
    }

    pub fn resolve(&mut self) -> Report {
        self.resolve_with(DEFAULT_BUDGET)
    }

    /// Settle the optimum batch, or settle nothing if the budget is exhausted or arithmetic cannot be represented.
    pub fn resolve_with(&mut self, budget: u64) -> Report {
        let n = self.names.len();
        let Some(avail) = self
            .position
            .iter()
            .zip(&self.limit)
            .map(|(&position, &limit)| position.checked_add(i128::from(limit)))
            .collect::<Option<Vec<_>>>()
        else {
            return incomplete_report(0);
        };
        let pays: Vec<solve::InPay<'_>> = self
            .queue
            .iter()
            .map(|s| solve::InPay {
                id: s.payment.id.as_str(),
                sender: self.index[&s.payment.sender],
                receiver: self.index[&s.payment.receiver],
                amount: s.payment.amount,
                priority: s.payment.priority,
                seq: s.seq,
            })
            .collect();
        let solved = solve::solve(n, &avail, &pays, budget);
        if !solved.complete {
            return Report {
                batch: 0,
                settled: Vec::new(),
                amount: 0,
                nodes: solved.nodes,
                complete: false,
            };
        }

        // Aggregate each participant's net flow before applying it. Applying
        // transfers one by one can overflow an intermediate balance even when
        // the simultaneous batch has a representable final balance.
        let mut inbound = vec![0i128; n];
        let mut outbound = vec![0i128; n];
        let mut amount: u128 = 0;
        let mut settled_ids = Vec::new();
        for (i, slot) in self.queue.iter().enumerate() {
            if !solved.take[i] {
                continue;
            }
            let s = self.index[&slot.payment.sender];
            let r = self.index[&slot.payment.receiver];
            let amt = i128::from(slot.payment.amount);
            let Some(sender_out) = outbound[s].checked_add(amt) else {
                return incomplete_report(solved.nodes);
            };
            let Some(receiver_in) = inbound[r].checked_add(amt) else {
                return incomplete_report(solved.nodes);
            };
            let Some(next_amount) = amount.checked_add(u128::from(slot.payment.amount)) else {
                return incomplete_report(solved.nodes);
            };
            if settled_ids.try_reserve(1).is_err() {
                return incomplete_report(solved.nodes);
            }
            outbound[s] = sender_out;
            inbound[r] = receiver_in;
            amount = next_amount;
            settled_ids.push(slot.payment.id.clone());
        }
        let mut next = Vec::with_capacity(n);
        for i in 0..n {
            let Some(delta) = inbound[i].checked_sub(outbound[i]) else {
                return incomplete_report(solved.nodes);
            };
            let Some(pos) = self.position[i].checked_add(delta) else {
                return incomplete_report(solved.nodes);
            };
            let Some(room) = pos.checked_add(self.limit[i] as i128) else {
                return incomplete_report(solved.nodes);
            };
            if room < 0 {
                return incomplete_report(solved.nodes);
            }
            next.push(pos);
        }
        if amount != solved.amount {
            return incomplete_report(solved.nodes);
        }

        if settled_ids.is_empty() {
            return Report {
                batch: 0,
                settled: Vec::new(),
                amount: 0,
                nodes: solved.nodes,
                complete: true,
            };
        }

        let batch = self.next_batch;
        let Some(next_batch) = self.next_batch.checked_add(1) else {
            return incomplete_report(solved.nodes);
        };
        let mut kept = Vec::new();
        if kept
            .try_reserve(self.queue.len() - settled_ids.len())
            .is_err()
            || self.settled.try_reserve(settled_ids.len()).is_err()
        {
            return incomplete_report(solved.nodes);
        }
        self.next_batch = next_batch;
        self.position = next;
        for (i, slot) in self.queue.drain(..).enumerate() {
            if solved.take[i] {
                self.settled.push(Settlement {
                    batch,
                    payment: slot.payment,
                });
            } else {
                kept.push(slot);
            }
        }
        self.queue = kept;
        Report {
            batch,
            settled: settled_ids,
            amount,
            nodes: solved.nodes,
            complete: true,
        }
    }

    pub fn position(&self, name: &str) -> Result<i128, Error> {
        Ok(self.position[self.lookup(name)?])
    }

    pub fn credit_limit(&self, name: &str) -> Result<u64, Error> {
        Ok(self.limit[self.lookup(name)?])
    }

    /// `position + credit_limit`. Never negative after a successful call.
    pub fn available(&self, name: &str) -> Result<i128, Error> {
        let id = self.lookup(name)?;
        self.position[id]
            .checked_add(self.limit[id] as i128)
            .ok_or(Error::Limit)
    }

    pub fn participants(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    pub fn queued(&self) -> impl Iterator<Item = &Payment> {
        self.queue.iter().map(|s| &s.payment)
    }

    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    pub fn settled(&self) -> &[Settlement] {
        &self.settled
    }

    fn lookup(&self, name: &str) -> Result<usize, Error> {
        self.index
            .get(name)
            .copied()
            .ok_or(Error::UnknownParticipant)
    }
}

fn check_token(s: &str) -> Result<(), Error> {
    if s.is_empty() || s.len() > 64 {
        return Err(Error::BadName);
    }
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
    {
        Ok(())
    } else {
        Err(Error::BadName)
    }
}

#[cfg(test)]
mod arithmetic_tests {
    use super::{Clearing, Error};

    #[test]
    fn receiver_overflow_does_not_partially_settle_a_batch() {
        let mut clearing = Clearing::new();
        clearing.open("A", 100, 0).unwrap();
        clearing.open("B", 0, 1).unwrap();
        clearing.position[1] = i128::MAX;
        clearing.submit("p", "A", "B", 1, 0).unwrap();

        let report = clearing.resolve();
        assert!(!report.complete);
        assert!(report.settled.is_empty());
        assert_eq!(clearing.position[0], 100);
        assert_eq!(clearing.position[1], i128::MAX);
        assert_eq!(clearing.queue_len(), 1);
    }

    #[test]
    fn simultaneous_inflow_and_outflow_do_not_overflow_intermediately() {
        let mut clearing = Clearing::new();
        clearing.open("A", 0, 0).unwrap();
        clearing.open("B", 10, 0).unwrap();
        clearing.position[0] = i128::MAX - 5;
        clearing.submit("in", "B", "A", 10, 0).unwrap();
        clearing.submit("out", "A", "B", 10, 0).unwrap();

        let report = clearing.resolve();
        assert!(report.complete);
        assert_eq!(report.settled, vec!["in".to_string(), "out".to_string()]);
        assert_eq!(report.amount, 20);
        assert_eq!(clearing.position[0], i128::MAX - 5);
        assert_eq!(clearing.position[1], 10);
    }

    #[test]
    fn available_and_inject_report_i128_overflow() {
        let mut clearing = Clearing::new();
        clearing.open("A", 0, 1).unwrap();
        clearing.position[0] = i128::MAX;
        assert_eq!(clearing.available("A"), Err(Error::Limit));
        assert_eq!(clearing.inject("A", 1), Err(Error::Limit));
        assert_eq!(clearing.position[0], i128::MAX);
    }

    #[test]
    fn exhausted_submission_sequence_does_not_consume_payment_id() {
        let mut clearing = Clearing::new();
        clearing.open("A", 10, 0).unwrap();
        clearing.open("B", 0, 0).unwrap();
        clearing.next_seq = u64::MAX;
        assert_eq!(clearing.submit("p", "A", "B", 1, 0), Err(Error::Limit));
        assert_eq!(clearing.queue_len(), 0);
        clearing.next_seq = 1;
        assert!(clearing.submit("p", "A", "B", 1, 0).is_ok());
    }

    #[test]
    fn exhausted_batch_sequence_leaves_queue_and_positions_unchanged() {
        let mut clearing = Clearing::new();
        clearing.open("A", 10, 0).unwrap();
        clearing.open("B", 0, 0).unwrap();
        clearing.submit("p", "A", "B", 1, 0).unwrap();
        clearing.next_batch = u64::MAX;

        let report = clearing.resolve();
        assert!(!report.complete);
        assert!(report.settled.is_empty());
        assert_eq!(clearing.position[0], 10);
        assert_eq!(clearing.position[1], 0);
        assert_eq!(clearing.queue_len(), 1);
    }
}

#[cfg(test)]
mod invariant_tests {
    use super::*;

    #[test]
    fn inject_rejects_available_balance_overflow_without_mutation() {
        let mut clearing = Clearing::new();
        clearing.open("A", 0, 10).unwrap();
        clearing.position[0] = i128::MAX - 10;
        assert_eq!(clearing.available("A").unwrap(), i128::MAX);

        assert_eq!(clearing.inject("A", 1), Err(Error::Limit));
        assert_eq!(clearing.position("A").unwrap(), i128::MAX - 10);
        assert_eq!(clearing.available("A").unwrap(), i128::MAX);
    }
}
