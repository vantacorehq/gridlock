//! Exact liquidity-saving offset for one queued RTGS batch.
//!
//! Each sender's queue is ordered by `(priority, submission)`. A candidate
//! batch takes a prefix of every sender queue and settles it simultaneously:
//! for every bank, opening liquidity plus inbound minus outbound must stay
//! non-negative. Partial fills do not exist.
//!
//! The objective is the settled amount, then the number of payments, then the
//! lexicographically smallest id list in submission order. The search is
//! branch-and-bound. If the node budget runs out the batch is not proven and
//! the caller must not apply it.

use std::cmp::Ordering;

#[derive(Clone, Copy)]
pub(crate) struct InPay<'a> {
    pub id: &'a str,
    pub sender: usize,
    pub receiver: usize,
    pub amount: u64,
    pub priority: u8,
    pub seq: u64,
}

pub(crate) struct Out {
    pub take: Vec<bool>,
    pub nodes: u64,
    pub complete: bool,
    pub amount: u128,
}

pub(crate) fn solve(n: usize, avail: &[i128], pays: &[InPay<'_>], budget: u64) -> Out {
    debug_assert_eq!(avail.len(), n);
    let mut take = vec![false; pays.len()];
    if pays.is_empty() {
        return Out {
            take,
            nodes: 0,
            complete: true,
            amount: 0,
        };
    }

    let mut by_sender: Vec<Vec<usize>> = vec![vec![]; n];
    for (i, p) in pays.iter().enumerate() {
        by_sender[p.sender].push(i);
    }
    for q in &mut by_sender {
        q.sort_by(|&a, &b| {
            pays[a]
                .priority
                .cmp(&pays[b].priority)
                .then(pays[a].seq.cmp(&pays[b].seq))
                .then(a.cmp(&b))
        });
    }

    let active: Vec<usize> = (0..n).filter(|&s| !by_sender[s].is_empty()).collect();
    let aq: Vec<Vec<usize>> = active.iter().map(|&s| by_sender[s].clone()).collect();
    let m = aq.len();

    if let Some(full) = aq
        .iter()
        .map(|q| u32::try_from(q.len()).ok())
        .collect::<Option<Vec<_>>>()
    {
        if let Some(score) = score_cuts(pays, &aq, avail, &full) {
            // Every payment is in the batch. Amount cannot be larger.
            take.fill(true);
            return Out {
                take,
                nodes: 0,
                complete: true,
                amount: score.amount,
            };
        }
    }

    let mut suffix_amt = vec![0u128; m + 1];
    let mut suffix_cnt = vec![0u32; m + 1];
    let mut suf_in = vec![vec![0i128; n]; m + 1];
    for i in (0..m).rev() {
        let mut add = 0u128;
        let mut cnt = 0u32;
        suf_in[i] = suf_in[i + 1].clone();
        for &pi in &aq[i] {
            add = add.saturating_add(pays[pi].amount as u128);
            cnt = cnt.saturating_add(1);
            let r = pays[pi].receiver;
            suf_in[i][r] = suf_in[i][r].saturating_add(pays[pi].amount as i128);
        }
        suffix_amt[i] = suffix_amt[i + 1].saturating_add(add);
        suffix_cnt[i] = suffix_cnt[i + 1].saturating_add(cnt);
    }

    let greedy = greedy_cuts(pays, &aq, avail);
    let mut best = Best::empty(m);
    if let Some(score) = score_cuts(pays, &aq, avail, &greedy) {
        best.adopt(score, greedy);
    }

    let mut search = Search {
        pays,
        aq: &aq,
        avail,
        n,
        m,
        inn: vec![0; n],
        out: vec![0; n],
        cuts: vec![0; m],
        partial_amount: 0,
        partial_count: 0,
        suffix_amt: &suffix_amt,
        suffix_cnt: &suffix_cnt,
        suf_in: &suf_in,
        best,
        nodes: 0,
        budget,
        complete: true,
    };

    if budget > 0 && m > 0 {
        search.go(0);
    } else if m > 0 {
        search.complete = false;
    }

    if !search.complete {
        return Out {
            take,
            nodes: search.nodes,
            complete: false,
            amount: 0,
        };
    }

    let proven = score_cuts(pays, &aq, avail, &search.best.cuts);
    let Some(proven) = proven else {
        debug_assert!(false, "proven batch failed the liquidity check");
        return Out {
            take,
            nodes: search.nodes,
            complete: false,
            amount: 0,
        };
    };

    for (ai, &k) in search.best.cuts.iter().enumerate() {
        for &pi in aq[ai].iter().take(k as usize) {
            take[pi] = true;
        }
    }
    Out {
        take,
        nodes: search.nodes,
        complete: true,
        amount: proven.amount,
    }
}

struct Best {
    amount: u128,
    count: u32,
    ids: Vec<String>,
    cuts: Vec<u32>,
}

impl Best {
    fn empty(m: usize) -> Self {
        Self {
            amount: 0,
            count: 0,
            ids: Vec::new(),
            cuts: vec![0; m],
        }
    }

    fn adopt(&mut self, score: Score<'_>, cuts: Vec<u32>) {
        self.amount = score.amount;
        self.count = score.count;
        self.ids = score.ids.iter().map(|s| (*s).to_string()).collect();
        self.cuts = cuts;
    }

    fn beats(&self, amount: u128, count: u32, ids: &[&str]) -> bool {
        match amount.cmp(&self.amount) {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => match count.cmp(&self.count) {
                Ordering::Greater => true,
                Ordering::Less => false,
                Ordering::Equal => {
                    ids.iter().copied().cmp(self.ids.iter().map(String::as_str)) == Ordering::Less
                }
            },
        }
    }
}

struct Score<'a> {
    amount: u128,
    count: u32,
    ids: Vec<&'a str>,
}

