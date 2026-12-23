//! `path --specified-only no` and `path -f csv`: which sequences a solution covers when the
//! sequences reachable by hold from the given patterns count too (solution-finder's
//! `ValidPiecesPool`).
//!
//! Those sequences are far too many to list (seven bags of holds multiply them), so they are kept
//! as an automaton: a state is the set of (place in a pattern, held piece) pairs that the pieces
//! seen so far allow.

use crate::field::{FieldDef, Grid, area_mask};
use crate::pattern::{NO_STATE, Pattern, SeqDfa, SeqState, Sequences};
use crate::percent::{Bits, StackGraph, evaluate_serial};
use crate::piece::Piece;
use rustc_hash::FxHashMap;

pub type Seq = Vec<u8>;

/// No piece in hold: the sequence ended.
const EMPTY_HOLD: u8 = 7;

/// Orders of `depth` pieces that can come out of the hold when the patterns are drawn (at most one
/// piece more than `depth` is drawn).
pub fn hold_outputs(patterns: &[Pattern], depth: usize) -> SeqDfa {
    type Set = Vec<(SeqState, u8)>;
    fn normal(mut set: Set) -> (Set, Vec<(u64, u8)>) {
        set.sort_unstable_by_key(|&(s, h)| (s.key(), h));
        set.dedup();
        let key = set.iter().map(|&(s, h)| (s.key(), h)).collect();
        (set, key)
    }
    let sequences = Sequences::new(patterns.to_vec(), depth + 1);
    let mut out = match sequences.roots().next() {
        Some(root) if depth > 0 => [(Piece::T, root); 7],
        _ => return SeqDfa::from_transitions(vec![[NO_STATE; 7]]),
    };
    let mut first: Set = Vec::new();
    for root in sequences.roots() {
        let n = sequences.next(root, &mut out);
        first.extend(out[..n].iter().map(|&(p, s)| (s, p.index() as u8)));
    }
    let mut ids: FxHashMap<(usize, Vec<(u64, u8)>), u32> = FxHashMap::default();
    let mut sets: Vec<(usize, Set)> = vec![(0, normal(first).0)];
    let mut next = vec![[NO_STATE; 7]];
    let mut i = 0;
    while i < sets.len() {
        let done = sets[i].0;
        if done < depth {
            let mut to: [Set; 7] = Default::default();
            for (state, held) in std::mem::take(&mut sets[i].1) {
                if held == EMPTY_HOLD {
                    continue;
                }
                let n = sequences.next(state, &mut out);
                for &(piece, after) in &out[..n] {
                    to[piece.index()].push((after, held));
                    to[held as usize].push((after, piece.index() as u8));
                }
                if n == 0 {
                    to[held as usize].push((state, EMPTY_HOLD));
                }
            }
            for (p, set) in to.into_iter().enumerate() {
                if set.is_empty() {
                    continue;
                }
                // Nothing matters any more after the last piece.
                let (set, key) = if done + 1 == depth { (Set::new(), Vec::new()) } else { normal(set) };
                next[i][p] = *ids.entry((done + 1, key)).or_insert_with(|| {
                    sets.push((done + 1, set));
                    next.push([NO_STATE; 7]);
                    sets.len() as u32 - 1
                });
            }
        }
        i += 1;
    }
    SeqDfa::from_transitions(next)
}

/// How a solution can be stacked: the moves between the fields on the way.
#[derive(Clone, Debug, Default)]
pub struct Stack {
    /// `(from << 3 | piece, to)`, sorted; node 0 is the start.
    moves: Vec<(u32, u32)>,
    nodes: u32,
    full: u32,
}

impl Stack {
    pub fn new(field: &FieldDef, edges: &[(Grid, u8, Grid)]) -> Stack {
        let full = field.grid | area_mask(field.height);
        let mut ids: FxHashMap<Grid, u32> = FxHashMap::default();
        ids.insert(field.grid, 0);
        ids.insert(full, 1);
        let mut id = |g: Grid| {
            let n = ids.len() as u32;
            *ids.entry(g).or_insert(n)
        };
        let mut moves: Vec<(u32, u32)> = edges.iter().map(|&(a, p, b)| (id(a) << 3 | p as u32, id(b))).collect();
        moves.sort_unstable();
        moves.dedup();
        moves.shrink_to_fit();
        Stack { moves, nodes: ids.len() as u32, full: 1 }
    }

    fn from(&self, node: u32) -> &[(u32, u32)] {
        let a = self.moves.partition_point(|m| m.0 >> 3 < node);
        let n = self.moves[a..].iter().take_while(|m| m.0 >> 3 == node).count();
        &self.moves[a..a + n]
    }

