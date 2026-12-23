//! The `setup` command: every way to fill the `fill` cells, optionally using `margin` cells.
//!
//! Each piece must cover at least one fill cell. Choosing the piece that covers the
//! lowest uncovered fill cell first enumerates every piece set once. Full rows are
//! not cleared while stacking.

use crate::buildup::{BuildContext, Builder};
use crate::field::{FieldDef, Grid, WIDTH, bit};
use crate::pack::PackPiece;
use crate::pattern::{CounterFilter, Pattern, PieceCounter, Sequences};
use crate::piece::{Piece, Placement, shape};
use crate::reach::Movement;
use rayon::prelude::*;

pub struct SetupRequest<'a> {
    pub height: usize,
    /// Fixed blocks.
    pub blocks: Grid,
    /// Cells that must be filled.
    pub fill: Grid,
    /// Cells that may be filled (margin and free).
    pub margin: Grid,
    pub patterns: Vec<Pattern>,
    /// Patterns are piece multisets, not orders.
    pub combination: bool,
    /// Exact number of pieces.
    pub n_pieces: Option<usize>,
    pub use_hold: bool,
    pub movement: &'a Movement,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SetupSolution {
    /// In a valid build order.
    pub placements: Vec<Placement>,
    /// Number of orders the set can be stacked in (independent of patterns).
    pub orders: u64,
    /// Piece names in solution-finder's order (the "使用ミノ" column).
    pub name: String,
}

impl SetupSolution {
    pub fn grid(&self) -> Grid {
        let mut g = 0;
        for p in &self.placements {
            for (x, y) in p.cells() {
                g |= bit(x as usize, y as usize);
            }
        }
        g
    }
}

pub struct SetupResult {
    pub solutions: Vec<SetupSolution>,
    pub candidates: usize,
}

fn placements(height: usize, allowed: Grid) -> Vec<PackPiece> {
    let mut out = Vec::new();
    for piece in Piece::ALL {
        for &rotation in piece.canonical_rotations() {
            let s = shape(piece, rotation);
            for y in -(s.min_y as i32)..(height as i32 - s.max_y as i32) {
                for x in -(s.min_x as i32)..(WIDTH as i32 - s.max_x as i32) {
                    let mut mask: Grid = 0;
                    let mut using = 0u16;
                    for &(dx, dy) in &s.cells {
                        mask |= bit((x + dx as i32) as usize, (y + dy as i32) as usize);
                        using |= 1 << (y + dy as i32);
                    }
                    if mask & !allowed == 0 {
                        out.push(PackPiece { piece, rotation, x: x as i8, axis_row: y as u8, mask, using, need: 0 });
                    }
                }
            }
        }
    }
    out
}

struct Enumerator<'a> {
    pieces: &'a [PackPiece],
    by_cell: Vec<Vec<u32>>,
    fill: Grid,
    counters: &'a CounterFilter,
    target: Option<usize>,
    max_pieces: usize,
    /// Pieces entirely in the margin (used only to reach a fixed piece count).
    margin_only: Vec<u32>,
}

impl Enumerator<'_> {
    fn search(&self, used: Grid, counter: PieceCounter, chosen: &mut Vec<u32>, emit: &mut impl FnMut(&[u32])) {
        let uncovered = self.fill & !used;
        if uncovered == 0 {
            match self.target {
                None => emit(chosen),
                Some(t) if t == chosen.len() => emit(chosen),
                Some(_) => self.extend_margin(used, counter, chosen, 0, emit),
            }
            return;
        }
        if chosen.len() >= self.target.unwrap_or(self.max_pieces) {
            return;
        }
        for &i in &self.by_cell[uncovered.trailing_zeros() as usize] {
            let p = &self.pieces[i as usize];
            if p.mask & used != 0 {
                continue;
            }
            let next = counter.add(p.piece);
            if !self.counters.allows(next) {
                continue;
            }
            chosen.push(i);
            self.search(used | p.mask, next, chosen, emit);
            chosen.pop();
        }
    }

    /// Add margin-only pieces (in increasing index order) until the target count.
    fn extend_margin(&self, used: Grid, counter: PieceCounter, chosen: &mut Vec<u32>, from: usize, emit: &mut impl FnMut(&[u32])) {
        if Some(chosen.len()) == self.target {
            emit(chosen);
            return;
        }
        for k in from..self.margin_only.len() {
            let i = self.margin_only[k];
            let p = &self.pieces[i as usize];
            if p.mask & used != 0 {
                continue;
            }
            let next = counter.add(p.piece);
            if !self.counters.allows(next) {
                continue;
            }
            chosen.push(i);
            self.extend_margin(used | p.mask, next, chosen, k + 1, emit);
            chosen.pop();
        }
    }

    /// Partial choices at depth `depth` (for parallel work).
    fn split(&self, depth: usize) -> Vec<(Grid, PieceCounter, Vec<u32>)> {
        let mut tasks = vec![(0 as Grid, PieceCounter::EMPTY, Vec::new())];
        for _ in 0..depth {
            let mut next = Vec::new();
            for (used, counter, chosen) in tasks {
                let uncovered = self.fill & !used;
                if uncovered == 0 || chosen.len() >= self.target.unwrap_or(self.max_pieces) {
                    next.push((used, counter, chosen));
                    continue;
                }
                for &i in &self.by_cell[uncovered.trailing_zeros() as usize] {
                    let p = &self.pieces[i as usize];
                    if p.mask & used != 0 || !self.counters.allows(counter.add(p.piece)) {
                        continue;
                    }
                    let mut c = chosen.clone();
                    c.push(i);
                    next.push((used | p.mask, counter.add(p.piece), c));
                }
            }
            tasks = next;
        }
        tasks
    }
}

