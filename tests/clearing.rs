use gridlock::{Clearing, Error};

fn open3(c: &mut Clearing, balance: i64) {
    c.open("A", balance, 0).unwrap();
    c.open("B", balance, 0).unwrap();
    c.open("C", balance, 0).unwrap();
}

fn ids(c: &Clearing) -> Vec<String> {
    c.settled().iter().map(|s| s.payment.id.clone()).collect()
}

fn queued(c: &Clearing) -> Vec<String> {
    c.queued().map(|p| p.id.clone()).collect()
}

#[test]
fn gross_settles_when_the_sender_has_the_funds() {
    let mut c = Clearing::new();
    open3(&mut c, 0);
    c.open("D", 500, 0).unwrap();
    c.submit("p", "D", "A", 125, 0).unwrap();
    let r = c.resolve();
    assert!(r.complete);
    assert_eq!(r.settled, vec!["p".to_string()]);
    assert_eq!(r.amount, 125);
    assert_eq!(c.position("D").unwrap(), 375);
    assert_eq!(c.position("A").unwrap(), 125);
    assert_eq!(c.queue_len(), 0);
    let again = c.resolve();
    assert!(again.complete);
    assert!(again.settled.is_empty());
    assert_eq!(again.batch, 0);
}

#[test]
fn cycle_settles_with_zero_balances() {
    let mut c = Clearing::new();
    open3(&mut c, 0);
    c.submit("1", "A", "B", 400, 0).unwrap();
    c.submit("2", "B", "C", 400, 0).unwrap();
    c.submit("3", "C", "A", 400, 0).unwrap();
    let r = c.resolve_with(0);
    assert!(r.complete, "a full cover is proven without search");
    assert_eq!(
        r.settled,
        vec!["1".to_string(), "2".to_string(), "3".to_string()]
    );
    assert_eq!(r.amount, 1200);
    assert_eq!(c.position("A").unwrap(), 0);
    assert_eq!(c.position("B").unwrap(), 0);
    assert_eq!(c.position("C").unwrap(), 0);
    assert_eq!(sum(&c), 0);
}

#[test]
fn maximum_width_cycle_settles_without_intermediate_balance_overflow() {
    let mut c = Clearing::new();
    open3(&mut c, 0);
    let amount = u64::MAX;
    c.submit("ab-max", "A", "B", amount, 0).unwrap();
    c.submit("bc-max", "B", "C", amount, 0).unwrap();
    c.submit("ca-max", "C", "A", amount, 0).unwrap();

    let report = c.resolve_with(0);
    assert!(report.complete, "the fully covered cycle needs no search");
    assert_eq!(report.amount, u128::from(amount) * 3);
    assert_eq!(
        report.settled,
        vec![
            "ab-max".to_string(),
            "bc-max".to_string(),
            "ca-max".to_string(),
        ]
    );
    assert_eq!(c.position("A").unwrap(), 0);
    assert_eq!(c.position("B").unwrap(), 0);
    assert_eq!(c.position("C").unwrap(), 0);
    assert_eq!(sum(&c), 0);
}

#[test]
fn bilateral_net_settles_when_gross_cannot() {
    let mut c = Clearing::new();
    c.open("A", 10, 0).unwrap();
    c.open("B", 10, 0).unwrap();
    c.submit("ab", "A", "B", 100, 0).unwrap();
    c.submit("ba", "B", "A", 90, 0).unwrap();
    let r = c.resolve();
    assert!(r.complete);
    assert_eq!(r.settled, vec!["ab".to_string(), "ba".to_string()]);
    assert_eq!(c.position("A").unwrap(), 0);
    assert_eq!(c.position("B").unwrap(), 20);
}

