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
use crate::mirror::{Half, MirrorPairs, mirror_grid};
use crate::pack::{PackPiece, Packer};
use crate::path::piece_counts;
use crate::pattern::{CounterFilter, NO_STATE, Pattern, SeqDfa, Sequences};
use crate::piece::Piece;
use crate::preview::evaluate_seen;
use crate::reach::Movement;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(crate) const NONE: u32 = u32::MAX;
pub(crate) const NO_HOLD: u8 = 7;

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
        Self::build_with(field, movement, counters, lut, true)
    }

    /// `use_mirror`: on a symmetric field, check one of every mirrored pair of piece sets.
    fn build_with(field: &FieldDef, movement: &Movement, counters: &CounterFilter, lut: Option<&Lut>, use_mirror: bool) -> Result<StackGraph, String> {
        let packer = Packer::new(field);
        let dummy = Sequences::new(Vec::new(), 0);
        let ctx = BuildContext { field, movement, sequences: &dummy, use_hold: false, line_clear: true };
        let need = field.empty_cells() as usize / 4;
        let lut = lut.filter(|l| l.pieces == need && l.applies(field, movement));
        // One list per thread, kept across tasks: merging lists later repeats the work of every task.
        let sets: Vec<Mutex<EdgeSet>> = (0..rayon::current_num_threads()).map(|_| Mutex::new(EdgeSet::new())).collect();
        let own_set = || sets[rayon::current_thread_index().unwrap_or(0)].lock().expect("no worker panicked");
        let refs = |set: &[u32]| -> Vec<&PackPiece> { set.iter().map(|&i| &packer.pieces[i as usize]).collect() };
        if let Some(lut) = lut {
            lut.check_packer(&packer)?;
            lut.sets(counters).for_each_init(Builder::new, |builder, set| {
                let pieces: Vec<&PackPiece> = set.iter().map(|&i| &packer.pieces[i as usize]).collect();
                own_set().add_set(builder, &ctx, &pieces);
            });
        } else {
            let tasks = packer.split(counters, rayon::current_num_threads() * 32);
            let pairs = if use_mirror { MirrorPairs::new(&packer, movement, counters) } else { None };
            tasks.par_iter().with_max_len(1).for_each_init(Builder::new, |builder, task| {
                let mut part = own_set();
                let (mut own, mut image) = (Vec::new(), Vec::new());
                packer.search(task, counters, &mut |chosen| {
                    let Some(pairs) = &pairs else {
                        part.add_set(builder, &ctx, &refs(chosen));
                        return;
                    };
                    let ctx = BuildContext { movement: &pairs.movement, ..ctx };
                    match pairs.half(chosen, &mut own, &mut image) {
                        Half::Skip => {}
                        Half::Single => part.add_set(builder, &ctx, &refs(chosen)),
                        Half::Pair => part.add_pair(builder, &ctx, &refs(chosen), &refs(&image)),
                    }
                });
            });
        }
        let parts: Vec<(usize, Vec<Edge>)> = sets.into_par_iter().map(|set| set.into_inner().expect("no worker panicked").finish()).collect();
        let piece_sets = parts.iter().map(|(sets, _)| sets).sum();
        let edges = merge_sorted(parts.into_iter().map(|(_, edges)| edges).collect());
        Ok(Self::from_sorted_edges(field, piece_sets, edges))
    }

    /// The graph of one worker's or one piece set's edges `(from, piece, to)`.
    pub fn from_parts(field: &FieldDef, parts: Vec<(usize, Vec<(Grid, u8, Grid)>)>) -> StackGraph {
        let piece_sets = parts.iter().map(|(s, _)| s).sum();
        let mut edges: Vec<Edge> = parts.into_iter().flat_map(|(_, e)| e).map(|(a, p, b)| edge(a, p, b)).collect();
        edges.par_sort_unstable();
        edges.dedup();
        Self::from_sorted_edges(field, piece_sets, edges)
    }

    /// `edges` must be sorted and free of duplicates.
    fn from_sorted_edges(field: &FieldDef, piece_sets: usize, edges: Vec<Edge>) -> StackGraph {
        let full = field.grid | area_mask(field.height);
        let mut grids: Vec<Grid> = Vec::with_capacity(edges.len() + 2);
        grids.push(field.grid);
        grids.push(full);
        // Sources are sorted within each piece, so most repeats are skipped here already.
        let mut last = None;
        for &(a, _) in &edges {
            let a = a & GRID_MASK;
            if last != Some(a) {
                grids.push(a);
                last = Some(a);
            }
        }
        grids.extend(edges.iter().map(|&(_, b)| b));
        grids.par_sort_unstable();
        grids.dedup();
        grids.shrink_to_fit();

        let mut graph = StackGraph { grids, offsets: Vec::new(), targets: Vec::with_capacity(edges.len()), start: 0, full: 0, piece_sets };
        let mut offsets = vec![0u32; graph.grids.len() * 8 + 1];
        let ids: Vec<(u32, u32)> =
            edges.par_iter().map(|&(a, b)| (graph.node(a & GRID_MASK) * 8 + (a >> PIECE_SHIFT) as u32, graph.node(b))).collect();
        for &(a, _) in &ids {
            offsets[a as usize + 1] += 1;
        }
        for i in 1..offsets.len() {
            offsets[i] += offsets[i - 1];
        }
        let mut targets = vec![0u32; edges.len()];
        let mut fill = offsets.clone();
        for &(a, b) in &ids {
            let slot = &mut fill[a as usize];
            targets[*slot as usize] = b;
            *slot += 1;
        }
        graph.offsets = offsets;
        graph.targets = targets;
        graph.start = graph.node(field.grid);
        graph.full = graph.node(full);
        graph
    }
}