pub fn run(request: &SetupRequest) -> Result<SetupResult, String> {
    if request.height > crate::field::MAX_HEIGHT {
        return Err(format!("setup supports fields up to {} rows", crate::field::MAX_HEIGHT));
    }
    if request.fill == 0 {
        return Err("No fill cells: specify --fill colors (fumen) or '*' cells (text field)".to_owned());
    }
    let allowed = (request.fill | request.margin) & !request.blocks;
    let pieces = placements(request.height, allowed);
    let mut by_cell = vec![Vec::new(); request.height * WIDTH];
    for (i, p) in pieces.iter().enumerate() {
        let mut m = p.mask & request.fill;
        while m != 0 {
            by_cell[m.trailing_zeros() as usize].push(i as u32);
            m &= m - 1;
        }
    }
    let longest = request.patterns.iter().map(Pattern::len).max().unwrap_or(0);
    let shortest = request.patterns.iter().map(Pattern::len).min().unwrap_or(0);
    let target = match (request.n_pieces, request.combination) {
        (Some(n), _) => Some(n),
        (None, true) => None,
        (None, false) => Some(shortest.min(allowed.count_ones() as usize / 4)),
    };
    let max_pieces = target.unwrap_or(longest);
    let limit = if !request.combination && request.use_hold && max_pieces < longest { max_pieces + 1 } else { max_pieces };
    let sequences = Sequences::new(request.patterns.clone(), if request.combination { longest } else { limit });
    let counters = CounterFilter::new(sequences.maximal_counters());
    let margin_only = (0..pieces.len() as u32).filter(|&i| pieces[i as usize].mask & request.fill == 0).collect();
    let enumerator = Enumerator { pieces: &pieces, by_cell, fill: request.fill, counters: &counters, target, max_pieces, margin_only };

    let field = FieldDef { height: request.height, grid: request.blocks };
    let ctx = BuildContext { field: &field, movement: request.movement, sequences: &sequences, use_hold: request.use_hold, line_clear: false };

    let tasks = enumerator.split(2);
    let results: Vec<(usize, Vec<SetupSolution>)> = tasks
        .par_iter()
        .with_max_len(1)
        .map_init(Builder::new, |builder, (used, counter, chosen)| {
            let mut found = Vec::new();
            let mut candidates = 0;
            let mut chosen = chosen.clone();
            enumerator.search(*used, *counter, &mut chosen, &mut |set| {
                candidates += 1;
                let set_pieces: Vec<&PackPiece> = set.iter().map(|&i| &pieces[i as usize]).collect();
                // Margin-only pieces are only filler for `--n-pieces` / pattern length. The pieces that
                // cover the fill cells must be buildable on their own; a margin piece that is needed as
                // a scaffold does not make a solution (solution-finder's documented behavior).
                let base: Vec<&PackPiece> = set_pieces.iter().copied().filter(|p| p.mask & request.fill != 0).collect();
                if base.len() < set_pieces.len() && stack_order(builder, &ctx, &base).is_none() {
                    return;
                }
                let order: Option<Vec<u8>> = if request.combination {
                    stack_order(builder, &ctx, &set_pieces)
                } else {
                    builder.find_order(&ctx, &set_pieces)
                };
                if let Some(order) = order {
                    let orders = builder.count_orders(&ctx, &set_pieces);
                    let name = solution_name(request, builder, &ctx, &set_pieces);
                    let placements = order
                        .iter()
                        .map(|&i| {
                            let p = set_pieces[i as usize];
                            Placement { piece: p.piece, rotation: p.rotation, x: p.x, y: p.axis_row as i8 }
                        })
                        .collect();
                    found.push(SetupSolution { placements, orders, name });
                }
            });
            (candidates, found)
        })
        .collect();
    let candidates = results.iter().map(|(c, _)| c).sum();
    let mut solutions: Vec<SetupSolution> = results.into_iter().flat_map(|(_, s)| s).collect();
    solutions.par_sort();
    Ok(SetupResult { solutions, candidates })
}

