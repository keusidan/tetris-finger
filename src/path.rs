//! The `path` command: list every perfect clear that can be built from the patterns.

use crate::buildup::{BuildContext, Builder, operations};
use crate::field::FieldDef;
use crate::lut::Lut;
use crate::pack::{PackPiece, Packer};
use crate::path_hold::{HoldUniverse, Stack};
use crate::pattern::{CounterFilter, Pattern, SeqDfa, Sequences};
use crate::percent::{Bits, StackGraph, evaluate_serial};
use crate::piece::Placement;
use crate::reach::Movement;
use rayon::prelude::*;
use std::time::{Duration, Instant};

pub struct PathRequest<'a> {
    pub field: &'a FieldDef,
    pub patterns: Vec<Pattern>,
    pub use_hold: bool,
    pub movement: &'a Movement,
    /// Precomputed sets for the empty field, used when it applies.
    pub lut: Option<&'a Lut>,
    /// Also record, for each solution, which sequences it can be built from (needed by [`select_minimal`]).
    pub track_sequences: bool,
    /// `--specified-only`: with `false` the minimal set also counts the sequences reachable by hold.
    pub specified_only: bool,
    /// Also record the sequences covered as given (`--specified-only yes`) when the minimal set uses `specified_only: false`.
    pub track_specified: bool,
    /// Also record how each solution can be stacked ([`PathResult::stacks`]), which `path -f csv` needs.
    pub track_csv: bool,
    /// With `track_sequences`: keep only how many sequences each solution covers
    /// ([`PathResult::covered_counts`] / [`PathResult::specified_counts`]), not the sets. Enough for
    /// the HTML page; the sets take `sequences / 8` bytes per solution.
    pub counts_only: bool,
    /// With `track_sequences`: also keep the sets in a small form ([`PathResult::cover_sets`]),
    /// whatever `counts_only` says.
    pub cover_sets: bool,
}

/// One perfect clear: the piece operations in a valid build order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Solution {
    pub operations: Vec<Placement>,
}

impl Solution {
    /// `T,0,4,1;I,L,9,1;...` (solution-finder's CSV line with `--key none`).
    pub fn to_csv_line(&self) -> String {
        self.operations.iter().map(|op| op.to_string()).collect::<Vec<_>>().join(";")
    }
}

#[derive(Debug)]
pub struct PathStats {
    pub need_pieces: usize,
    pub pop_count: usize,
    pub candidates: usize,
    pub search_time: Duration,
    /// The LUT answered the tiling part of the search.
    pub used_lut: bool,
}

pub struct PathResult {
    pub solutions: Vec<Solution>,
    /// Same solutions and order as `solutions`; empty unless `track_sequences`.
    pub covered: Vec<Bits>,
    /// Sequences each solution covers as given; only filled when `track_specified` is set and
    /// `specified_only` is false (otherwise `covered` is already this).
    pub specified: Vec<Bits>,
    /// Same order as `solutions`; empty unless `track_csv`.
    pub stacks: Vec<Stack>,
    /// Same sets and order as `covered`; empty unless [`PathRequest::cover_sets`].
    pub cover_sets: Vec<CoverSet>,
    /// Number of sequences in each of `covered` (also filled with `counts_only`).
    pub covered_counts: Vec<u64>,
    /// Number of sequences in each of `specified` (also filled with `counts_only`).
    pub specified_counts: Vec<u64>,
    /// Size of the sequence sets `covered_counts` / `specified_counts` count in (0 without solutions).
    pub covered_total: u64,
    pub specified_total: u64,
    pub stats: PathStats,
}

/// Number of pieces needed to fill the area and how many to take from each sequence.
pub fn piece_counts(field: &FieldDef, patterns: &[Pattern], use_hold: bool) -> Result<(usize, usize), String> {
    let need = (field.empty_cells() / 4) as usize;
    if need == 0 {
        return Err("Field has no empty cells below the clear line".to_owned());
    }
    if need > 32 {
        return Err(format!("Too many pieces needed ({need}); at most 32 are supported"));
    }
    let shortest = patterns.iter().map(Pattern::len).min().unwrap_or(0);
    if shortest < need {
        return Err(format!("Should specify equal to or more than {need} pieces: CurrentPieces={shortest}"));
    }
    let longest = patterns.iter().map(Pattern::len).max().unwrap_or(0);
    let pop = if use_hold && need < longest { need + 1 } else { need };
    Ok((need, pop))
}

/// Cells of every piece in the solution, in the field's original coordinates
/// (before any line was cleared), as `(piece, x, y)`.
pub fn solution_cells(
    field: &FieldDef,
    ops: &[Placement],
) -> Vec<(crate::piece::Piece, usize, usize)> {
    use crate::field::{WIDTH, bit};
    let h = field.height as usize;
    let mut filled = vec![[false; WIDTH]; h];
    for (y, row) in filled.iter_mut().enumerate() {
        for (x, c) in row.iter_mut().enumerate() {
            *c = field.grid & bit(x, y) != 0;
        }
    }
    let full = |filled: &Vec<[bool; WIDTH]>, y: usize| filled[y].iter().all(|&c| c);
    let mut rows: Vec<usize> = (0..h).filter(|&y| !full(&filled, y)).collect();
    let mut out = Vec::new();
    for op in ops {
        for (x, y) in op.cells() {
            let oy = rows[y as usize];
            filled[oy][x as usize] = true;
            out.push((op.piece, x as usize, oy));
        }
        rows.retain(|&y| !full(&filled, y));
    }
    out
}

