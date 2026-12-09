//! The `percent` command: the perfect-clear success rate over all piece sequences.
//!
//! 1. Every perfect-clear piece set is enumerated (as in `path`), and for those that
//!    can be stacked at all, every move that keeps the set completable is recorded.
//!    The union is a DAG of fields (`StackGraph`): a field can still be cleared
//!    exactly when it has a path to the full field.
//! 2. The distinct sequences form a deterministic automaton (`SeqDfa`). For a
//!    state `(field, hold, automaton state)` the set of successful sequences below
//!    it is a bitset over the automaton's leaves; small ones are memoized. The
//!    answer for all sequences is computed once instead of per sequence.

use crate::buildup::{BuildContext, Builder};
use crate::field::{FieldDef, Grid, area_mask};
use crate::lut::Lut;
use crate::pack::{PackPiece, Packer};
use crate::path::piece_counts;
use crate::pattern::{CounterFilter, NO_STATE, Pattern, SeqDfa, Sequences};
use crate::piece::Piece;
use crate::reach::Movement;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const NONE: u32 = u32::MAX;
const NO_HOLD: u8 = 7;

/// Fields reachable while stacking some perfect-clear piece set, and the moves between them.
pub struct StackGraph {
    pub grids: Vec<Grid>,
    /// `offsets[node * 8 + piece] .. offsets[node * 8 + piece + 1]` indexes `targets`.
    offsets: Vec<u32>,
    targets: Vec<u32>,
    pub start: u32,
    pub full: u32,
    pub piece_sets: usize,
}

impl StackGraph {
    fn node(&self, grid: Grid) -> u32 {
        self.grids.binary_search(&grid).map_or(NONE, |i| i as u32)
    }

    #[inline]
    pub fn moves(&self, node: u32, piece: u8) -> &[u32] {
        let i = node as usize * 8 + piece as usize;
        &self.targets[self.offsets[i] as usize..self.offsets[i + 1] as usize]
    }

    /// A graph from explicit edges `(from, piece, to)` over node ids `0..nodes`.
    pub fn from_edges(nodes: usize, start: u32, full: u32, mut edges: Vec<(u32, u8, u32)>) -> StackGraph {
        edges.sort_unstable();
        edges.dedup();
        let mut offsets = vec![0u32; nodes * 8 + 1];
        for &(a, p, _) in &edges {
            offsets[a as usize * 8 + p as usize + 1] += 1;
        }
        for i in 1..offsets.len() {
            offsets[i] += offsets[i - 1];
        }
        let targets = edges.iter().map(|&(_, _, b)| b).collect();
        StackGraph { grids: Vec::new(), offsets, targets, start, full, piece_sets: 1 }
    }

    /// Build the graph for perfect clears of `field` using piece multisets allowed by `counters`.
    pub fn build(field: &FieldDef, movement: &Movement, counters: &CounterFilter, lut: Option<&Lut>) -> Result<StackGraph, String> {
        let packer = Packer::new(field);
        let dummy = Sequences::new(Vec::new(), 0);
        let ctx = BuildContext { field, movement, sequences: &dummy, use_hold: false, line_clear: true };
        let need = field.empty_cells() as usize / 4;
        let lut = lut.filter(|l| l.pieces == need && l.applies(field, movement));
        let parts: Vec<(usize, Vec<(Grid, u8, Grid)>)> = if let Some(lut) = lut {
            lut.check_packer(&packer)?;
            lut.sets(counters)
                .fold(
                    || (Builder::new(), 0usize, Vec::new()),
                    |(mut builder, mut sets, mut edges), set| {
                        let pieces: Vec<&PackPiece> = set.iter().map(|&i| &packer.pieces[i as usize]).collect();
                        if builder.stack_graph(&ctx, &pieces, &mut |from, p, to| edges.push((from, p.piece as u8, to))) {
                            sets += 1;
                        }
                        if edges.len() > 1 << 20 {
                            edges.sort_unstable();
                            edges.dedup();
                        }
                        (builder, sets, edges)
                    },
                )
                .map(|(_, sets, mut edges)| {
                    edges.sort_unstable();
                    edges.dedup();
                    (sets, edges)
                })
                .collect()
        } else {
            Self::search_parts(&packer, &ctx, counters)
        };
        Ok(Self::from_parts(field, parts))
    }

