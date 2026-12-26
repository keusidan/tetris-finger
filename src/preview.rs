//! Perfect clear rate when only the next few pieces are seen, with best play.
//!
//! [`crate::percent::evaluate`] knows the whole order in advance. Here a decision may only depend on
//! the piece in play, the held piece and the next `next` pieces; every order of the patterns that
//! agrees with what was seen so far is equally likely. Holding with an empty hold brings one more
//! piece into view before the piece that comes instead is placed.
//!
//! The value of a state is the set of orders that succeed, not only their number. Orders that look
//! the same at a decision form a group (one range of the automaton's leaves), and for each group the
//! choice with the most successful orders is taken; the first one found wins a tie.

//!
//! States with everything in view are the same as in `percent::evaluate`. The states before them are
//! collected from the start and then worked out from the end, each of them once for all orders.

use crate::pattern::{NO_STATE, SeqDfa};
use crate::percent::{Bits, Eval, NO_HOLD, NONE, StackGraph, evaluate};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Automaton state before the piece in play, held piece, field.
type State = (u32, u8, u32);
/// Orders that look the same: ranges `(start, length)` of leaves below an automaton state.
type Groups = Vec<(u64, u64)>;

struct Preview<'a> {
    graph: &'a StackGraph,
    dfa: &'a SeqDfa,
    use_hold: bool,
    next: usize,
    /// Orders below an automaton state by the pieces that are in view after one is placed.
    groups: FxHashMap<u32, Groups>,
    /// Orders that succeed, for every state worked out so far.
    solved: FxHashMap<State, Bits>,
}

/// The best choice so far for every group.
struct Best<'g> {
    groups: &'g Groups,
    counts: Vec<u64>,
    bits: Bits,
}

impl<'g> Best<'g> {
    fn new(groups: &'g Groups, len: u64) -> Best<'g> {
        Best { counts: vec![0; groups.len()], bits: Bits::zeros(len), groups }
    }

    fn offer(&mut self, bits: &Bits) {
        for (count, &(start, len)) in self.counts.iter_mut().zip(self.groups) {
            if *count == len {
                continue;
            }
            let n = bits.count_range(start, len);
            if n > *count {
                *count = n;
                self.bits.copy_range(bits, start, len);
            }
        }
    }

    fn all(&mut self) {
        self.bits.set_range(0, self.bits.len);
        self.counts.iter_mut().zip(self.groups).for_each(|(count, &(_, len))| *count = len);
    }

    fn is_full(&self) -> bool {
        self.counts.iter().zip(self.groups).all(|(&n, &(_, len))| n == len)
    }
}

fn children(dfa: &SeqDfa, q: u32) -> impl Iterator<Item = (u8, u32)> + '_ {
    dfa.next[q as usize].iter().enumerate().filter(|&(_, &to)| to != NO_STATE).map(|(p, &to)| (p as u8, to))
}

/// Orders below `q` by their first `pieces` pieces.
fn groups_of(dfa: &SeqDfa, q: u32, pieces: usize, start: u64, out: &mut Groups) {
    let mut at = start;
    if pieces == 0 || dfa.is_leaf(q) {
        out.push((at, dfa.count[q as usize]));
        return;
    }
    for (_, to) in children(dfa, q) {
        groups_of(dfa, to, pieces - 1, at, out);
        at += dfa.count[to as usize];
    }
}

/// Most pieces that can still come from each state of `dfa`.
fn depths(dfa: &SeqDfa) -> Vec<usize> {
    let mut depth = vec![0; dfa.next.len()];
    // Every state comes after the states that lead to it.
    for q in (0..dfa.next.len()).rev() {
        depth[q] = children(dfa, q as u32).map(|(_, to)| depth[to as usize] + 1).max().unwrap_or(0);
    }
    depth
}