fn score_cuts<'a>(
    pays: &'a [InPay<'a>],
    aq: &[Vec<usize>],
    avail: &[i128],
    cuts: &[u32],
) -> Option<Score<'a>> {
    let n = avail.len();
    let mut inn = vec![0i128; n];
    let mut out = vec![0i128; n];
    let mut chosen: Vec<(u64, &'a str)> = Vec::new();
    let mut amount: u128 = 0;
    for (ai, q) in aq.iter().enumerate() {
        let k = cuts[ai] as usize;
        if k > q.len() {
            return None;
        }
        for &pi in q.iter().take(k) {
            let p = &pays[pi];
            inn[p.receiver] = inn[p.receiver].checked_add(p.amount as i128)?;
            out[p.sender] = out[p.sender].checked_add(p.amount as i128)?;
            amount = amount.checked_add(p.amount as u128)?;
            chosen.push((p.seq, p.id));
        }
    }
    if !covered(avail, &inn, &out) {
        return None;
    }
    chosen.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(b.1)));
    let ids = chosen.into_iter().map(|(_, id)| id).collect::<Vec<_>>();
    Some(Score {
        amount,
        count: ids.len() as u32,
        ids,
    })
}

fn covered(avail: &[i128], inn: &[i128], out: &[i128]) -> bool {
    avail.iter().enumerate().all(|(b, &a)| {
        if inn[b] >= out[b] {
            a.checked_add(inn[b] - out[b]).is_some()
        } else {
            a >= out[b] - inn[b]
        }
    })
}

