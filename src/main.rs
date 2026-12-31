//! Script runner. One command per line. `#` starts a comment.
//!
//! ```text
//! open NAME BALANCE CREDIT_LIMIT
//! pay ID SENDER RECEIVER AMOUNT [PRIORITY]
//! cancel ID
//! inject NAME AMOUNT
//! resolve [BUDGET]
//! show
//! ```
//!
//! Amounts are minor units. Priority defaults to 0. Lower is more urgent.

use gridlock::{Clearing, Error};
use std::env;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let source = match args.next() {
        None => {
            let mut buf = String::new();
            if let Err(e) = io::stdin().read_to_string(&mut buf) {
                eprintln!("error: {e}");
                return ExitCode::from(1);
            }
            buf
        }
        Some(path) if args.next().is_none() => match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) => {
                eprintln!("error: {path}: {e}");
                return ExitCode::from(1);
            }
        },
        Some(_) => {
            eprintln!("usage: gridlock [script]");
            return ExitCode::from(2);
        }
    };

    let mut clearing = Clearing::new();
    for (lineno, raw) in source.lines().enumerate() {
        let line = strip(raw);
        if line.is_empty() {
            continue;
        }
        if let Err(e) = command(&mut clearing, line) {
            eprintln!("error: line {}: {e}", lineno + 1);
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

fn strip(raw: &str) -> &str {
    let raw = raw.split('#').next().unwrap_or(raw);
    raw.trim()
}

fn command(c: &mut Clearing, line: &str) -> Result<(), CmdError> {
    let mut parts = line.split_whitespace();
    let op = parts.next().ok_or(CmdError::Syntax)?;
    match op {
        "open" => {
            let name = parts.next().ok_or(CmdError::Syntax)?;
            let balance = parse_i64(parts.next().ok_or(CmdError::Syntax)?)?;
            let limit = parse_u64(parts.next().ok_or(CmdError::Syntax)?)?;
            end(parts)?;
            c.open(name, balance, limit)?;
        }
        "pay" => {
            let id = parts.next().ok_or(CmdError::Syntax)?;
            let sender = parts.next().ok_or(CmdError::Syntax)?;
            let receiver = parts.next().ok_or(CmdError::Syntax)?;
            let amount = parse_u64(parts.next().ok_or(CmdError::Syntax)?)?;
            let priority = match parts.next() {
                None => 0,
                Some(p) => parse_u8(p)?,
            };
            end(parts)?;
            c.submit(id, sender, receiver, amount, priority)?;
        }
        "cancel" => {
            let id = parts.next().ok_or(CmdError::Syntax)?;
            end(parts)?;
            c.cancel(id)?;
        }
        "cancel-many" => {
            let ids: Vec<&str> = parts.collect();
            if ids.is_empty() {
                return Err(CmdError::Syntax);
            }
            let cancelled = c.cancel_many(ids.iter().copied())?;
            println!("cancelled {cancelled}");
        }
        "inject" => {
            let name = parts.next().ok_or(CmdError::Syntax)?;
            let amount = parse_u64(parts.next().ok_or(CmdError::Syntax)?)?;
            end(parts)?;
            c.inject(name, amount)?;
        }
        "resolve" => {
            let budget = match parts.next() {
                None => gridlock::DEFAULT_BUDGET,
                Some(b) => parse_u64(b)?,
            };
            end(parts)?;
            let report = c.resolve_with(budget);
            println!(
                "resolved batch={} amount={} complete={} nodes={}",
                report.batch, report.amount, report.complete, report.nodes
            );
            for id in &report.settled {
                let entry = c
                    .settled()
                    .iter()
                    .rev()
                    .find(|s| s.payment.id == *id)
                    .expect("settled id is in the log");
                let p = &entry.payment;
                println!(
                    "settled {} {} {} {} pri={}",
                    p.id, p.sender, p.receiver, p.amount, p.priority
                );
            }
        }
        "show" => {
            end(parts)?;
            for name in c.participants() {
                println!(
                    "{name} position={} available={} limit={}",
                    c.position(name).unwrap(),
                    c.available(name).unwrap(),
                    c.credit_limit(name).unwrap()
                );
            }
            if c.queue_len() == 0 {
                println!("queue empty");
            } else {
                for p in c.queued() {
                    println!(
                        "queue {} {} {} {} pri={}",
                        p.id, p.sender, p.receiver, p.amount, p.priority
                    );
                }
            }
        }
        _ => return Err(CmdError::Syntax),
    }
    Ok(())
}

fn end<'a>(mut parts: impl Iterator<Item = &'a str>) -> Result<(), CmdError> {
    if parts.next().is_some() {
        Err(CmdError::Syntax)
    } else {
        Ok(())
    }
}

fn parse_i64(s: &str) -> Result<i64, CmdError> {
    s.parse().map_err(|_| CmdError::Syntax)
}

fn parse_u64(s: &str) -> Result<u64, CmdError> {
    s.parse().map_err(|_| CmdError::Syntax)
}

fn parse_u8(s: &str) -> Result<u8, CmdError> {
    s.parse().map_err(|_| CmdError::Syntax)
}

#[derive(Debug)]
enum CmdError {
    Syntax,
    Engine(Error),
}

impl From<Error> for CmdError {
    fn from(value: Error) -> Self {
        CmdError::Engine(value)
    }
}

impl fmt::Display for CmdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CmdError::Syntax => f.write_str("bad command"),
            CmdError::Engine(e) => fmt::Display::fmt(e, f),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued_book() -> Clearing {
        let mut clearing = Clearing::new();
        clearing.open("A", 100, 0).unwrap();
        clearing.open("B", 0, 0).unwrap();
        clearing.open("C", 0, 0).unwrap();
        clearing.submit("p1", "A", "B", 10, 0).unwrap();
        clearing.submit("p2", "A", "C", 20, 0).unwrap();
        clearing.submit("p3", "A", "B", 30, 0).unwrap();
        clearing
    }

    #[test]
    fn cancel_many_removes_requested_payments_and_preserves_queue_order() {
        let mut clearing = queued_book();
        command(&mut clearing, "cancel-many p1 p3 p1").unwrap();
        let ids: Vec<_> = clearing
            .queued()
            .map(|payment| payment.id.as_str())
            .collect();
        assert_eq!(ids, vec!["p2"]);
    }

    #[test]
    fn cancel_many_is_atomic_when_any_id_is_missing() {
        let mut clearing = queued_book();
        assert!(command(&mut clearing, "cancel-many p1 missing").is_err());
        let ids: Vec<_> = clearing
            .queued()
            .map(|payment| payment.id.as_str())
            .collect();
        assert_eq!(ids, vec!["p1", "p2", "p3"]);
    }

    #[test]
    fn cancel_many_requires_at_least_one_id() {
        let mut clearing = queued_book();
        assert!(command(&mut clearing, "cancel-many").is_err());
        assert_eq!(clearing.queue_len(), 3);
    }
}