impl Preview<'_> {
    /// Calls `f` with every state that a decision at `(q, hold, node)` can lead to.
    fn followers(&self, (q, hold, node): State, mut f: impl FnMut(State)) {
        let graph = self.graph;
        let mut place = |piece: u8, hold: u8, q: u32| {
            for &to in graph.moves(node, piece).iter().filter(|&&to| to != graph.full) {
                f((q, hold, to));
            }
        };
        for (piece, to) in children(self.dfa, q) {
            place(piece, hold, to);
            if self.use_hold && hold != NO_HOLD {
                place(hold, piece, to);
            } else if self.use_hold {
                children(self.dfa, to).for_each(|(p, to)| place(p, piece, to));
            }
        }
    }

    /// Orders below `q` that succeed; the first piece from `q` is in play.
    fn solve(&self, (q, hold, node): State) -> Bits {
        let dfa = self.dfa;
        let mut bits = Bits::zeros(dfa.count[q as usize]);
        let mut at = 0;
        for (piece, to) in children(dfa, q) {
            let len = dfa.count[to as usize];
            let mut best = Best::new(&self.groups[&to], len);
            self.place(node, piece, hold, to, &mut best);
            if self.use_hold && hold != NO_HOLD {
                self.place(node, hold, piece, to, &mut best);
            } else if self.use_hold && !best.is_full() {
                best.offer(&self.after_hold(node, piece, to));
            }
            bits.or_at(&best.bits, at);
            at += len;
        }
        bits
    }

    /// Offers every placement of `piece`, with `hold` held afterwards.
    fn place(&self, node: u32, piece: u8, hold: u8, q: u32, best: &mut Best) {
        for &to in self.graph.moves(node, piece) {
            if best.is_full() {
                return;
            }
            if to == self.graph.full {
                best.all();
            } else {
                best.offer(&self.solved[&(q, hold, to)]);
            }
        }
    }

    /// `held` went into the empty hold: the first piece from `q` has to be placed.
    fn after_hold(&self, node: u32, held: u8, q: u32) -> Bits {
        let mut bits = Bits::zeros(self.dfa.count[q as usize]);
        let mut at = 0;
        for (piece, to) in children(self.dfa, q) {
            let len = self.dfa.count[to as usize];
            let mut best = Best::new(&self.groups[&to], len);
            self.place(node, piece, held, to, &mut best);
            bits.or_at(&best.bits, at);
            at += len;
        }
        bits
    }
}