/// Sequences a solution covers: their number, the size of the universe and, unless only counts
/// are kept, the set.
type Covered = Option<(u64, u64, Option<Bits>)>;

/// A sequence set without its empty words: a solution covers few of the sequences, and those
/// close together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverSet {
    /// Words that are not empty.
    used: Vec<u64>,
    /// Their values.
    words: Vec<u64>,
    count: u64,
}

impl CoverSet {
    pub fn new(bits: &Bits) -> CoverSet {
        let mut used = vec![0u64; bits.words.len().div_ceil(64)];
        let mut words = Vec::with_capacity(bits.words.iter().filter(|&&w| w != 0).count());
        for (i, &w) in bits.words.iter().enumerate().filter(|(_, w)| **w != 0) {
            used[i / 64] |= 1 << (i % 64);
            words.push(w);
        }
        CoverSet { count: words.iter().map(|w| w.count_ones() as u64).sum(), used, words }
    }

    fn is_subset(&self, other: &CoverSet) -> bool {
        let (mut a, mut b) = (0, 0);
        for (&ua, &ub) in self.used.iter().zip(&other.used) {
            if ua & !ub != 0 {
                return false;
            }
            let mut rest = ua;
            while rest != 0 {
                let low = rest & rest.wrapping_neg();
                rest ^= low;
                if self.words[a] & !other.words[b + (ub & (low - 1)).count_ones() as usize] != 0 {
                    return false;
                }
                a += 1;
            }
            b += ub.count_ones() as usize;
        }
        true
    }

    /// Eight words that can only be a subset of another set's when the set is one.
    fn signature(&self) -> [u64; 8] {
        let mut out = [0; 8];
        for (i, w) in self.used.iter().enumerate() {
            out[i * 8 / self.used.len()] |= w.rotate_left(i as u32 * 11);
        }
        out
    }
}

/// One build-order search result: the solution and, if requested, the sequences it covers
/// (all of them, and as given), how it is stacked and the covered sequences in the small form.
type Found = (Solution, Covered, Covered, Option<Stack>, Option<CoverSet>);

fn count_bits(b: &Bits) -> u64 {
    b.words.iter().map(|w| w.count_ones() as u64).sum()
}

fn finish(
    mut found: Vec<Found>,
    need: usize,
    pop: usize,
    candidates: usize,
    start: Instant,
    used_lut: bool,
) -> PathResult {
    found.par_sort_by(|a, b| a.0.cmp(&b.0));
    let mut solutions = Vec::with_capacity(found.len());
    let mut covered = Vec::new();
    let mut specified = Vec::new();
    let mut covered_counts = Vec::new();
    let mut specified_counts = Vec::new();
    let mut stacks = Vec::new();
    let mut cover_sets = Vec::new();
    let (mut covered_total, mut specified_total) = (0, 0);
    for (s, c, sp, stack, set) in found {
        solutions.push(s);
        if let Some((count, total, bits)) = c {
            covered_counts.push(count);
            covered_total = total;
            covered.extend(bits);
        }
        if let Some((count, total, bits)) = sp {
            specified_counts.push(count);
            specified_total = total;
            specified.extend(bits);
        }
        stacks.extend(stack);
        cover_sets.extend(set);
    }
    PathResult {
        solutions,
        covered,
        specified,
        stacks,
        cover_sets,
        covered_counts,
        specified_counts,
        covered_total,
        specified_total,
        stats: PathStats {
            need_pieces: need,
            pop_count: pop,
            candidates,
            search_time: start.elapsed(),
            used_lut,
        },
    }
}

/// Sequences a piece set can be stacked from, as a bitset over the automaton's leaves.
fn covered_sequences(
    builder: &mut Builder,
    ctx: &BuildContext,
    pieces: &[&PackPiece],
    dfa: &SeqDfa,
) -> Bits {
    let mut edges: Vec<(crate::field::Grid, u8, crate::field::Grid)> = Vec::new();
    let ok = builder.stack_graph(ctx, pieces, &mut |from, p, to| {
        edges.push((from, p.piece as u8, to))
    });
    if !ok {
        return Bits::zeros(dfa.count[0]);
    }
    edges.sort_unstable();
    edges.dedup();
    let graph = StackGraph::from_parts(ctx.field, vec![(1, edges)]);
    evaluate_serial(&graph, dfa, ctx.use_hold)
}