/// A move between two fields: the source with the piece in its top byte, and the target.
/// Fields use the low `WIDTH * MAX_HEIGHT` bits; packing keeps an edge at 32 bytes.
type Edge = (Grid, Grid);
const PIECE_SHIFT: u32 = 120;
const GRID_MASK: Grid = (1 << PIECE_SHIFT) - 1;
const _: () = assert!(crate::field::WIDTH * crate::field::MAX_HEIGHT <= PIECE_SHIFT as usize);

fn edge(from: Grid, piece: u8, to: Grid) -> Edge {
    (from | (piece as Grid) << PIECE_SHIFT, to)
}

/// Edges collected by one worker, deduplicated whenever they double, so memory follows the
/// distinct edges rather than every edge of every piece set.
struct EdgeSet {
    piece_sets: usize,
    edges: Vec<Edge>,
    limit: usize,
    /// The last edge seen in each slot: neighbouring piece sets repeat most of their edges.
    recent: Vec<Edge>,
}

impl EdgeSet {
    const START: usize = 1 << 20;
    const RECENT: usize = 1 << 16;

    fn new() -> EdgeSet {
        EdgeSet { piece_sets: 0, edges: Vec::new(), limit: Self::START, recent: Vec::new() }
    }

    fn push(&mut self, e: Edge) {
        if self.recent.is_empty() {
            self.recent = vec![(Grid::MAX, 0); Self::RECENT];
        }
        let mix = (e.0 as u64 ^ (e.0 >> 64) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (e.1 as u64 ^ (e.1 >> 64) as u64);
        let slot = &mut self.recent[(mix.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as usize & (Self::RECENT - 1)];
        if *slot != e {
            *slot = e;
            self.edges.push(e);
        }
    }

    fn add_set(&mut self, builder: &mut Builder, ctx: &BuildContext, pieces: &[&PackPiece]) {
        if builder.stack_graph(ctx, pieces, &mut |from, p, to| self.push(edge(from, p.piece as u8, to))) {
            self.piece_sets += 1;
        }
        self.shrink();
    }

    /// `pieces` and their mirror image on a symmetric field.
    fn add_pair(&mut self, builder: &mut Builder, ctx: &BuildContext, pieces: &[&PackPiece], image: &[&PackPiece]) {
        let mut found: Vec<Edge> = Vec::new();
        let stackable = builder.stack_graph(ctx, pieces, &mut |from, p, to| found.push(edge(from, p.piece as u8, to)));
        self.piece_sets += stackable as usize;
        for &e in &found {
            self.push(e);
        }
        if builder.mirror_differs() {
            self.add_set(builder, ctx, image);
            return;
        }
        self.piece_sets += stackable as usize;
        let height = ctx.field.height;
        for (a, b) in found {
            let piece = Piece::from_index((a >> PIECE_SHIFT) as usize).mirrored();
            self.push(edge(mirror_grid(a & GRID_MASK, height), piece as u8, mirror_grid(b, height)));
        }
        self.shrink();
    }

    fn shrink(&mut self) {
        if self.edges.len() > self.limit {
            self.edges.sort_unstable();
            self.edges.dedup();
            self.limit = (self.edges.len() * 2).max(Self::START);
        }
    }

    fn finish(mut self) -> (usize, Vec<Edge>) {
        self.edges.sort_unstable();
        self.edges.dedup();
        self.edges.shrink_to_fit();
        (self.piece_sets, self.edges)
    }
}

/// Sorted lists as one sorted list without repeats.
fn merge_sorted(lists: Vec<Vec<Edge>>) -> Vec<Edge> {
    let mut lists = lists.into_iter();
    let mut edges = lists.next().unwrap_or_default();
    for list in lists {
        edges.extend_from_slice(&list);
    }
    edges.par_sort_unstable();
    edges.dedup();
    edges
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
        if len == 0 {
            return 0;
        }
        let (a, b) = ((start / 64) as usize, ((start + len - 1) / 64) as usize);
        let first = u64::MAX << (start % 64);
        let last = u64::MAX >> (63 - (start + len - 1) % 64);
        if a == b {
            return (self.words[a] & first & last).count_ones() as u64;
        }
        let middle: u64 = self.words[a + 1..b].iter().map(|w| w.count_ones() as u64).sum();
        (self.words[a] & first).count_ones() as u64 + middle + (self.words[b] & last).count_ones() as u64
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

    /// `self[start..start + len] = other[start..start + len]`.
    pub fn copy_range(&mut self, other: &Bits, start: u64, len: u64) {
        if len == 0 {
            return;
        }
        let (a, b) = ((start / 64) as usize, ((start + len - 1) / 64) as usize);
        for i in a..=b {
            let mut mask = u64::MAX;
            if i == a {
                mask &= u64::MAX << (start % 64);
            }
            if i == b {
                mask &= u64::MAX >> (63 - (start + len - 1) % 64);
            }
            self.words[i] = self.words[i] & !mask | other.words[i] & mask;
        }
    }

    /// Some bit in `start..start + len` is set (stops at the first one).
    pub fn any_in(&self, start: u64, len: u64) -> bool {
        if len == 0 {
            return false;
        }
        let (a, b) = ((start / 64) as usize, ((start + len - 1) / 64) as usize);
        let first = u64::MAX << (start % 64);
        let last = u64::MAX >> (63 - (start + len - 1) % 64);
        if a == b {
            return self.words[a] & first & last != 0;
        }
        self.words[a] & first != 0 || self.words[a + 1..b].iter().any(|&w| w != 0) || self.words[b] & last != 0
    }

    /// Calls `f` with every set bit in `from..to`, in order.
    pub fn for_each_in(&self, from: u64, to: u64, mut f: impl FnMut(u64)) {
        for i in from / 64..to.div_ceil(64) {
            let mut w = self.words[i as usize];
            while w != 0 {
                let at = i * 64 + w.trailing_zeros() as u64;
                w &= w - 1;
                if at >= from && at < to {
                    f(at);
                }
            }
        }
    }

    /// Every bit in `start..start + len` is set (stops at the first clear bit).
    pub fn range_full(&self, start: u64, len: u64) -> bool {
        if len == 0 {
            return true;
        }
        let (a, b) = ((start / 64) as usize, ((start + len - 1) / 64) as usize);
        let first = u64::MAX << (start % 64);
        let last = u64::MAX >> (63 - (start + len - 1) % 64);
        if a == b {
            return !self.words[a] & first & last == 0;
        }
        !self.words[a] & first == 0 && self.words[a + 1..b].iter().all(|&w| w == u64::MAX) && !self.words[b] & last == 0
    }
}

pub(crate) struct Eval<'a> {
    graph: &'a StackGraph,
    dfa: &'a SeqDfa,
    use_hold: bool,
    memo: FxHashMap<(u32, u8, u32), Rc<Bits>>,
}

impl<'a> Eval<'a> {
    const MEMO_MAX_BITS: u64 = 1 << 14;
    const MEMO_MAX_ENTRIES: usize = 1 << 22;