    fn search_parts(packer: &Packer, ctx: &BuildContext, counters: &CounterFilter) -> Vec<(usize, Vec<(Grid, u8, Grid)>)> {
        let tasks = packer.split(counters, rayon::current_num_threads() * 32);
        tasks
            .par_iter()
            .map_init(Builder::new, |builder, task| {
                let mut edges = Vec::new();
                let mut sets = 0;
                packer.search(task, counters, &mut |chosen| {
                    let pieces: Vec<&PackPiece> = chosen.iter().map(|&i| &packer.pieces[i as usize]).collect();
                    if builder.stack_graph(ctx, &pieces, &mut |from, p, to| edges.push((from, p.piece as u8, to))) {
                        sets += 1;
                    }
                });
                edges.sort_unstable();
                edges.dedup();
                (sets, edges)
            })
            .collect()
    }

    pub fn from_parts(field: &FieldDef, parts: Vec<(usize, Vec<(Grid, u8, Grid)>)>) -> StackGraph {
        let piece_sets = parts.iter().map(|(s, _)| s).sum();
        let mut edges: Vec<(Grid, u8, Grid)> = parts.into_iter().flat_map(|(_, e)| e).collect();
        edges.par_sort_unstable();
        edges.dedup();

        let mut grids: Vec<Grid> = Vec::with_capacity(edges.len() + 2);
        grids.push(field.grid);
        let full = field.grid | area_mask(field.height);
        grids.push(full);
        for &(a, _, b) in &edges {
            grids.push(a);
            grids.push(b);
        }
        grids.par_sort_unstable();
        grids.dedup();

        let mut graph = StackGraph { grids, offsets: Vec::new(), targets: Vec::with_capacity(edges.len()), start: 0, full: 0, piece_sets };
        let mut offsets = vec![0u32; graph.grids.len() * 8 + 1];
        for &(a, p, _) in &edges {
            offsets[graph.node(a) as usize * 8 + p as usize + 1] += 1;
        }
        for i in 1..offsets.len() {
            offsets[i] += offsets[i - 1];
        }
        let mut targets = vec![0u32; edges.len()];
        let mut fill = offsets.clone();
        for &(a, p, b) in &edges {
            let slot = &mut fill[graph.node(a) as usize * 8 + p as usize];
            targets[*slot as usize] = graph.node(b);
            *slot += 1;
        }
        graph.offsets = offsets;
        graph.targets = targets;
        graph.start = graph.node(field.grid);
        graph.full = graph.node(full);
        graph
    }
}

/// A fixed-length bitset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bits {
    pub words: Vec<u64>,
    pub len: u64,
}

impl Bits {
    pub fn zeros(len: u64) -> Bits {
        Bits { words: vec![0; len.div_ceil(64) as usize], len }
    }

    #[inline]
    pub fn get(&self, i: u64) -> bool {
        self.words[(i / 64) as usize] >> (i % 64) & 1 != 0
    }

    pub fn count_range(&self, start: u64, len: u64) -> u64 {
        let mut n = 0;
        let mut i = start;
        let end = start + len;
        while i < end {
            if i.is_multiple_of(64) && i + 64 <= end {
                n += self.words[(i / 64) as usize].count_ones() as u64;
                i += 64;
            } else {
                n += self.get(i) as u64;
                i += 1;
            }
        }
        n
    }

    pub fn set_range(&mut self, start: u64, len: u64) {
        let mut i = start;
        let end = start + len;
        while i < end {
            if i.is_multiple_of(64) && i + 64 <= end {
                self.words[(i / 64) as usize] = u64::MAX;
                i += 64;
            } else {
                self.words[(i / 64) as usize] |= 1 << (i % 64);
                i += 1;
            }
        }
    }

    /// `self[offset..offset + other.len] |= other`.
    pub fn or_at(&mut self, other: &Bits, offset: u64) {
        let shift = offset % 64;
        let base = (offset / 64) as usize;
        for (k, &w) in other.words.iter().enumerate() {
            if w == 0 {
                continue;
            }
            self.words[base + k] |= w << shift;
            if shift != 0 && base + k + 1 < self.words.len() {
                self.words[base + k + 1] |= w >> (64 - shift);
            }
        }
    }