#[test]
fn fifo_blocks_a_later_payment_that_would_fit_alone() {
    let mut c = Clearing::new();
    c.open("A", 30, 0).unwrap();
    c.open("B", 0, 0).unwrap();
    c.open("C", 0, 0).unwrap();
    c.submit("big", "A", "B", 50, 0).unwrap();
    c.submit("small", "A", "C", 20, 0).unwrap();
    let r = c.resolve();
    assert!(r.complete);
    assert!(r.settled.is_empty());
    assert_eq!(queued(&c), vec!["big".to_string(), "small".to_string()]);
    assert_eq!(c.position("A").unwrap(), 30);
}

#[test]
fn offset_beats_gross_and_leaves_the_rest() {
    // Greedy gross settles A↔B only (160). The optimum also nets C↔D (260)
    // and still refuses A's second payment, which does not fit.
    let mut c = Clearing::new();
    c.open("A", 100, 0).unwrap();
    c.open("B", 0, 0).unwrap();
    c.open("C", 0, 0).unwrap();
    c.open("D", 0, 0).unwrap();
    c.submit("1", "A", "B", 100, 0).unwrap();
    c.submit("2", "B", "A", 60, 0).unwrap();
    c.submit("3", "A", "C", 100, 0).unwrap();
    c.submit("4", "C", "D", 50, 0).unwrap();
    c.submit("5", "D", "C", 50, 0).unwrap();
    let r = c.resolve();
    assert!(r.complete);
    assert!(
        r.nodes > 0,
        "full set is infeasible, so the tree has to run"
    );
    assert_eq!(
        r.settled,
        vec![
            "1".to_string(),
            "2".to_string(),
            "4".to_string(),
            "5".to_string()
        ]
    );
    assert_eq!(r.amount, 260);
    assert_eq!(c.position("A").unwrap(), 60);
    assert_eq!(c.position("B").unwrap(), 40);
    assert_eq!(c.position("C").unwrap(), 0);
    assert_eq!(c.position("D").unwrap(), 0);
    assert_eq!(queued(&c), vec!["3".to_string()]);
    assert_eq!(sum(&c), 100);
    let again = c.resolve();
    assert!(again.complete);
    assert!(again.settled.is_empty());
}

#[test]
fn priority_jumps_the_submission_queue() {
    let mut c = Clearing::new();
    c.open("A", 50, 0).unwrap();
    c.open("B", 0, 0).unwrap();
    c.open("C", 0, 0).unwrap();
    c.submit("slow", "A", "B", 40, 9).unwrap();
    c.submit("urgent", "A", "C", 40, 0).unwrap();
    let r = c.resolve();
    assert!(r.complete);
    assert_eq!(r.settled, vec!["urgent".to_string()]);
    assert_eq!(c.position("A").unwrap(), 10);
    assert_eq!(c.position("C").unwrap(), 40);
    assert_eq!(queued(&c), vec!["slow".to_string()]);
}

#[test]
fn credit_line_is_liquidity() {
    let mut c = Clearing::new();
    c.open("A", 0, 100).unwrap();
    c.open("B", 0, 0).unwrap();
    c.submit("p", "A", "B", 80, 0).unwrap();
    let r = c.resolve();
    assert!(r.complete);
    assert_eq!(r.settled, vec!["p".to_string()]);
    assert_eq!(c.position("A").unwrap(), -80);
    assert_eq!(c.available("A").unwrap(), 20);
    assert_eq!(c.position("B").unwrap(), 80);
}

#[test]
fn cancel_unsticks_the_prefix_inject_unsticks_the_balance() {
    let mut c = Clearing::new();
    c.open("A", 30, 0).unwrap();
    c.open("B", 0, 0).unwrap();
    c.open("C", 0, 0).unwrap();
    c.submit("big", "A", "B", 50, 0).unwrap();
    c.submit("small", "A", "C", 20, 0).unwrap();
    assert!(c.resolve().settled.is_empty());
    c.cancel("big").unwrap();
    let r = c.resolve();
    assert_eq!(r.settled, vec!["small".to_string()]);
    assert_eq!(c.position("A").unwrap(), 10);

    c.submit("later", "A", "B", 40, 0).unwrap();
    assert!(c.resolve().settled.is_empty());
    c.inject("A", 30).unwrap();
    let r = c.resolve();
    assert_eq!(r.settled, vec!["later".to_string()]);
    assert_eq!(c.position("A").unwrap(), 0);
    assert_eq!(c.position("B").unwrap(), 40);
}

