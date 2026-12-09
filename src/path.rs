//! The `path` command: list every perfect clear that can be built from the patterns.

use crate::buildup::{BuildContext, Builder, operations};
use crate::field::FieldDef;
use crate::lut::Lut;
use crate::pack::{PackPiece, Packer};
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
    /// Also record, for each solution, the sequence sets that `path -f csv` lists ([`CsvInfo`]).
    pub track_csv: bool,
    /// With `track_sequences`: keep only how many sequences each solution covers
    /// ([`PathResult::covered_counts`] / [`PathResult::specified_counts`]), not the sets. Enough for
    /// the HTML page; the sets take `sequences / 8` bytes per solution.
    pub counts_only: bool,
}

/// What solution-finder's `PathPair` knows about a solution (sequences are piece indexes).
#[derive(Clone, Debug, Default)]
pub struct CsvInfo {
    /// Orders in which the solution can be stacked, whatever the patterns are (`piecesSolution`).
    pub solution: Vec<crate::path_hold::Seq>,
    /// The part of `solution` that counts for the patterns (`blocksStreamForValidSolution`).
    pub valid_solution: Vec<crate::path_hold::Seq>,
    /// Sequences (with hold) the solution can be built from (`piecesPattern`).
    pub pattern: Vec<crate::path_hold::Seq>,
    /// Sequences as given by the patterns that build it (`validSpecifiedPatterns`).
    pub specified: Vec<crate::path_hold::Seq>,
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
    pub csv: Vec<CsvInfo>,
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

/// One build-order search result: the solution and, if requested, the sequences it covers
/// (all of them, and as given) and its CSV information.
type Found = (Solution, Covered, Covered, Option<CsvInfo>);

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
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let mut solutions = Vec::with_capacity(found.len());
    let mut covered = Vec::new();
    let mut specified = Vec::new();
    let mut covered_counts = Vec::new();
    let mut specified_counts = Vec::new();
    let mut csv = Vec::new();
    let (mut covered_total, mut specified_total) = (0, 0);
    for (s, c, sp, info) in found {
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
        csv.extend(info);
    }
    PathResult {
        solutions,
        covered,
        specified,
        csv,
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

/// Every order in which the pieces can be stacked (hold ignored), as piece-index sequences.
fn stack_orders(builder: &mut Builder, ctx: &BuildContext, pieces: &[&PackPiece]) -> rustc_hash::FxHashSet<crate::path_hold::Seq> {
    use crate::field::Grid;
    use rustc_hash::{FxHashMap, FxHashSet};
    let mut edges: Vec<(Grid, u8, Grid)> = Vec::new();
    if !builder.stack_graph(ctx, pieces, &mut |from, p, to| edges.push((from, p.piece as u8, to))) {
        return FxHashSet::default();
    }
    edges.sort_unstable();
    edges.dedup();
    let mut next: FxHashMap<Grid, Vec<(u8, Grid)>> = FxHashMap::default();
    for &(from, p, to) in &edges {
        next.entry(from).or_default().push((p, to));
    }
    fn walk(state: Grid, next: &FxHashMap<Grid, Vec<(u8, Grid)>>, memo: &mut FxHashMap<Grid, Vec<crate::path_hold::Seq>>) -> Vec<crate::path_hold::Seq> {
        if let Some(v) = memo.get(&state) {
            return v.clone();
        }
        let mut out: FxHashSet<crate::path_hold::Seq> = FxHashSet::default();
        match next.get(&state) {
            None => {
                out.insert(Vec::new());
            }
            Some(list) => {
                for &(p, to) in list {
                    for tail in walk(to, next, memo) {
                        let mut seq = Vec::with_capacity(tail.len() + 1);
                        seq.push(p);
                        seq.extend(tail);
                        out.insert(seq);
                    }
                }
            }
        }
        let v: Vec<_> = out.into_iter().collect();
        memo.insert(state, v.clone());
        v
    }
    walk(ctx.field.grid, &next, &mut FxHashMap::default()).into_iter().collect()
}

/// solution-finder's `Selector`: keep only solutions whose covered sequences are not
/// contained in another solution's (the first of identical sets wins). Returns indices.
pub fn select_minimal(sets: &[Bits]) -> Vec<usize> {
    fn size(b: &Bits) -> u64 {
        b.words.iter().map(|w| w.count_ones() as u64).sum()
    }
    // a \ b is empty
    fn subset(a: &Bits, b: &Bits) -> bool {
        a.words.iter().zip(&b.words).all(|(x, y)| x & !y == 0)
    }
    let sizes: Vec<u64> = sets.iter().map(size).collect();
    let mut selected: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for new in 0..sets.len() {
        let mut is_needed = true;
        let mut next: Vec<usize> = Vec::new();
        while let Some(reg) = selected.pop_front() {
            if sizes[reg] < sizes[new] {
                // The new one covers more: drop the registered one only if it is a subset.
                if !subset(&sets[reg], &sets[new]) {
                    next.push(reg);
                }
            } else if sizes[new] < sizes[reg] {
                next.push(reg);
                if subset(&sets[new], &sets[reg]) {
                    is_needed = false;
                    next.extend(selected.drain(..));
                    break;
                }
            } else {
                next.push(reg);
                if sets[new] == sets[reg] {
                    is_needed = false;
                    next.extend(selected.drain(..));
                    break;
                }
            }
        }
        if is_needed {
            next.push(new);
        }
        selected = next.into();
    }
    selected.into_iter().collect()
}

pub fn run(request: &PathRequest) -> Result<PathResult, String> {
    let start = Instant::now();
    let (need, pop) = piece_counts(request.field, &request.patterns, request.use_hold)?;

    let sequences = Sequences::new(request.patterns.clone(), pop);
    let counters = CounterFilter::new(sequences.maximal_counters());
    let dfa = (request.track_sequences && (request.specified_only || request.track_specified)).then(|| SeqDfa::new(&sequences));
    let universe = (request.track_sequences && !request.specified_only).then(|| {
        let all = Sequences::new(request.patterns.clone(), usize::MAX).distinct_sequences();
        crate::path_hold::HoldUniverse::new(&all, need, request.use_hold)
    });
    let csv_context = request.track_csv.then(|| {
        let all = Sequences::new(request.patterns.clone(), usize::MAX).distinct_sequences();
        (crate::path_hold::HoldUniverse::new(&all, need, request.use_hold), SeqDfa::new(&sequences))
    });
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
            Some(u) => (Some(u.covered(&stack_orders(builder, &ctx, pieces))), if request.track_specified { specified } else { None }),
            None => (specified, None),
        };
        let info = csv_context.as_ref().map(|(universe, dfa)| {
            let orders = stack_orders(builder, &ctx, pieces);
            let pattern = universe.covered_sequences(&orders).into_iter().collect();
            let bits = covered_sequences(builder, &ctx, pieces, dfa);
            let specified = (0..bits.len).filter(|&i| bits.get(i)).map(|i| dfa.sequence_at(0, i).iter().map(|p| p.index() as u8).collect()).collect();
            let (valid_solution, solution): (Vec<_>, Vec<_>) = orders.into_iter().partition(|o| universe.is_valid(o));
            let mut all = valid_solution.clone();
            all.extend(solution);
            CsvInfo { solution: all, valid_solution, pattern, specified }
        });
        let keep = |b: Option<Bits>| b.map(|b| (count_bits(&b), b.len, (!request.counts_only).then_some(b)));
        Some((solution, keep(bits), keep(specified), info))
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