    /// Every bit in `start..start + len` is set (stops at the first clear bit).
    pub fn range_full(&self, start: u64, len: u64) -> bool {
        let end = start + len;
        let mut i = start;
        while i < end {
            if i.is_multiple_of(64) && i + 64 <= end {
                if self.words[(i / 64) as usize] != u64::MAX {
                    return false;
                }
                i += 64;
            } else {
                if !self.get(i) {
                    return false;
                }
                i += 1;
            }
        }
        true
    }
}

struct Eval<'a> {
    graph: &'a StackGraph,
    dfa: &'a SeqDfa,
    use_hold: bool,
    memo: FxHashMap<(u32, u8, u32), Rc<Bits>>,
}

impl Eval<'_> {
    const MEMO_MAX_BITS: u64 = 1 << 14;
    const MEMO_MAX_ENTRIES: usize = 1 << 22;

    fn has_move(&self, node: u32, piece: u8, to: u32) -> bool {
        self.graph.moves(node, piece).contains(&to)
    }

    /// OR the successful sequences below `q` (restricted to `prefix`) into `out[offset..]`.
    fn solve_into(&mut self, node: u32, hold: u8, q: u32, prefix: &[u8], out: &mut Bits, offset: u64) {
        let len = if prefix.is_empty() { self.dfa.count[q as usize] } else { self.prefix_count(q, prefix) };
        if node == self.graph.full {
            out.set_range(offset, len);
            return;
        }
        if self.dfa.is_leaf(q) {
            if hold != NO_HOLD && self.has_move(node, hold, self.graph.full) {
                out.set_range(offset, len);
            }
            return;
        }
        if prefix.is_empty() && len <= Self::MEMO_MAX_BITS {
            let key = (node, hold, q);
            let bits = match self.memo.get(&key) {
                Some(b) => b.clone(),
                None => {
                    let mut b = Bits::zeros(len);
                    self.children_into(node, hold, q, &[], &mut b, 0);
                    let b = Rc::new(b);
                    if self.memo.len() >= Self::MEMO_MAX_ENTRIES {
                        self.memo.clear();
                    }
                    self.memo.insert(key, b.clone());
                    b
                }
            };
            out.or_at(&bits, offset);
            return;
        }
        self.children_into(node, hold, q, prefix, out, offset);
    }

    fn prefix_count(&self, mut q: u32, prefix: &[u8]) -> u64 {
        for &p in prefix {
            q = self.dfa.next[q as usize][p as usize];
            if q == NO_STATE {
                return 0;
            }
        }
        self.dfa.count[q as usize]
    }

    fn children_into(&mut self, node: u32, hold: u8, q: u32, prefix: &[u8], out: &mut Bits, offset: u64) {
        let mut child_offset = offset;
        for p in 0..7u8 {
            if let Some(&first) = prefix.first()
                && first != p
            {
                continue;
            }
            let next = self.dfa.next[q as usize][p as usize];
            if next == NO_STATE {
                continue;
            }
            let rest = if prefix.is_empty() { prefix } else { &prefix[1..] };
            let len = if rest.is_empty() { self.dfa.count[next as usize] } else { self.prefix_count(next, rest) };
            let graph = self.graph;

            // Place the current piece.
            for &to in graph.moves(node, p) {
                self.solve_into(to, hold, next, rest, out, child_offset);
                if out.range_full(child_offset, len) {
                    break;
                }
            }
            if self.use_hold && !out.range_full(child_offset, len) {
                if hold == NO_HOLD {
                    // Put the current piece in hold.
                    self.solve_into(node, p, next, rest, out, child_offset);
                } else {
                    // Place the held piece; the current piece goes to hold.
                    for &to in graph.moves(node, hold) {
                        self.solve_into(to, p, next, rest, out, child_offset);
                        if out.range_full(child_offset, len) {
                            break;
                        }
                    }
                }
            }
            child_offset += len;
        }
    }
}

/// Like [`evaluate`] on one thread with one memo table: for small graphs (one piece set), where
/// sequences that start differently soon meet in the same automaton state.
pub fn evaluate_serial(graph: &StackGraph, dfa: &SeqDfa, use_hold: bool) -> Bits {
    let mut success = Bits::zeros(dfa.count[0]);
    if graph.start == NONE || graph.full == NONE {
        return success;
    }
    let mut eval = Eval { graph, dfa, use_hold, memo: FxHashMap::default() };
    eval.solve_into(graph.start, NO_HOLD, 0, &[], &mut success, 0);
    success
}