    pub fn graph(&self) -> StackGraph {
        StackGraph::from_edges(self.nodes as usize, 0, self.full, self.moves.iter().map(|&(a, b)| (a >> 3, a as u8 & 7, b)).collect())
    }

    /// Every order in which the pieces can be stacked (hold ignored), sorted, each once.
    pub fn for_each_order(&self, mut f: impl FnMut(&[u8])) {
        fn walk(stack: &Stack, nodes: &[u32], order: &mut Seq, f: &mut impl FnMut(&[u8])) {
            if nodes.contains(&stack.full) {
                f(order);
                return;
            }
            let mut to: [Vec<u32>; 7] = Default::default();
            for &node in nodes {
                for &(a, b) in stack.from(node) {
                    to[(a & 7) as usize].push(b);
                }
            }
            for (p, mut set) in to.into_iter().enumerate() {
                if set.is_empty() {
                    continue;
                }
                set.sort_unstable();
                set.dedup();
                order.push(p as u8);
                walk(stack, &set, order, f);
                order.pop();
            }
        }
        if !self.moves.is_empty() {
            walk(self, &[0], &mut Vec::new(), &mut f);
        }
    }
}

pub struct HoldUniverse {
    use_hold: bool,
    /// Every sequence that may be reported; its leaves are the indexes in the bitsets.
    pub all: SeqDfa,
    /// Sequences that count in the total but are too short to be reported (from pattern lines
    /// shorter than the others).
    short: u64,
    /// The stack orders that count.
    valid: Option<SeqDfa>,
}

impl HoldUniverse {
    /// `need`: pieces the field takes.
    pub fn new(patterns: &[Pattern], need: usize, use_hold: bool) -> HoldUniverse {
        if !use_hold {
            return HoldUniverse { use_hold, all: SeqDfa::new(&Sequences::new(patterns.to_vec(), need)), short: 0, valid: None };
        }
        let depth = patterns.iter().map(Pattern::len).max().unwrap_or(0);
        if need >= depth {
            let all = hold_outputs(patterns, need);
            return HoldUniverse { use_hold, valid: Some(all.clone()), all, short: 0 };
        }
        let (long, short): (Vec<Pattern>, Vec<Pattern>) = patterns.iter().cloned().partition(|p| p.len() > need);
        let short = if short.is_empty() { 0 } else { hold_outputs(&short, need).count[0] };
        HoldUniverse { use_hold, all: hold_outputs(&long, need + 1), short, valid: Some(hold_outputs(patterns, need)) }
    }