#[test]
fn unproven_batch_is_not_written() {
    let mut c = Clearing::new();
    c.open("S", 0, 0).unwrap();
    for i in 0..6 {
        let name = format!("b{i}");
        c.open(&name, 0, 0).unwrap();
        c.submit(&format!("x{i}a"), &name, "S", 10, 0).unwrap();
        c.submit(&format!("x{i}b"), &name, "S", 10, 0).unwrap();
    }
    let before = c.position("S").unwrap();
    let queued_before = c.queue_len();
    let partial = c.resolve_with(1);
    assert!(!partial.complete);
    assert!(partial.settled.is_empty());
    assert_eq!(c.position("S").unwrap(), before);
    assert_eq!(c.queue_len(), queued_before);

    let proven = c.resolve();
    assert!(proven.complete);
    assert!(proven.settled.is_empty());
    assert_eq!(c.queue_len(), queued_before);
}

#[test]
fn batch_cancel_is_atomic_and_deduplicates_requested_ids() {
    let mut c = Clearing::new();
    c.open("A", 100, 0).unwrap();
    c.open("B", 0, 0).unwrap();
    c.open("C", 0, 0).unwrap();
    c.submit("p1", "A", "B", 10, 0).unwrap();
    c.submit("p2", "A", "C", 20, 0).unwrap();

    assert_eq!(c.cancel_many(["p1", "missing"]), Err(Error::NotQueued));
    assert_eq!(queued(&c), vec!["p1".to_string(), "p2".to_string()]);
    assert_eq!(c.cancel_many(["p1", "p1"]), Ok(1));
    assert_eq!(queued(&c), vec!["p2".to_string()]);
    assert_eq!(c.cancel_many(std::iter::empty::<&str>()), Ok(0));
}

#[test]
fn batch_cancel_scales_to_large_queues_and_preserves_remaining_order() {
    let mut c = Clearing::new();
    c.open("A", 20_000, 0).unwrap();
    c.open("B", 0, 0).unwrap();
    c.open("C", 0, 0).unwrap();
    for i in 0..10_000 {
        let receiver = if i % 2 == 0 { "B" } else { "C" };
        c.submit(&format!("p{i}"), "A", receiver, 1, 0).unwrap();
    }

    let ids: Vec<String> = (0..10_000).step_by(2).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    assert_eq!(c.cancel_many(refs), Ok(5_000));
    assert_eq!(c.queue_len(), 5_000);
    assert!(c
        .queued()
        .all(|payment| { payment.id[1..].parse::<usize>().is_ok_and(|i| i % 2 == 1) }));
}

#[test]
fn refusals_do_not_move_state() {
    let mut c = Clearing::new();
    assert_eq!(c.open("", 0, 0), Err(Error::BadName));
    assert_eq!(c.open("has space", 0, 0), Err(Error::BadName));
    c.open("A", 10, 0).unwrap();
    assert_eq!(c.open("A", 0, 0), Err(Error::DuplicateParticipant));
    assert_eq!(c.open("neg", -2, 1), Err(Error::Limit));
    c.open("neg", -5, 5).unwrap();
    assert_eq!(c.available("neg").unwrap(), 0);
    c.open("B", 0, 0).unwrap();
    assert_eq!(c.submit("p", "A", "A", 1, 0), Err(Error::SameParty));
    assert_eq!(c.submit("p", "A", "B", 0, 0), Err(Error::ZeroAmount));
    assert_eq!(
        c.submit("p", "A", "Z", 1, 0),
        Err(Error::UnknownParticipant)
    );
    c.submit("p", "A", "B", 1, 0).unwrap();
    assert_eq!(c.submit("p", "A", "B", 1, 0), Err(Error::DuplicatePayment));
    assert_eq!(c.cancel("missing"), Err(Error::NotQueued));
    c.resolve();
    assert_eq!(c.cancel("p"), Err(Error::NotQueued));
    assert_eq!(c.submit("p", "B", "A", 1, 0), Err(Error::DuplicatePayment));
    assert_eq!(c.inject("A", 0), Err(Error::ZeroAmount));
    assert_eq!(ids(&c), vec!["p".to_string()]);
}