/// Successful orders (bits over the automaton's leaves) for reaching `graph.full` with best play
/// when the piece in play and the `next` pieces after it are seen.
pub fn evaluate_seen(graph: &StackGraph, dfa: &SeqDfa, use_hold: bool, next: usize) -> Bits {
    let depth = depths(dfa);
    if depth[0] <= next + 1 || graph.start == NONE || graph.full == NONE || graph.start == graph.full {
        return evaluate(graph, dfa, use_hold);
    }
    let mut preview = Preview { graph, dfa, use_hold, next, groups: FxHashMap::default(), solved: FxHashMap::default() };

    // States in which a piece is still out of view, by the pieces to come, and the first ones after them.
    let mut open: BTreeMap<usize, FxHashSet<State>> = BTreeMap::new();
    let mut known: FxHashSet<State> = FxHashSet::default();
    let root = (0, NO_HOLD, graph.start);
    open.entry(depth[0]).or_default().insert(root);
    let mut at = depth[0];
    while at > next + 1 {
        for state in open.get(&at).map_or(Vec::new(), |s| s.iter().copied().collect()) {
            preview.followers(state, |to| {
                let left = depth[to.0 as usize];
                if left > next + 1 { open.entry(left).or_default().insert(to) } else { known.insert(to) };
            });
        }
        at -= 1;
    }
    for (_, q) in open.values().flatten().flat_map(|s| children(dfa, s.0)).collect::<FxHashSet<_>>() {
        for to in std::iter::once(q).chain(children(dfa, q).map(|(_, to)| to)) {
            preview.groups.entry(to).or_insert_with(|| {
                let mut out = Groups::new();
                groups_of(dfa, to, preview.next, 0, &mut out);
                out
            });
        }
    }

    // Neighbouring states share most of what comes after them.
    let mut known: Vec<State> = known.into_iter().collect();
    known.par_sort_unstable();
    let started = AtomicUsize::new(0);
    let solved = rayon::broadcast(|_| {
        let mut eval = Eval::new(graph, dfa, use_hold);
        let mut out: Vec<(State, Bits)> = Vec::new();
        while let Some(states) = known.chunks(1024).nth(started.fetch_add(1, Ordering::Relaxed)) {
            for &(q, hold, node) in states {
                let mut bits = Bits::zeros(dfa.count[q as usize]);
                eval.solve_into(node, hold, q, &[], &mut bits, 0);
                out.push(((q, hold, node), bits));
            }
        }
        out
    });
    solved.into_iter().for_each(|s| preview.solved.extend(s));
    for states in open.into_values() {
        let solved: Vec<(State, Bits)> = states.into_par_iter().map(|state| (state, preview.solve(state))).collect();
        preview.solved.extend(solved);
    }
    preview.solved.remove(&root).expect("the start is one of the states")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::FieldDef;
    use crate::kicks::RotationSystem;
    use crate::pattern::{CounterFilter, Sequences, parse_patterns};
    use crate::reach::{DropType, Movement};

    /// The same value by plain recursion over what the player has seen, without groups or bit sets.
    struct Plain<'a> {
        graph: &'a StackGraph,
        dfa: &'a SeqDfa,
        use_hold: bool,
        next: usize,
        memo: FxHashMap<(u32, u8, Vec<u8>, u32), u64>,
    }

    impl Plain<'_> {
        /// Shows pieces until `want` are in view, then adds up `f` over all that may come.
        fn show(&mut self, seen: &[u8], q: u32, want: usize, f: &mut dyn FnMut(&mut Self, &[u8], u32) -> u64) -> u64 {
            if seen.len() >= want || self.dfa.is_leaf(q) {
                return f(self, seen, q);
            }
            (0..7u8).filter(|&p| self.dfa.next[q as usize][p as usize] != NO_STATE).map(|p| self.show(&[seen, &[p]].concat(), self.dfa.next[q as usize][p as usize], want, f)).sum()
        }

        /// Orders that succeed after `seen`, whose first piece is in play; `q` is the state after `seen`.
        fn solve(&mut self, node: u32, hold: u8, seen: &[u8], q: u32) -> u64 {
            if node == self.graph.full {
                return self.dfa.count[q as usize];
            }
            let key = (node, hold, seen.to_vec(), q);
            if let Some(&n) = self.memo.get(&key) {
                return n;
            }
            let want = self.next + 1;
            let mut best = 0;
            let put = |this: &mut Self, piece: u8, hold: u8, seen: &[u8], q: u32| -> u64 {
                let graph = this.graph;
                graph.moves(node, piece).iter().map(|&to| this.show(seen, q, want, &mut |t, seen, q| t.solve(to, hold, seen, q))).max().unwrap_or(0)
            };
            if let Some((&piece, rest)) = seen.split_first() {
                best = best.max(put(self, piece, hold, rest, q));
                if self.use_hold && hold != NO_HOLD {
                    best = best.max(put(self, hold, piece, rest, q));
                } else if self.use_hold {
                    let held = self.show(rest, q, want, &mut |t, seen, q| seen.split_first().map_or(0, |(&p, rest)| put(t, p, piece, rest, q)));
                    best = best.max(held);
                }
            } else if hold != NO_HOLD {
                best = put(self, hold, NO_HOLD, &[], q);
            }
            self.memo.insert(key, best);
            best
        }
    }

    #[test]
    fn same_as_plain_recursion() {
        let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let row = 0b11_1000_0111u128;
        let field = FieldDef { height: 4, grid: (0..4).fold(0, |g, y| g | row << (y * 10)) };
        let mut below = 0;
        for (patterns, pop) in [(&["*p5"][..], 5), (&["*p4"], 4), (&["[LJSZ]p3,*p2", "T,*p4"], 5), (&["*p2,*p3"], 5)] {
            let sequences = Sequences::new(parse_patterns(patterns.iter().copied()).unwrap(), pop);
            let dfa = SeqDfa::new(&sequences);
            let graph = StackGraph::build(&field, &movement, &CounterFilter::new(sequences.maximal_counters()), None).unwrap();
            for use_hold in [true, false] {
                let known = evaluate(&graph, &dfa, use_hold);
                let mut last = 0;
                for next in 0..=pop {
                    let bits = evaluate_seen(&graph, &dfa, use_hold, next);
                    let count = bits.count_range(0, bits.len);
                    let mut plain = Plain { graph: &graph, dfa: &dfa, use_hold, next, memo: FxHashMap::default() };
                    let expected = plain.show(&[], 0, next + 1, &mut |t, seen, q| t.solve(graph.start, NO_HOLD, seen, q));
                    assert_eq!(count, expected, "{patterns:?} hold {use_hold} next {next}");
                    assert!(count >= last, "more pieces in view never hurt");
                    assert!(bits.words.iter().zip(&known.words).all(|(a, b)| a & !b == 0));
                    below += (count < known.count_range(0, known.len)) as usize;
                    last = count;
                }
                assert_eq!(last, known.count_range(0, known.len));
            }
        }
        assert!(below > 10);
    }
}