    pub fn len(&self) -> u64 {
        self.all.count[0] + self.short
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Sequences covered by a solution, as a bitset over the leaves of `all`.
    pub fn covered(&self, stack: &Stack) -> Bits {
        match &self.valid {
            None => evaluate_serial(&stack.graph(), &self.all, false),
            Some(valid) => evaluate_serial(&Self::restricted(stack, valid), &self.all, self.use_hold),
        }
    }

    /// The moves of `stack` that belong to an order of `valid`: a node is a field and a state of `valid`.
    fn restricted(stack: &Stack, valid: &SeqDfa) -> StackGraph {
        let mut ids: FxHashMap<(u32, u32), u32> = FxHashMap::default();
        let mut list = vec![(0u32, 0u32), (stack.full, 0)];
        ids.insert(list[0], 0);
        let mut edges = Vec::new();
        let mut i = 0;
        while i < list.len() {
            let (node, state) = list[i];
            if node != stack.full {
                for &(a, to) in stack.from(node) {
                    let after = valid.next[state as usize][(a & 7) as usize];
                    if after == NO_STATE {
                        continue;
                    }
                    let id = if to == stack.full {
                        1
                    } else {
                        *ids.entry((to, after)).or_insert_with(|| {
                            list.push((to, after));
                            list.len() as u32 - 1
                        })
                    };
                    edges.push((i as u32, (a & 7) as u8, id));
                }
            }
            i += 1;
        }
        StackGraph::from_edges(list.len(), 0, 1, edges)
    }

    /// Whether `order` is one of the stack orders that count (solution-finder's `validPieces`).
    pub fn is_valid(&self, order: &[u8]) -> bool {
        let dfa = self.valid.as_ref().unwrap_or(&self.all);
        let end = order.iter().try_fold(0u32, |q, &p| Some(dfa.next[q as usize][p as usize]).filter(|&n| n != NO_STATE));
        end.is_some_and(|q| dfa.is_leaf(q))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use explicit::*;

    /// The same sets, listed.
    mod explicit {
        use super::Seq;
        use crate::piece::Piece;
        use rustc_hash::{FxHashMap, FxHashSet};

        fn key(seq: &[u8]) -> u64 {
            seq.iter().fold(0u64, |acc, &p| acc << 4 | (p as u64 + 1))
        }

        /// Orders in which `blocks[..to_depth]` can come out of the hold (the first `to_depth` pieces
        /// are drawn; with `to_depth < blocks.len()` one more piece may replace the held one).
        pub fn forward_blocks(blocks: &[u8], to_depth: usize) -> Vec<Seq> {
            if to_depth == 0 {
                return Vec::new();
            }
            if blocks.len() == 1 {
                return vec![vec![blocks[0]]];
            }
            let mut c: Vec<Seq> = vec![vec![blocks[0], blocks[1]], vec![blocks[1], blocks[0]]];
            for &piece in blocks.iter().take(to_depth).skip(2) {
                for i in 0..c.len() {
                    let mut held = c[i].clone();
                    let n = c[i].len();
                    c[i].insert(n - 1, piece);
                    held.push(piece);
                    c.push(held);
                }
            }
            if to_depth < blocks.len() {
                let piece = blocks[to_depth];
                for i in 0..c.len() {
                    let kept = c[i].clone();
                    let n = c[i].len();
                    c[i][n - 1] = piece;
                    c.push(kept);
                }
            }
            c
        }

        /// Input orders (as indexes into the output order, `-1` = a piece nobody asked for) that the hold
        /// can turn into an output of `to_depth` pieces.
        pub fn reverse_indexes(to_depth: usize, from_depth: usize) -> Vec<Vec<i32>> {
            if to_depth == 0 {
                return vec![vec![-1; from_depth]];
            }
            #[derive(Clone)]
            struct Order {
                blocks: Vec<i32>,
                stock: usize,
            }
            let stock = |o: &mut Order, n: i32| {
                o.blocks.insert(o.stock, n);
                o.stock = o.blocks.len();
            };
            let mut candidates = vec![Order { blocks: Vec::new(), stock: 0 }];
            for depth in 0..from_depth {
                let number = if depth < to_depth { depth as i32 } else { -1 };
                if depth < from_depth - 1 {
                    for i in 0..candidates.len() {
                        let mut held = candidates[i].clone();
                        candidates[i].blocks.push(number);
                        stock(&mut held, number);
                        candidates.push(held);
                    }
                } else {
                    for o in &mut candidates {
                        stock(o, number);
                    }
                }
            }
            candidates.into_iter().map(|o| o.blocks).collect()
        }

        pub struct Listed {
            use_hold: bool,
            need: usize,
            reduced: bool,
            valid: FxHashSet<u64>,
            /// Every sequence that may be reported, with its index in the bitsets.
            all: FxHashMap<u64, u32>,
            reverse: Vec<Vec<i32>>,
        }

        impl Listed {
            /// `sequences`: every sequence of the patterns; `need`: pieces the field takes.
            pub fn new(sequences: &[Vec<Piece>], need: usize, use_hold: bool) -> Listed {
                let seqs: Vec<Seq> = sequences.iter().map(|s| s.iter().map(|p| p.index() as u8).collect()).collect();
                let depth = seqs.iter().map(Vec::len).max().unwrap_or(0);
                let reduced = use_hold && need < depth;
                let with_hold = |d: usize| -> FxHashSet<Seq> {
                    let mut out = FxHashSet::default();
                    for s in &seqs {
                        let d = d.min(s.len());
                        for mut o in forward_blocks(s, d) {
                            o.truncate(d);
                            out.insert(o);
                        }
                    }
                    out
                };
                let prefixed = |d: usize| -> FxHashSet<Seq> { seqs.iter().map(|s| s[..d.min(s.len())].to_vec()).collect() };
                let all_pieces: FxHashSet<Seq> = if use_hold {
                    with_hold(if need < depth { need + 1 } else { need })
                } else if need < depth {
                    prefixed(need)
                } else {
                    seqs.iter().cloned().collect()
                };
                let valid: FxHashSet<Seq> = if reduced { with_hold(need) } else { all_pieces.clone() };
                let mut ordered: Vec<&Seq> = all_pieces.iter().collect();
                ordered.sort();
                let all = ordered.iter().enumerate().map(|(i, s)| (key(s), i as u32)).collect();
                let reverse = if reduced {
                    reverse_indexes(need, need + 1)
                } else if use_hold {
                    reverse_indexes(need, need)
                } else {
                    Vec::new()
                };
                Listed { use_hold, need, reduced, valid: valid.iter().map(|s| key(s)).collect(), all, reverse }
            }

            pub fn len(&self) -> u64 {
                self.all.len() as u64
            }

            /// Sequences covered by a solution that can be stacked in each of `orders` (hold ignored).
            pub fn covered_sequences(&self, orders: &FxHashSet<Seq>) -> FxHashSet<Seq> {
                let mut out = FxHashSet::default();
                self.for_each_covered(orders, |seq| {
                    if self.all.contains_key(&key(seq)) {
                        out.insert(seq.to_vec());
                    }
                });
                out
            }

            /// Whether `order` is one of the stack orders that count (solution-finder's `validPieces`).
            pub fn is_valid(&self, order: &[u8]) -> bool {
                self.valid.contains(&key(order))
            }

            fn for_each_covered(&self, orders: &FxHashSet<Seq>, mut set: impl FnMut(&[u8])) {
                for order in orders {
                    if !self.is_valid(order) {
                        continue;
                    }
                    if !self.use_hold {
                        set(order);
                        continue;
                    }
                    for indexes in &self.reverse {
                        let mut seq: Seq = indexes.iter().map(|&i| if i < 0 { u8::MAX } else { order[i as usize] }).collect();
                        match seq.iter().position(|&p| p == u8::MAX) {
                            None => set(&seq),
                            Some(null) => {
                                for piece in 0..7 {
                                    seq[null] = piece;
                                    set(&seq);
                                }
                            }
                        }
                    }
                }
                let _ = (self.need, self.reduced);
            }
        }
    }

    #[test]
    fn forward_two_pieces_swap() {
        assert_eq!(forward_blocks(&[1, 2], 2), vec![vec![1, 2], vec![2, 1]]);
    }

    #[test]
    fn forward_three_pieces() {
        let mut got = forward_blocks(&[1, 2, 3], 3);
        got.sort();
        assert_eq!(got, vec![vec![1, 2, 3], vec![1, 3, 2], vec![2, 1, 3], vec![2, 3, 1]]);
    }

    #[test]
    fn reverse_of_one_piece_without_spare() {
        assert_eq!(reverse_indexes(1, 1), vec![vec![0]]);
    }

    /// The automaton knows the same sequences and covers the same ones as the listed sets, for
    /// solutions with random moves.
    #[test]
    fn automaton_equals_the_listed_sets() {
        use crate::pattern::parse_patterns;
        use rustc_hash::FxHashSet;
        let mut seed = 1u64;
        let mut random = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for lines in [vec!["*p4"], vec!["*p5"], vec!["[TIO]!,*p3"], vec!["TT,*p2"], vec!["TIO,*p2", "*p4", "[SZ]!,L"], vec!["IOT,L,S,Z"], vec!["T,I,T"]] {
            for need in 1..=4usize {
                for use_hold in [true, false] {
                    let patterns = parse_patterns(lines.iter().copied()).unwrap();
                    if patterns.iter().any(|p| p.len() < need) {
                        continue;
                    }
                    let what = format!("{lines:?} {need} {use_hold}");
                    let sequences = Sequences::new(patterns.clone(), usize::MAX).distinct_sequences();
                    let listed = Listed::new(&sequences, need, use_hold);
                    let universe = HoldUniverse::new(&patterns, need, use_hold);
                    assert_eq!(universe.len(), listed.len(), "{what}");
                    for _ in 0..20 {
                        // Layers of three fields each; a move goes to any field of the next layer.
                        let field = FieldDef { height: 1, grid: 0 };
                        let grid = |layer: usize, i: u64| -> Grid {
                            if layer == 0 { 0 } else if layer == need { area_mask(1) } else { (layer as Grid) << 2 | i as Grid }
                        };
                        let edges: Vec<(Grid, u8, Grid)> = (0..need * 12)
                            .map(|k| (grid(k % need, random(3)), random(7) as u8, grid(k % need + 1, random(3))))
                            .collect();
                        let stack = Stack::new(&field, &edges);
                        let mut orders: FxHashSet<Seq> = FxHashSet::default();
                        stack.for_each_order(|o| assert!(orders.insert(o.to_vec()), "{what}: twice"));
                        for o in &orders {
                            assert_eq!(universe.is_valid(o), listed.is_valid(o), "{what} {o:?}");
                        }
                        let bits = universe.covered(&stack);
                        let mut got: Vec<Seq> = Vec::new();
                        universe.all.for_each_sequence(&bits, |s| got.push(s.to_vec()));
                        let mut want: Vec<Seq> = listed.covered_sequences(&orders).into_iter().collect();
                        want.sort();
                        assert_eq!(got, want, "{what}");
                    }
                }
            }
        }
    }
}