fn greedy_cuts(pays: &[InPay<'_>], aq: &[Vec<usize>], avail: &[i128]) -> Vec<u32> {
    let m = aq.len();
    let mut head = vec![0usize; m];
    let mut live = avail.to_vec();
    let mut cuts = vec![0u32; m];
    loop {
        let mut pick: Option<usize> = None;
        let mut best_seq = u64::MAX;
        for ai in 0..m {
            let h = head[ai];
            if h >= aq[ai].len() {
                continue;
            }
            let p = &pays[aq[ai][h]];
            if p.seq >= best_seq {
                continue;
            }
            if (p.amount as i128) > live[p.sender] {
                continue;
            }
            if live[p.receiver].checked_add(p.amount as i128).is_none() {
                continue;
            }
            best_seq = p.seq;
            pick = Some(ai);
        }
        let Some(ai) = pick else {
            break;
        };
        let p = &pays[aq[ai][head[ai]]];
        live[p.sender] -= p.amount as i128;
        live[p.receiver] += p.amount as i128;
        head[ai] += 1;
        cuts[ai] = head[ai] as u32;
    }
    cuts
}

struct Search<'a> {
    pays: &'a [InPay<'a>],
    aq: &'a [Vec<usize>],
    avail: &'a [i128],
    n: usize,
    m: usize,
    inn: Vec<i128>,
    out: Vec<i128>,
    cuts: Vec<u32>,
    partial_amount: u128,
    partial_count: u32,
    suffix_amt: &'a [u128],
    suffix_cnt: &'a [u32],
    suf_in: &'a [Vec<i128>],
    best: Best,
    nodes: u64,
    budget: u64,
    complete: bool,
}

impl<'a> Search<'a> {
    fn go(&mut self, ai: usize) {
        if !self.complete {
            return;
        }
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > self.budget {
            self.complete = false;
            return;
        }
        if ai == self.m {
            self.consider_leaf();
            return;
        }
        let ub_amt = self.partial_amount.saturating_add(self.suffix_amt[ai]);
        let ub_cnt = self.partial_count.saturating_add(self.suffix_cnt[ai]);
        if ub_amt < self.best.amount || (ub_amt == self.best.amount && ub_cnt < self.best.count) {
            return;
        }
        if !self.optimistic(ai) {
            return;
        }

        let len = self.aq[ai].len();
        let mut included = 0usize;
        loop {
            self.cuts[ai] = included as u32;
            self.go(ai + 1);
            if !self.complete || included == len {
                break;
            }
            if !self.include(ai, included) {
                break;
            }
            included += 1;
        }
        for j in 0..included {
            self.undo(ai, j);
        }
        self.cuts[ai] = 0;
    }