#[test]
fn the_same_book_resolves_twice_to_the_same_batch() {
    let mut a = script_pair();
    let mut b = script_pair();
    assert_eq!(a.resolve(), b.resolve());
}

fn script_pair() -> Clearing {
    let mut c = Clearing::new();
    c.open("A", 15, 0).unwrap();
    c.open("B", 15, 0).unwrap();
    c.open("C", 0, 0).unwrap();
    c.submit("p2", "A", "C", 10, 0).unwrap();
    c.submit("p1", "B", "C", 10, 0).unwrap();
    c.submit("back", "C", "A", 10, 0).unwrap();
    c
}

fn sum(c: &Clearing) -> i128 {
    c.participants().map(|name| c.position(name).unwrap()).sum()
}

/// Independent enumerator. Same objective as the solver: max amount, then
/// max count, then the lexicographically smallest id list in submission order.
#[test]
fn matches_a_brute_force_enumerator() {
    let mut rng = 0x5eed_1234_u64;
    for trial in 0..2_000 {
        let n = 2 + (lcg(&mut rng) % 3) as usize;
        let mut c = Clearing::new();
        let mut balance = Vec::new();
        let mut limit = Vec::new();
        for i in 0..n {
            // Include negative positions covered by credit lines, not only
            // non-negative opening balances.
            let b = (lcg(&mut rng) % 101) as i64 - 50;
            let minimum_limit = if b < 0 { (-b) as u64 } else { 0 };
            let lim = minimum_limit + lcg(&mut rng) % 32;
            c.open(&format!("b{i}"), b, lim).unwrap();
            balance.push(b);
            limit.push(lim);
        }
        let mut pays = Vec::new();
        let np = (lcg(&mut rng) % 6) as usize;
        for k in 0..np {
            let s = (lcg(&mut rng) % n as u64) as usize;
            let mut r = (lcg(&mut rng) % n as u64) as usize;
            if r == s {
                r = (r + 1) % n;
            }
            let amount = 1 + lcg(&mut rng) % 100;
            let pri = (lcg(&mut rng) % 3) as u8;
            let id = format!("t{trial}p{k}");
            c.submit(&id, &format!("b{s}"), &format!("b{r}"), amount, pri)
                .unwrap();
            pays.push(BrutePay {
                id,
                sender: s,
                receiver: r,
                amount,
                priority: pri,
                seq: k as u64,
            });
        }
        let expect = brute(&balance, &limit, &pays);
        let report = c.resolve();
        assert!(report.complete, "trial {trial} did not finish");
        assert_eq!(report.settled, expect.ids, "trial {trial}");
        assert_eq!(report.amount, expect.amount, "trial {trial}");
        for (i, expected_position) in expect.position.iter().enumerate().take(n) {
            assert_eq!(
                c.position(&format!("b{i}")).unwrap(),
                *expected_position,
                "trial {trial} bank {i}"
            );
        }
    }
}

struct BrutePay {
    id: String,
    sender: usize,
    receiver: usize,
    amount: u64,
    priority: u8,
    seq: u64,
}

struct BruteBest {
    ids: Vec<String>,
    amount: u128,
    position: Vec<i128>,
}