/// solution-finder's operation order for a solution. Its pack search goes through blocks of
/// `block_width` columns from left to right and lists them from the rightmost one to the leftmost;
/// a piece belongs to the block of its leftmost cell. Inside a block the pieces that only cover fill
/// cells of later blocks (added last) come first, then the ones that cover fill cells of the block;
/// each group goes from the largest to the smallest by (piece, rotation, x, y). Pieces that only
/// use margin cells are appended afterwards by its local search, sorted by piece.
fn raw_order(request: &SetupRequest, set: &[&PackPiece]) -> Vec<usize> {
    let block_width = if request.height <= 4 { 3 } else { 2 };
    let leftmost = |p: &PackPiece| -> usize {
        let mut m = p.mask;
        let mut x = WIDTH;
        while m != 0 {
            x = x.min(m.trailing_zeros() as usize % WIDTH);
            m &= m - 1;
        }
        x
    };
    let owner = |p: &PackPiece| leftmost(p) / block_width;
    // Whether the piece covers a fill cell in its own block.
    let base = |p: &PackPiece| -> bool {
        let mut m = p.mask & request.fill;
        while m != 0 {
            if (m.trailing_zeros() as usize % WIDTH) / block_width == owner(p) {
                return true;
            }
            m &= m - 1;
        }
        false
    };
    let key = |p: &PackPiece| (p.piece, p.rotation, p.x, p.axis_row);
    let (mut pack, mut extra): (Vec<usize>, Vec<usize>) = (0..set.len()).partition(|&i| set[i].mask & request.fill != 0);
    pack.sort_by(|&a, &b| (owner(set[b]), base(set[a]), key(set[b])).cmp(&(owner(set[a]), base(set[b]), key(set[a]))));
    extra.sort_by_key(|&i| key(set[i]));
    pack.extend(extra);
    pack
}

/// Piece names of a solution in solution-finder's order. Without margin-only pieces that is the pack
/// search order; with them its local search replaces the list by the first order a depth-first
/// search over the operations (stably sorted by y) can stack.
fn solution_name(request: &SetupRequest, builder: &mut Builder, ctx: &BuildContext, set: &[&PackPiece]) -> String {
    let mut raw = raw_order(request, set);
    let has_margin_only = set.iter().any(|p| p.mask & request.fill == 0);
    if has_margin_only {
        raw.sort_by_key(|&i| set[i].axis_row);
        let list: Vec<&PackPiece> = raw.iter().map(|&i| set[i]).collect();
        if let Some(order) = builder.first_accepted_order(ctx, &list, &|_| true) {
            return order.iter().map(|&i| list[i as usize].piece.name()).collect();
        }
        raw = raw_order(request, set);
    }
    raw.iter().map(|&i| set[i].piece.name()).collect()
}

/// Any valid stacking order of the set, if there is one.
pub fn stack_order(builder: &mut Builder, ctx: &BuildContext, pieces: &[&PackPiece]) -> Option<Vec<u8>> {
    // Sequences that allow everything: one `*` element per piece.
    let any = Pattern { source: String::new(), elements: vec![crate::pattern::Element { set: crate::pattern::ALL_PIECES, count: 1 }; pieces.len()] };
    // `*` draws one of each piece type; repeated elements allow duplicates.
    let seq = Sequences::new(vec![any], pieces.len());
    let any_ctx = BuildContext { field: ctx.field, movement: ctx.movement, sequences: &seq, use_hold: false, line_clear: ctx.line_clear };
    builder.find_order(&any_ctx, pieces)
}