    fn consider_leaf(&mut self) {
        if !covered(self.avail, &self.inn, &self.out) {
            return;
        }
        let mut chosen: Vec<(u64, &str)> = Vec::new();
        for ai in 0..self.m {
            let k = self.cuts[ai] as usize;
            for &pi in self.aq[ai].iter().take(k) {
                let p = &self.pays[pi];
                chosen.push((p.seq, p.id));
            }
        }
        chosen.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(b.1)));
        let ids: Vec<&str> = chosen.into_iter().map(|(_, id)| id).collect();
        let count = ids.len() as u32;
        if self.best.beats(self.partial_amount, count, &ids) {
            self.best.amount = self.partial_amount;
            self.best.count = count;
            self.best.ids = ids.iter().map(|s| (*s).to_string()).collect();
            self.best.cuts = self.cuts.clone();
        }
    }

    fn optimistic(&self, ai: usize) -> bool {
        for b in 0..self.n {
            let max_in = self.inn[b].saturating_add(self.suf_in[ai][b]);
            match self.avail[b]
                .checked_add(max_in)
                .and_then(|v| v.checked_sub(self.out[b]))
            {
                Some(v) if v >= 0 => {}
                Some(_) => return false,
                None => {
                    // Inflow overflowed i128. That is more cover, not less.
                }
            }
        }
        true
    }

    fn include(&mut self, ai: usize, k: usize) -> bool {
        let p = &self.pays[self.aq[ai][k]];
        let inn = self.inn[p.receiver].checked_add(p.amount as i128);
        let out = self.out[p.sender].checked_add(p.amount as i128);
        let amount = self.partial_amount.checked_add(p.amount as u128);
        match (inn, out, amount) {
            (Some(inn), Some(out), Some(amount)) => {
                self.inn[p.receiver] = inn;
                self.out[p.sender] = out;
                self.partial_amount = amount;
                self.partial_count = self.partial_count.saturating_add(1);
                true
            }
            _ => false,
        }
    }

    fn undo(&mut self, ai: usize, k: usize) {
        let p = &self.pays[self.aq[ai][k]];
        self.inn[p.receiver] -= p.amount as i128;
        self.out[p.sender] -= p.amount as i128;
        self.partial_amount -= p.amount as u128;
        self.partial_count -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_and_bound_matches_exhaustive_prefix_enumeration() {
        let mut seed = 0x9e37_79b9u64;

        for case in 0..256 {
            let ids = (0..6)
                .map(|i| format!("case-{case}-payment-{i}"))
                .collect::<Vec<_>>();
            let mut pays = Vec::with_capacity(6);

            for sender in 0..3 {
                for local in 0..2 {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let amount = ((seed >> 32) % 9 + 1) as u64;
                    let priority = ((seed >> 16) % 3) as u8;
                    let receiver = (sender + 1 + ((seed >> 8) as usize % 2)) % 3;
                    let index = sender * 2 + local;
                    pays.push(InPay {
                        id: &ids[index],
                        sender,
                        receiver,
                        amount,
                        priority,
                        seq: index as u64 + 1,
                    });
                }
            }

            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let avail = [
                ((seed >> 8) % 12) as i128,
                ((seed >> 24) % 12) as i128,
                ((seed >> 40) % 12) as i128,
            ];

            let mut aq = vec![Vec::new(); 3];
            for (index, payment) in pays.iter().enumerate() {
                aq[payment.sender].push(index);
            }
            for queue in &mut aq {
                queue.sort_by(|&a, &b| {
                    pays[a]
                        .priority
                        .cmp(&pays[b].priority)
                        .then(pays[a].seq.cmp(&pays[b].seq))
                });
            }

            let mut expected = Best::empty(3);
            for a in 0..=2u32 {
                for b in 0..=2u32 {
                    for c in 0..=2u32 {
                        let cuts = vec![a, b, c];
                        if let Some(score) = score_cuts(&pays, &aq, &avail, &cuts) {
                            if expected.beats(score.amount, score.count, &score.ids) {
                                expected.adopt(score, cuts);
                            }
                        }
                    }
                }
            }

            let actual = solve(3, &avail, &pays, 100_000);
            assert!(
                actual.complete,
                "case {case} exhausted an ample node budget"
            );

            let mut actual_ids = actual
                .take
                .iter()
                .enumerate()
                .filter_map(|(index, selected)| {
                    selected.then_some((pays[index].seq, pays[index].id))
                })
                .collect::<Vec<_>>();
            actual_ids.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(b.1)));
            let actual_ids = actual_ids.into_iter().map(|(_, id)| id).collect::<Vec<_>>();

            assert_eq!(actual.amount, expected.amount, "amount in case {case}");
            assert_eq!(
                actual_ids.len() as u32,
                expected.count,
                "count in case {case}"
            );
            assert_eq!(
                actual_ids,
                expected.ids.iter().map(String::as_str).collect::<Vec<_>>(),
                "tie-break in case {case}"
            );
        }
    }

    #[test]
    fn zero_budget_never_applies_an_unproven_batch() {
        let ids = ["a", "b"];
        let pays = [
            InPay {
                id: ids[0],
                sender: 0,
                receiver: 1,
                amount: 5,
                priority: 0,
                seq: 1,
            },
            InPay {
                id: ids[1],
                sender: 1,
                receiver: 0,
                amount: 5,
                priority: 0,
                seq: 2,
            },
        ];
        let out = solve(2, &[0, 0], &pays, 0);
        assert!(!out.complete);
        assert!(out.take.iter().all(|selected| !selected));
    }
}