/// Successful sequences (bitset over the automaton's leaves) for reaching `graph.full`.
pub fn evaluate(graph: &StackGraph, dfa: &SeqDfa, use_hold: bool) -> Bits {
    let total = dfa.count[0];
    let mut success = Bits::zeros(total);
    if graph.start == NONE || graph.full == NONE {
        return success;
    }
    let mut prefixes: Vec<Vec<u8>> = Vec::new();
    if dfa.is_leaf(0) {
        prefixes.push(Vec::new());
    } else {
        for a in 0..7u8 {
            let qa = dfa.next[0][a as usize];
            if qa == NO_STATE {
                continue;
            }
            if dfa.is_leaf(qa) {
                prefixes.push(vec![a]);
                continue;
            }
            for b in 0..7u8 {
                if dfa.next[qa as usize][b as usize] != NO_STATE {
                    prefixes.push(vec![a, b]);
                }
            }
        }
    }
    let parts: Vec<(Vec<u8>, Bits)> = prefixes
        .into_par_iter()
        .map(|prefix| {
            let mut eval = Eval { graph, dfa, use_hold, memo: FxHashMap::default() };
            let len = eval.prefix_count(0, &prefix);
            let mut bits = Bits::zeros(len);
            eval.solve_into(graph.start, NO_HOLD, 0, &prefix, &mut bits, 0);
            (prefix, bits)
        })
        .collect();
    for (prefix, bits) in parts {
        let pieces: Vec<Piece> = prefix.iter().map(|&p| Piece::from_index(p as usize)).collect();
        let (_, offset) = prefix_position(dfa, &pieces).expect("prefix exists");
        success.or_at(&bits, offset);
    }
    success
}

pub struct PercentRequest<'a> {
    pub field: &'a FieldDef,
    pub patterns: Vec<Pattern>,
    pub use_hold: bool,
    pub movement: &'a Movement,
    /// Precomputed sets for the empty field, used when it applies.
    pub lut: Option<&'a Lut>,
}

pub struct PercentResult {
    pub dfa: SeqDfa,
    pub success: Bits,
    pub need_pieces: usize,
    pub pop_count: usize,
    pub piece_sets: usize,
    pub fields: usize,
    pub search_time: Duration,
}

impl PercentResult {
    pub fn total(&self) -> u64 {
        self.dfa.count[0]
    }

    pub fn succeeded(&self) -> u64 {
        self.success.count_range(0, self.total())
    }

    /// Success count and total for sequences starting with `prefix`.
    pub fn prefix_rate(&self, prefix: &[Piece]) -> Option<(u64, u64)> {
        let (q, offset) = prefix_position(&self.dfa, prefix)?;
        let len = self.dfa.count[q as usize];
        Some((self.success.count_range(offset, len), len))
    }

    /// Failed sequences, in order, at most `limit`.
    pub fn failures(&self, limit: usize) -> Vec<Vec<Piece>> {
        let mut out = Vec::new();
        for i in 0..self.total() {
            if out.len() >= limit {
                break;
            }
            if !self.success.get(i) {
                out.push(self.dfa.sequence_at(0, i));
            }
        }
        out
    }
}

/// Automaton state after `prefix` and the index of its first leaf.
pub fn prefix_position(dfa: &SeqDfa, prefix: &[Piece]) -> Option<(u32, u64)> {
    let mut q = 0u32;
    let mut offset = 0u64;
    for &piece in prefix {
        let row = dfa.next[q as usize];
        if row[piece.index()] == NO_STATE {
            return None;
        }
        for &t in row.iter().take(piece.index()) {
            if t != NO_STATE {
                offset += dfa.count[t as usize];
            }
        }
        q = row[piece.index()];
    }
    Some((q, offset))
}

pub fn run(request: &PercentRequest) -> Result<PercentResult, String> {
    let start = Instant::now();
    let (need, pop) = piece_counts(request.field, &request.patterns, request.use_hold)?;
    let sequences = Sequences::new(request.patterns.clone(), pop);
    let dfa = SeqDfa::new(&sequences);
    let counters = CounterFilter::new(sequences.maximal_counters());
    let graph = StackGraph::build(request.field, request.movement, &counters, request.lut)?;

    let success = evaluate(&graph, &dfa, request.use_hold);

    Ok(PercentResult {
        dfa,
        success,
        need_pieces: need,
        pop_count: pop,
        piece_sets: graph.piece_sets,
        fields: graph.grids.len(),
        search_time: start.elapsed(),
    })
}