fn brute(balance: &[i64], limit: &[u64], pays: &[BrutePay]) -> BruteBest {
    let n = balance.len();
    let mut queues: Vec<Vec<usize>> = vec![vec![]; n];
    for (i, p) in pays.iter().enumerate() {
        queues[p.sender].push(i);
    }
    for q in &mut queues {
        q.sort_by(|&a, &b| {
            pays[a]
                .priority
                .cmp(&pays[b].priority)
                .then(pays[a].seq.cmp(&pays[b].seq))
        });
    }
    let active: Vec<usize> = (0..n).filter(|s| !queues[*s].is_empty()).collect();
    let mut cuts = vec![0usize; active.len()];
    let mut best_key: Option<(u128, u32, Vec<String>)> = None;
    let mut best_pos = balance.iter().map(|b| i128::from(*b)).collect::<Vec<_>>();
    enumerate(
        0,
        &active,
        &queues,
        pays,
        balance,
        limit,
        &mut cuts,
        &mut best_key,
        &mut best_pos,
    );
    let (amount, _, ids) = best_key.unwrap_or_else(|| (0, 0, Vec::new()));
    BruteBest {
        ids,
        amount,
        position: best_pos,
    }
}

#[allow(clippy::too_many_arguments)]
fn enumerate(
    ai: usize,
    active: &[usize],
    queues: &[Vec<usize>],
    pays: &[BrutePay],
    balance: &[i64],
    limit: &[u64],
    cuts: &mut [usize],
    best_key: &mut Option<(u128, u32, Vec<String>)>,
    best_pos: &mut Vec<i128>,
) {
    if ai == active.len() {
        let n = balance.len();
        let mut inn = vec![0i128; n];
        let mut out = vec![0i128; n];
        let mut chosen: Vec<(u64, String)> = Vec::new();
        for (i, &sender) in active.iter().enumerate() {
            for &pi in queues[sender].iter().take(cuts[i]) {
                let p = &pays[pi];
                inn[p.receiver] += p.amount as i128;
                out[p.sender] += p.amount as i128;
                chosen.push((p.seq, p.id.clone()));
            }
        }
        for b in 0..n {
            let end = i128::from(balance[b]) + inn[b] - out[b];
            if end < -(limit[b] as i128) {
                return;
            }
        }
        chosen.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        let amount: u128 = chosen
            .iter()
            .map(|(_, id)| pays.iter().find(|p| p.id == *id).unwrap().amount as u128)
            .sum();
        let ids: Vec<String> = chosen.into_iter().map(|(_, id)| id).collect();
        let count = ids.len() as u32;
        let better = match best_key {
            None => true,
            Some((ba, bc, bids)) => {
                amount > *ba
                    || (amount == *ba && count > *bc)
                    || (amount == *ba && count == *bc && &ids < bids)
            }
        };
        if better {
            *best_key = Some((amount, count, ids));
            for b in 0..n {
                best_pos[b] = i128::from(balance[b]) + inn[b] - out[b];
            }
        }
        return;
    }
    let sender = active[ai];
    for k in 0..=queues[sender].len() {
        cuts[ai] = k;
        enumerate(
            ai + 1,
            active,
            queues,
            pays,
            balance,
            limit,
            cuts,
            best_key,
            best_pos,
        );
    }
}

fn lcg(x: &mut u64) -> u64 {
    *x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
    *x >> 33
}

#[test]
fn cli_cycle_script() {
    let bin = env!("CARGO_BIN_EXE_gridlock");
    let root = env!("CARGO_MANIFEST_DIR");
    let out = std::process::Command::new(bin)
        .arg(format!("{root}/scenarios/cycle.txt"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        text,
        "\
resolved batch=1 amount=1200 complete=true nodes=0
settled 1 A B 400 pri=0
settled 2 B C 400 pri=0
settled 3 C A 400 pri=0
A position=0 available=0 limit=0
B position=0 available=0 limit=0
C position=0 available=0 limit=0
queue empty
"
    );
}