    pub(crate) fn new(graph: &'a StackGraph, dfa: &'a SeqDfa, use_hold: bool) -> Eval<'a> {
        Eval { graph, dfa, use_hold, memo: FxHashMap::default() }
    }

    fn has_move(&self, node: u32, piece: u8, to: u32) -> bool {
        self.graph.moves(node, piece).contains(&to)
    }

    /// OR the successful sequences below `q` (restricted to `prefix`) into `out[offset..]`.
    pub(crate) fn solve_into(&mut self, node: u32, hold: u8, q: u32, prefix: &[u8], out: &mut Bits, offset: u64) {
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

    pub(crate) fn prefix_count(&self, mut q: u32, prefix: &[u8]) -> u64 {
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
    let mut eval = Eval::new(graph, dfa, use_hold);
    eval.solve_into(graph.start, NO_HOLD, 0, &[], &mut success, 0);
    success
}

/// Like [`evaluate_serial`] for the sequences that start with `prefix` only; the bits are those of
/// the leaves below it.
pub fn evaluate_prefix(graph: &StackGraph, dfa: &SeqDfa, use_hold: bool, prefix: &[u8]) -> Bits {
    let mut eval = Eval::new(graph, dfa, use_hold);
    let mut bits = Bits::zeros(eval.prefix_count(0, prefix));
    if graph.start != NONE && graph.full != NONE {
        eval.solve_into(graph.start, NO_HOLD, 0, prefix, &mut bits, 0);
    }
    bits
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
        .with_max_len(1)
        .map(|prefix| {
            let bits = evaluate_prefix(graph, dfa, use_hold, &prefix);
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
    /// Pieces seen after the one in play; `None` = the whole order is known.
    pub next: Option<usize>,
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

    let success = match request.next {
        Some(next) => evaluate_seen(&graph, &dfa, request.use_hold, next),
        None => evaluate(&graph, &dfa, request.use_hold),
    };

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kicks::RotationSystem;
    use crate::pattern::parse_patterns;
    use crate::reach::DropType;

    /// Checking one of every mirrored pair of piece sets finds the same moves as checking all.
    #[test]
    fn mirrored_pairs_give_the_whole_graph() {
        let row = 0b11_0000_0011u128;
        let field = FieldDef { height: 4, grid: (0..4).fold(0, |g, y| g | row << (y * 10)) };
        for system in [RotationSystem::srs(), RotationSystem::srs_plus()] {
            let movement = Movement::new(system, DropType::Softdrop).unwrap();
            let counters = |p: &str| CounterFilter::new(Sequences::new(parse_patterns([p]).unwrap(), 7).maximal_counters());
            let packer = Packer::new(&field);
            assert!(MirrorPairs::new(&packer, &movement, &counters("*p7")).is_some());
            assert!(MirrorPairs::new(&packer, &movement, &counters("[TIJOSZ]p6")).is_none());
            for pattern in ["*p7", "[LJSZ]p4,*p3"] {
                let [half, all] = [true, false].map(|m| StackGraph::build_with(&field, &movement, &counters(pattern), None, m).unwrap());
                assert!(all.piece_sets > 100);
                assert_eq!((half.piece_sets, half.start, half.full), (all.piece_sets, all.start, all.full));
                assert!(half.grids == all.grids && half.offsets == all.offsets && half.targets == all.targets);
            }
        }
    }
}