/// How the pieces can be stacked, whatever the sequence.
fn stack_of(builder: &mut Builder, ctx: &BuildContext, pieces: &[&PackPiece]) -> Stack {
    let mut edges: Vec<(crate::field::Grid, u8, crate::field::Grid)> = Vec::new();
    if !builder.stack_graph(ctx, pieces, &mut |from, p, to| edges.push((from, p.piece as u8, to))) {
        return Stack::default();
    }
    Stack::new(ctx.field, &edges)
}

/// solution-finder's `Selector`: keep only solutions whose covered sequences are not
/// contained in another solution's (the first of identical sets wins). Returns indices.
pub fn select_minimal(sets: &[Bits]) -> Vec<usize> {
    select_minimal_sets(&sets.par_iter().map(CoverSet::new).collect::<Vec<_>>())
}

/// [`select_minimal`] on the small form.
pub fn select_minimal_sets(sets: &[CoverSet]) -> Vec<usize> {
    // Side by side, so that most pairs are told apart without touching the sets.
    let signatures: Vec<[u64; 8]> = sets.par_iter().map(CoverSet::signature).collect();
    let subset = |a: usize, b: usize| (0..8).fold(0, |m, k| m | signatures[a][k] & !signatures[b][k]) == 0 && sets[a].is_subset(&sets[b]);
    let mut selected: Vec<usize> = Vec::new();
    for new in 0..sets.len() {
        let mut is_needed = true;
        let mut keep = 0;
        let mut read = 0;
        while read < selected.len() {
            let reg = selected[read];
            read += 1;
            if sets[reg].count < sets[new].count && subset(reg, new) {
                // The new one covers all of it and more.
                continue;
            }
            selected[keep] = reg;
            keep += 1;
            if sets[new].count <= sets[reg].count && subset(new, reg) {
                is_needed = false;
                break;
            }
        }
        if keep < read {
            selected.drain(keep..read);
        }
        if is_needed {
            selected.push(new);
        }
    }
    selected
}

pub fn run(request: &PathRequest) -> Result<PathResult, String> {
    let start = Instant::now();
    let (need, pop) = piece_counts(request.field, &request.patterns, request.use_hold)?;

    let sequences = Sequences::new(request.patterns.clone(), pop);
    let counters = CounterFilter::new(sequences.maximal_counters());
    let dfa = (request.track_sequences && (request.specified_only || request.track_specified)).then(|| SeqDfa::new(&sequences));
    let universe = (request.track_sequences && !request.specified_only).then(|| HoldUniverse::new(&request.patterns, need, request.use_hold));
    let packer = Packer::new(request.field);
    let ctx = BuildContext {
        field: request.field,
        movement: request.movement,
        sequences: &sequences,
        use_hold: request.use_hold,
        line_clear: true,
    };
    let solve = |builder: &mut Builder, pieces: &[&PackPiece]| -> Option<Found> {
        let order = builder.find_order(&ctx, pieces)?;
        let solution = Solution {
            operations: operations(request.field, pieces, &order),
        };
        let specified = dfa.as_ref().map(|d| covered_sequences(builder, &ctx, pieces, d));
        let (bits, specified) = match &universe {
            Some(u) => {
                let stack = stack_of(builder, &ctx, pieces);
                // The total also counts the sequences that are too short to be reported.
                let bits = Bits { len: u.len(), ..u.covered(&stack) };
                (Some(bits), if request.track_specified { specified } else { None })
            }
            None => (specified, None),
        };
        let stack = request.track_csv.then(|| stack_of(builder, &ctx, pieces));
        let set = bits.as_ref().filter(|_| request.cover_sets).map(CoverSet::new);
        let keep = |b: Option<Bits>| b.map(|b| (count_bits(&b), b.len, (!request.counts_only).then_some(b)));
        Some((solution, keep(bits), keep(specified), stack, set))
    };

    let lut = request.lut.filter(|l| l.pieces == need && l.applies(request.field, request.movement));
    if let Some(lut) = lut {
        lut.check_packer(&packer)?;
        let found: Vec<Option<Found>> = lut
            .sets(&counters)
            .map_init(Builder::new, |builder, set| {
                let pieces: Vec<&PackPiece> = set.iter().map(|&i| &packer.pieces[i as usize]).collect();
                solve(builder, &pieces)
            })
            .collect();
        let candidates = found.len();
        return Ok(finish(found.into_iter().flatten().collect(), need, pop, candidates, start, true));
    }

    let tasks = packer.split(&counters, rayon::current_num_threads() * 32);
    let results: Vec<(usize, Vec<Found>)> = tasks
        .par_iter()
        .with_max_len(1)
        .map_init(Builder::new, |builder, task| {
            let mut candidates = 0;
            let mut found = Vec::new();
            packer.search(task, &counters, &mut |chosen| {
                candidates += 1;
                let pieces: Vec<&PackPiece> = chosen.iter().map(|&i| &packer.pieces[i as usize]).collect();
                found.extend(solve(builder, &pieces));
            });
            (candidates, found)
        })
        .collect();

    let candidates = results.iter().map(|(c, _)| c).sum();
    let found: Vec<Found> = results.into_iter().flat_map(|(_, s)| s).collect();
    Ok(finish(found, need, pop, candidates, start, false))
}
