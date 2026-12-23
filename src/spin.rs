//! The `spin` command: piece sets that complete a T-spin on the given field.
//!
//! For every T position, and every choice of rows the T-spin should clear, the
//! empty cells of those rows (plus enough T corners for a T-spin) are covered
//! exactly by the other pieces, choosing the piece for the lowest uncovered cell
//! first, so each piece set is found once and every piece is needed.
//!
//! A set is then classified:
//! * [`Mark::Spin`] — the other pieces can be stacked in some order and the T can
//!   reach its slot with a T-spin;
//! * [`Mark::NoT`] — the other pieces can be stacked but the T cannot spin in;
//!   a roof (extra pieces above the slot) is then searched for;
//! * [`Mark::Unbuildable`] — something cannot be placed.
//!
//! Other rows of the fill range may be completed (and cleared) before the T.
//! Pieces that float get scaffolds: the fewest extra pieces under them.

use crate::buildup::{BuildContext, Builder};
use crate::field::{Columns, FieldDef, Grid, MAX_HEIGHT, ROW, WIDTH, area_mask, bit, full_rows};
use crate::pack::PackPiece;
use crate::pattern::PieceCounter;
use crate::piece::{Piece, Placement, Rotation, shape};
use crate::reach::{Movement, ReachMap, TSpin, TSpinName};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// A piece position that may be split by rows cleared before it is placed (solution-finder's
/// separable minos): `gap` holds, for each step between two rows of the piece, how many
/// cleared rows lie in between (2 bits per step, lowest step first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Placed {
    pub base: Placement,
    pub gap: u8,
}

impl std::ops::Deref for Placed {
    type Target = Placement;
    fn deref(&self) -> &Placement {
        &self.base
    }
}

impl From<Placement> for Placed {
    fn from(base: Placement) -> Placed {
        Placed { base, gap: 0 }
    }
}

impl Placed {
    /// Extra rows inserted below the piece's local row `dy`.
    fn offset(&self, dy: i8) -> i8 {
        let min_y = self.base.shape().min_y;
        (0..(dy - min_y)).map(|k| ((self.gap >> (2 * k)) & 3) as i8).sum()
    }

    pub fn cells(&self) -> [(i8, i8); 4] {
        if self.gap == 0 {
            return self.base.cells();
        }
        self.base.shape().cells.map(|(dx, dy)| (self.base.x + dx, self.base.y + dy + self.offset(dy)))
    }

    /// Rows that must already be cleared when the piece is placed.
    pub fn need(&self) -> u16 {
        if self.gap == 0 {
            return 0;
        }
        SHAPES[shape_index(&self.base, self.gap)].need << (self.base.y + self.base.shape().min_y)
    }

    /// The piece's cells as grid bits.
    fn mask(&self) -> Grid {
        shape_mask(&self.base, self.gap)
    }
}

/// A piece shape split by `gap`, moved to the bottom left corner.
#[derive(Clone, Copy, Default)]
struct ShapeBits {
    mask: Grid,
    need: u16,
}

/// Every shape: `[shape_index]`. Masks are asked for all the time, so they are not put together
/// from the cells each time.
static SHAPES: LazyLock<Vec<ShapeBits>> = LazyLock::new(|| {
    let mut list = vec![ShapeBits::default(); 7 * 4 * 64];
    for piece in Piece::ALL {
        for rotation in Rotation::ALL {
            let s = shape(piece, rotation);
            for gap in 0..64u8 {
                let p = Placed { base: Placement { piece, rotation, x: -s.min_x, y: -s.min_y }, gap };
                let cells = p.cells();
                let using = cells.iter().fold(0u16, |m, c| m | 1 << c.1);
                let span = (1u16 << (16 - using.leading_zeros() - 1)) - 1;
                list[shape_index(&p.base, gap)] =
                    ShapeBits { mask: cells.iter().fold(0, |m, &(x, y)| m | bit(x as usize, y as usize)), need: span & !using };
            }
        }
    }
    list
});

fn shape_index(p: &Placement, gap: u8) -> usize {
    (p.piece.index() * 4 + p.rotation.index()) * 64 + gap as usize
}

fn shape_mask(p: &Placement, gap: u8) -> Grid {
    let s = p.shape();
    SHAPES[shape_index(p, gap)].mask << ((p.y + s.min_y) as usize * WIDTH + (p.x + s.min_x) as usize)
}

/// Anything with cells on the grid.
trait HasMask {
    fn grid_mask(&self) -> Grid;
}
impl HasMask for Placement {
    fn grid_mask(&self) -> Grid {
        shape_mask(self, 0)
    }
}
impl HasMask for Placed {
    fn grid_mask(&self) -> Grid {
        self.mask()
    }
}

#[derive(Clone, Copy)]
pub struct SpinRequest<'a> {
    /// Fixed blocks.
    pub field: Grid,
    /// Pieces may be placed below this row (the margin height).
    pub height: usize,
    /// Rows `[fill_bottom, fill_top)` may be cleared.
    pub fill_bottom: usize,
    pub fill_top: usize,
    /// Minimum lines the T-spin clears.
    pub required_lines: u32,
    /// Available pieces, including the T.
    pub pieces: PieceCounter,
    pub search_roof: bool,
    /// Most roof pieces (`None` = as many as remain).
    pub max_roof: Option<usize>,
    pub movement: &'a Movement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mark {
    /// `O`: buildable and the T spins in.
    Spin,
    /// `X`: the other pieces are buildable, the T is on the ground but cannot spin in.
    NoT,
    /// `-`: a piece cannot be placed.
    Unbuildable,
}

impl Mark {
    pub fn symbol(self) -> char {
        match self {
            Mark::Spin => 'O',
            Mark::NoT => 'X',
            Mark::Unbuildable => '-',
        }
    }
}

/// Which field a solution belongs to when the request's movement was made
/// [`Movement::with_mirror_check`]: the given one, its mirror image (with every piece mirrored) or
/// both. Kicks are not always left-right symmetric, so the two can differ; a solution on only one
/// of them, or with another mark or build order on each, is listed per field. Without the check
/// every solution is `Both` and says nothing about the mirror image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    Both,
    Field,
    Mirror,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Both => "both",
            Side::Field => "field",
            Side::Mirror => "mirror",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpinSolution {
    pub mark: Mark,
    /// The positions are always given on the request's field.
    pub side: Side,
    pub t: Placement,
    /// Pieces that fill the cleared rows and the T corners, then scaffolds that hold them up.
    pub fill: Vec<Placed>,
    /// Extra pieces that let the T spin in.
    pub roof: Vec<Placed>,
    /// Fill and roof pieces in a valid build order (empty when unbuildable).
    pub order: Vec<Placed>,
    pub kind: TSpin,
    pub name: TSpinName,
    /// Lines cleared by the T-spin.
    pub lines: u32,
    /// Holes left after the T-spin.
    pub holes: u32,
    /// Rows cleared in total (bit `y`, original coordinates).
    pub cleared: u16,
}

impl SpinSolution {
    pub fn piece_count(&self) -> usize {
        1 + self.fill.len() + self.roof.len()
    }

    /// All pieces in placement order (T last).
    pub fn operations(&self) -> Vec<Placed> {
        let mut ops = if self.order.is_empty() {
            self.fill.iter().chain(&self.roof).copied().collect()
        } else {
            self.order.clone()
        };
        ops.push(Placed::from(self.t));
        ops
    }
}

/// The fields of a [`SpinSolution`] other than its piece lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpinHead {
    pub mark: Mark,
    pub side: Side,
    pub t: Placement,
    pub kind: TSpin,
    pub name: TSpinName,
    pub lines: u32,
    pub holes: u32,
    pub cleared: u16,
    /// Fill and roof pieces (the T not counted).
    pub others: usize,
}

impl SpinHead {
    pub fn piece_count(&self) -> usize {
        1 + self.others
    }
}

/// A list of [`SpinSolution`]s stored compactly: every piece is a 2-byte index into a table
/// of the distinct placements, and each solution keeps its pieces (fill, roof, then the build
/// order) in one shared array. [`SpinSolutions::get`] rebuilds a full [`SpinSolution`].
#[derive(Clone, Debug, Default)]
pub struct SpinSolutions {
    dict: Vec<Placed>,
    arena: Vec<u16>,
    recs: Vec<SpinRec>,
}

#[derive(Clone, Copy, Debug)]
struct SpinRec {
    /// Pieces at `arena[start..]`: `fill`, then `roof`, then the `order` pieces (the build order,
    /// none when unbuildable).
    start: u32,
    fill: u8,
    roof: u8,
    order: u8,
    mark: Mark,
    side: Side,
    t: Placement,
    kind: TSpin,
    name: TSpinName,
    lines: u8,
    holes: u16,
    cleared: u16,
}

/// Solutions of one part of the search, with their own placement table (merged later).
#[derive(Default)]
struct SpinChunk {
    dict: Vec<Placed>,
    index: rustc_hash::FxHashMap<Placed, u16>,
    arena: Vec<u16>,
    recs: Vec<SpinRec>,
}

impl SpinChunk {
    fn push(&mut self, s: &SpinSolution) {
        let start = self.arena.len() as u32;
        for p in s.fill.iter().chain(&s.roof).chain(&s.order) {
            let i = match self.index.get(p) {
                Some(&i) => i,
                None => {
                    let i = u16::try_from(self.dict.len()).expect("more than 65,536 distinct placements");
                    self.dict.push(*p);
                    self.index.insert(*p, i);
                    i
                }
            };
            self.arena.push(i);
        }
        // At most MAX_HEIGHT * WIDTH / 4 = 30 pieces fit, lines are at most 4 and holes at most
        // the area, so the narrow fields always hold them.
        self.recs.push(SpinRec {
            start,
            fill: s.fill.len() as u8,
            roof: s.roof.len() as u8,
            order: s.order.len() as u8,
            mark: s.mark,
            side: s.side,
            t: s.t,
            kind: s.kind,
            name: s.name,
            lines: s.lines as u8,
            holes: s.holes as u16,
            cleared: s.cleared,
        });
    }
}

impl SpinSolutions {
    /// Joins chunks into one list (in chunk order), sharing one placement table.
    fn merge(chunks: Vec<SpinChunk>) -> SpinSolutions {
        let mut out = SpinSolutions {
            dict: Vec::new(),
            arena: Vec::with_capacity(chunks.iter().map(|c| c.arena.len()).sum()),
            recs: Vec::with_capacity(chunks.iter().map(|c| c.recs.len()).sum()),
        };
        let mut index: rustc_hash::FxHashMap<Placed, u16> = rustc_hash::FxHashMap::default();
        for chunk in chunks {
            let remap: Vec<u16> = chunk
                .dict
                .iter()
                .map(|p| {
                    *index.entry(*p).or_insert_with(|| {
                        out.dict.push(*p);
                        u16::try_from(out.dict.len() - 1).expect("more than 65,536 distinct placements")
                    })
                })
                .collect();
            let base = out.arena.len() as u32;
            out.arena.extend(chunk.arena.iter().map(|&i| remap[i as usize]));
            out.recs.extend(chunk.recs.iter().map(|r| SpinRec { start: base + r.start, ..*r }));
        }
        out
    }

    pub fn len(&self) -> usize {
        self.recs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.recs.is_empty()
    }

    fn pieces(&self, r: &SpinRec, from: usize, n: usize) -> impl Iterator<Item = Placed> + '_ {
        let start = r.start as usize + from;
        self.arena[start..start + n].iter().map(|&i| self.dict[i as usize])
    }

    fn fill_of(&self, r: &SpinRec) -> impl Iterator<Item = Placed> + '_ {
        self.pieces(r, 0, r.fill as usize)
    }

    fn roof_of(&self, r: &SpinRec) -> impl Iterator<Item = Placed> + '_ {
        self.pieces(r, r.fill as usize, r.roof as usize)
    }

    /// The scalar fields of solution `i`, without rebuilding its piece lists.
    pub fn head(&self, i: usize) -> SpinHead {
        let r = &self.recs[i];
        SpinHead {
            mark: r.mark,
            side: r.side,
            t: r.t,
            kind: r.kind,
            name: r.name,
            lines: r.lines as u32,
            holes: r.holes as u32,
            cleared: r.cleared,
            others: r.fill as usize + r.roof as usize,
        }
    }

    /// Solution `i` in full.
    pub fn get(&self, i: usize) -> SpinSolution {
        let r = &self.recs[i];
        let n = r.fill as usize + r.roof as usize;
        SpinSolution {
            mark: r.mark,
            side: r.side,
            t: r.t,
            fill: self.fill_of(r).collect(),
            roof: self.roof_of(r).collect(),
            order: self.pieces(r, n, r.order as usize).collect(),
            kind: r.kind,
            name: r.name,
            lines: r.lines as u32,
            holes: r.holes as u32,
            cleared: r.cleared,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = SpinSolution> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }

    /// Stable sort by (mark, lines (most first), pieces, T, fill, roof).
    fn sort(&mut self) {
        let key = |r: &SpinRec| (r.mark, std::cmp::Reverse(r.lines), r.fill as usize + r.roof as usize, r.t);
        let mut order: Vec<u32> = (0..self.recs.len() as u32).collect();
        order.par_sort_by(|&a, &b| {
            let (ra, rb) = (&self.recs[a as usize], &self.recs[b as usize]);
            key(ra)
                .cmp(&key(rb))
                .then_with(|| self.fill_of(ra).cmp(self.fill_of(rb)))
                .then_with(|| self.roof_of(ra).cmp(self.roof_of(rb)))
        });
        self.recs = order.iter().map(|&i| self.recs[i as usize]).collect();
    }
}

impl IntoIterator for SpinSolutions {
    type Item = SpinSolution;
    type IntoIter = SpinSolutionsIntoIter;
    fn into_iter(self) -> SpinSolutionsIntoIter {
        SpinSolutionsIntoIter { list: self, next: 0 }
    }
}

pub struct SpinSolutionsIntoIter {
    list: SpinSolutions,
    next: usize,
}

impl Iterator for SpinSolutionsIntoIter {
    type Item = SpinSolution;
    fn next(&mut self) -> Option<SpinSolution> {
        (self.next < self.list.len()).then(|| {
            self.next += 1;
            self.list.get(self.next - 1)
        })
    }
}

fn mask_of<P: HasMask>(p: &P) -> Grid {
    p.grid_mask()
}

fn rows_of(mask: Grid, height: usize) -> u16 {
    let mut rest = mask & area_mask(height);
    let mut rows = 0;
    while rest != 0 {
        let y = rest.trailing_zeros() as usize / WIDTH;
        rows |= 1 << y;
        rest &= !(ROW << (y * WIDTH));
    }
    rows
}

fn row_mask(rows: u16, height: usize) -> Grid {
    (0..height).filter(|&y| rows & (1 << y) != 0).fold(0, |m, y| m | (ROW << (y * WIDTH)))
}

fn remove(counter: PieceCounter, piece: Piece) -> PieceCounter {
    PieceCounter(counter.0 - (1u64 << (piece.index() * 8)))
}

/// Every in-area placement of every piece (canonical rotations) that avoids `blocked`;
/// with `separable`, also the placements split by cleared rows (never for the T).
fn all_placements(height: usize, blocked: Grid, piece_filter: impl Fn(Piece) -> bool, separable: bool) -> Vec<Placed> {
    let mut out = Vec::new();
    for piece in Piece::ALL {
        if !piece_filter(piece) {
            continue;
        }
        let rotations: &[Rotation] = if piece == Piece::T { &Rotation::ALL } else { piece.canonical_rotations() };
        for &rotation in rotations {
            let s = shape(piece, rotation);
            let steps = (s.max_y - s.min_y) as u32;
            let patterns: u32 = if separable && piece != Piece::T { 1 << (2 * steps) } else { 1 };
            for gap in 0..patterns {
                let total: i32 = (0..steps).map(|k| ((gap >> (2 * k)) & 3) as i32).sum();
                for y in -(s.min_y as i32)..(height as i32 - s.max_y as i32 - total) {
                    for x in -(s.min_x as i32)..(WIDTH as i32 - s.max_x as i32) {
                        let p = Placed { base: Placement { piece, rotation, x: x as i8, y: y as i8 }, gap: gap as u8 };
                        if mask_of(&p) & blocked == 0 {
                            out.push(p);
                        }
                    }
                }
            }
        }
    }
    out
}

fn pack_piece(p: &Placed, height: usize) -> PackPiece {
    let mask = mask_of(p);
    PackPiece { piece: p.piece, rotation: p.rotation, x: p.x, axis_row: p.y as u8, mask, using: rows_of(mask, height), need: p.need() }
}

/// Placement tables of one field, shared by every query on it.
struct Tables {
    /// Placements avoiding the field (the T only when it may fill cells).
    pieces: Vec<Placed>,
    masks: Vec<Grid>,
    by_cell: Vec<Vec<u32>>,
    /// `by_cell` split by piece type: `[cell * 7 + piece index]`.
    by_cell_piece: Vec<Vec<u32>>,
    /// `by_cell` as bit sets over placement indices: `[cell * occ_words + word]`.
    occ: Vec<u64>,
    occ_words: usize,
    /// Placements of each piece type as bit sets: `[piece * occ_words + word]`.
    of_piece: Vec<u64>,
    /// Every T position avoiding the field.
    ts: Vec<Placement>,
    field: Grid,
}

impl Tables {
    fn new(field: Grid, height: usize, t_fills: bool) -> Tables {
        let field = field & area_mask(height);
        let pieces = all_placements(height, field, |p| p != Piece::T || t_fills, true);
        let masks: Vec<Grid> = pieces.iter().map(mask_of).collect();
        let mut by_cell = vec![Vec::new(); height * WIDTH];
        for (i, &m) in masks.iter().enumerate() {
            let mut b = m;
            while b != 0 {
                by_cell[b.trailing_zeros() as usize].push(i as u32);
                b &= b - 1;
            }
        }
        let ts = all_placements(height, field, |p| p == Piece::T, false).into_iter().map(|p| p.base).collect();
        let mut by_cell_piece = vec![Vec::new(); height * WIDTH * 7];
        for (c, list) in by_cell.iter().enumerate() {
            for &i in list {
                by_cell_piece[c * 7 + pieces[i as usize].piece.index()].push(i);
            }
        }
        let occ_words = pieces.len().div_ceil(64);
        let mut occ = vec![0u64; height * WIDTH * occ_words];
        for (c, list) in by_cell.iter().enumerate() {
            for &i in list {
                occ[c * occ_words + i as usize / 64] |= 1 << (i % 64);
            }
        }
        let mut of_piece = vec![0u64; 7 * occ_words];
        for (i, p) in pieces.iter().enumerate() {
            of_piece[p.piece.index() * occ_words + i / 64] |= 1 << (i % 64);
        }
        Tables { pieces, masks, by_cell, by_cell_piece, occ, occ_words, of_piece, ts, field }
    }
}

struct Search<'a> {
    req: &'a SpinRequest<'a>,
    pieces: &'a [Placed],
    masks: &'a [Grid],
    by_cell: &'a [Vec<u32>],
    by_cell_piece: &'a [Vec<u32>],
    occ: &'a [u64],
    occ_words: usize,
    of_piece: &'a [u64],
    field_def: FieldDef,
    any_order: crate::pattern::Sequences,
    /// Search steps left (see [`run_first`]); `u64::MAX` for a full search.
    budget: AtomicU64,
    /// Set when the budget runs out or, in [`run_first`], when a T-spin is found.
    stop: AtomicBool,
    /// Stop at the first buildable T-spin.
    first: bool,
}

impl Search<'_> {
    /// Spends one search step; `false` once the search has to stop.
    fn step(&self) -> bool {
        if self.stop.load(Ordering::Relaxed) {
            return false;
        }
        let left = self.budget.load(Ordering::Relaxed);
        if left == 0 {
            self.stop.store(true, Ordering::Relaxed);
            return false;
        }
        if left != u64::MAX {
            self.budget.store(left - 1, Ordering::Relaxed);
        }
        true
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

struct Cover<'s> {
    s: &'s Search<'s>,
    required: Grid,
    avail: PieceCounter,
    /// For each required cell, the pieces that may cover it here (in `Search::by_cell` order):
    /// `cands[start[c]..start[c + 1]]`. They already pass every test that does not depend on
    /// the pieces chosen so far.
    cands: Vec<Cand>,
    start: Vec<u32>,
    /// Optional cut: no T-spin can follow once the T is on the ground and every kick source
    /// is blocked (see [`Entry`]).
    entry: Option<Entry>,
    /// Optional cut: pieces that nothing can hold up any more (see [`Props`]).
    props: Option<&'s Props>,
    /// Chosen pieces that do not rest on the field or the floor: the cells that could hold them.
    hanging: Vec<Grid>,
}

/// The cells each kick source into the T's slot needs empty, and the cells under the T,
/// as grid bits. Pieces only add blocks, so once `base` and the chosen pieces put a block
/// under the T (or the T is on the floor) and block every source, every cover below that
/// node is skipped by the same test the finished sets get.
struct Entry {
    base: Grid,
    ground: Grid,
    on_floor: bool,
    sources: Vec<Grid>,
}

impl Entry {
    #[inline(always)]
    fn closed(&self, used: Grid) -> bool {
        let grid = self.base | used;
        (self.on_floor || grid & self.ground != 0) && self.sources.iter().all(|&m| m & grid != 0)
    }
}

/// What can hold up the pieces of a cover. Every piece, and the T, has to rest on the floor, the
/// field or another piece in the end, and the pieces left over after the cover are the only ones
/// that can be put under those that do not. A cover that would need more of them is given up while
/// it is built.
struct Props {
    /// Field cells.
    field: Grid,
    /// Cells that cannot hold a piece: the T's.
    never: Grid,
    /// The cells that could hold the T (`None` when it rests on the floor).
    t_under: Option<Grid>,
    /// Rows cleared before the T, which a piece may come to rest through.
    extra: Grid,
    extra_rows: u16,
    /// For every cell, the cells of all placements that cover it.
    near: Vec<Grid>,
}

impl Props {
    fn new(s: &Search, t_mask: Grid, extra: u16, avail: PieceCounter) -> Props {
        let field = s.field_def.grid;
        let extra_cells = row_mask(extra, s.req.height);
        let near = s
            .by_cell
            .iter()
            .map(|list| {
                list.iter()
                    .filter(|&&i| s.masks[i as usize] & (field | t_mask) == 0)
                    .filter(|&&i| avail.get(s.pieces[i as usize].piece) > 0 && s.pieces[i as usize].need() & !extra == 0)
                    .fold(0, |g, &i| g | s.masks[i as usize])
            })
            .collect();
        Props { field, never: t_mask, t_under: cells_under(t_mask, extra_cells), extra: extra_cells, extra_rows: extra, near }
    }

    /// The cells of all placements that cover one of `cells`.
    fn around(&self, mut cells: Grid) -> Grid {
        let mut out = 0;
        while cells != 0 {
            out |= self.near[cells.trailing_zeros() as usize];
            cells &= cells - 1;
        }
        out
    }

    /// Cells right above `solid` or the floor, or above them once rows of `extra` are gone.
    fn on_top(&self, solid: Grid) -> Grid {
        let mut new = (solid << WIDTH) | ROW;
        let mut top = new;
        loop {
            new = ((new & self.extra) << WIDTH) & !top;
            if new == 0 {
                return top;
            }
            top |= new;
        }
    }

    /// Can `spare` more pieces, besides those that cover `uncovered`, still hold up the T and
    /// every piece of `hanging`? `true` when in doubt.
    fn enough(&self, hanging: &[Grid], used: Grid, uncovered: Grid, spare: u32) -> bool {
        let solid = self.field | used | uncovered;
        // For each piece that only a spare piece can hold up: the free cells under it, and every
        // cell of a placement that covers one of those.
        let mut open = [(0 as Grid, 0 as Grid); 16];
        let mut n = 0;
        for &under in hanging.iter().chain(&self.t_under) {
            if under & solid != 0 {
                continue;
            }
            let free = under & !self.never;
            let around = self.around(free);
            if around & uncovered != 0 {
                continue;
            }
            if spare == 0 || around == 0 {
                return false;
            }
            if n < open.len() {
                open[n] = (free, around);
                n += 1;
            }
        }
        n <= spare as usize || !more_apart(&open[..n], spare as usize)
    }

    /// [`Props::enough`] for a finished cover, with the placements that really fit: `filled` are the
    /// blocks without the T, `left` the pieces not used yet, and no piece may complete a row.
    fn can_hold(&self, s: &Search, hanging: &[Grid], filled: Grid, left: PieceCounter) -> bool {
        let spare = left.total() as usize;
        let mut open = [(0 as Grid, 0 as Grid); 16];
        let mut n = 0;
        for &under in hanging.iter().chain(&self.t_under).filter(|&u| u & filled == 0) {
            if spare == 0 {
                return false;
            }
            if n < open.len() {
                open[n] = (under & !self.never, 0);
                n += 1;
            }
        }
        if n == 0 {
            return true;
        }
        let blocks = filled | self.never;
        let full = full_rows(blocks, s.req.height);
        let top = self.on_top(filled);
        for i in 0..n {
            let mut cells = open[i].0;
            while cells != 0 {
                for &p in &s.by_cell[cells.trailing_zeros() as usize] {
                    let m = s.masks[p as usize];
                    let placed = &s.pieces[p as usize];
                    if m & blocks != 0 || left.get(placed.piece) == 0 || placed.need() & !self.extra_rows != 0 {
                        continue;
                    }
                    if spare == 1 {
                        // One piece has to do it all, and rest on something itself.
                        if m & top != 0 && open[..n].iter().all(|o| o.0 & m != 0) && full_rows(blocks | m, s.req.height) == full {
                            return true;
                        }
                    } else if full_rows(blocks | m, s.req.height) == full {
                        open[i].1 |= m;
                    }
                }
                cells &= cells - 1;
            }
            if open[i].1 == 0 {
                return false;
            }
        }
        n <= spare || !more_apart(&open[..n], spare)
    }
}

/// Are there more than `spare` pieces of which no two can be held up by the same one? For each: the
/// free cells under it, and every cell of a placement that covers one of those.
fn more_apart(open: &[(Grid, Grid)], spare: usize) -> bool {
    (0..open.len()).any(|first| {
        let mut apart = [first; 16];
        let mut count = 1;
        for i in (0..open.len()).filter(|&i| i != first) {
            if apart[..count].iter().all(|&j| open[j].1 & open[i].0 == 0) {
                apart[count] = i;
                count += 1;
            }
        }
        count > spare
    })
}

/// The cells a piece can rest on: right below its cells, and further down through the rows of
/// `extra` (they may be gone when it is placed). `None` when it can rest on the floor.
fn cells_under(mask: Grid, extra: Grid) -> Option<Grid> {
    let mut cells = mask;
    let mut under = 0;
    while cells != 0 {
        if cells & ROW != 0 {
            return None;
        }
        cells >>= WIDTH;
        under |= cells;
        cells &= extra;
    }
    Some(under & !mask)
}

#[derive(Clone, Copy)]
struct Cand {
    /// What the piece can rest on, when it is neither on the floor nor on the field.
    under: Option<Grid>,
    mask: Grid,
    piece: Piece,
    id: u32,
}

impl<'s> Cover<'s> {
    /// `extra`: rows cleared before the T, the only ones that may lie inside a split piece.
    /// `line_cells`: cells of the cleared rows, whose pieces are never split.
    /// `outside` and `inside`: cells of the cleared rows outside the fill range (0 when there
    /// are none) and inside it; a piece touching the former must also touch the latter.
    #[allow(clippy::too_many_arguments)]
    fn new(s: &'s Search<'s>, extra: u16, line_cells: Grid, blocked: Grid, required: Grid, avail: PieceCounter, outside: Grid, inside: Grid) -> Cover<'s> {
        let extra_cells = row_mask(extra, s.req.height);
        let mut cands = Vec::new();
        let mut start = vec![0u32; Grid::BITS as usize + 1];
        for c in 0..Grid::BITS as usize {
            if required >> c & 1 != 0 {
                for &i in &s.by_cell[c] {
                    let m = s.masks[i as usize];
                    let placed = &s.pieces[i as usize];
                    if m & blocked != 0 || (m & outside != 0 && m & inside == 0) || !avail.contains(PieceCounter::EMPTY.add(placed.piece)) {
                        continue;
                    }
                    let need = placed.need();
                    if need & !extra != 0 || (need != 0 && m & line_cells != 0) {
                        continue;
                    }
                    let under = cells_under(m, extra_cells).filter(|u| u & s.field_def.grid == 0);
                    cands.push(Cand { under, mask: m, piece: placed.piece, id: i });
                }
            }
            start[c + 1] = cands.len() as u32;
        }
        Cover { s, required, avail, cands, start, entry: None, props: None, hanging: Vec::new() }
    }

    fn cands(&self, cell: usize) -> &[Cand] {
        &self.cands[self.start[cell] as usize..self.start[cell + 1] as usize]
    }

    /// `c` can be added after the pieces that fill `used` and make up `counter`.
    #[inline(always)]
    fn fits(&self, c: &Cand, used: Grid, counter: PieceCounter) -> bool {
        c.mask & used == 0 && self.avail.contains(counter.add(c.piece))
    }

    /// The uncovered cell with the fewest pieces that fit now (the lowest one on a tie), or
    /// `None` when some cell has none. Both tests in `fits` only get stricter as pieces are
    /// added (`used` grows, the counter rises), so a cell with no fitting piece now stays
    /// uncoverable below this node, and branching on any one uncovered cell still reaches
    /// every cover: the cut drops nothing.
    fn branch_cell(&self, uncovered: Grid, used: Grid, counter: PieceCounter) -> Option<usize> {
        let mut best = (usize::MAX, 0);
        let mut b = uncovered;
        while b != 0 {
            let cell = b.trailing_zeros() as usize;
            b &= b - 1;
            let mut n = 0;
            for c in self.cands(cell) {
                if self.fits(c, used, counter) {
                    n += 1;
                    if n >= best.0 {
                        break;
                    }
                }
            }
            if n == 0 {
                return None;
            }
            if n < best.0 {
                best = (n, cell);
            }
        }
        Some(best.1)
    }

    fn run(&mut self, used: Grid, counter: PieceCounter, chosen: &mut Vec<u32>, emit: &mut impl FnMut(&[u32], &[Grid])) {
        if !self.s.step() {
            return;
        }
        if self.entry.as_ref().is_some_and(|e| e.closed(used)) {
            return;
        }
        let uncovered = self.required & !used;
        let left = self.avail.total() - counter.total();
        if uncovered.count_ones() > 4 * left {
            return;
        }
        if self.props.is_some_and(|p| !p.enough(&self.hanging, used, uncovered, left - uncovered.count_ones().div_ceil(4))) {
            return;
        }
        if uncovered == 0 {
            emit(chosen, &self.hanging);
            return;
        }
        let Some(cell) = self.branch_cell(uncovered, used, counter) else {
            return;
        };
        for i in self.start[cell]..self.start[cell + 1] {
            let c = self.cands[i as usize];
            if !self.fits(&c, used, counter) {
                continue;
            }
            chosen.push(c.id);
            self.hanging.extend(c.under);
            self.run(used | c.mask, counter.add(c.piece), chosen, emit);
            if c.under.is_some() {
                self.hanging.pop();
            }
            chosen.pop();
        }
    }
}

/// What a T-spin into one slot needs from the blocks around it, in grid cells: conditions that
/// take a few bit tests, to be asked before any search of the T's way in.
struct Slot {
    /// Corners that are not filled for good, and how many of them must be filled.
    corners: Grid,
    need: u32,
    sources: Vec<Source>,
}

/// A position the last rotation can come from (see [`Movement::tspin_sources`]).
struct Source {
    /// Rotation and axis position in the frame without the extra rows.
    at: (Rotation, i32, i32),
    /// Cells that must be empty.
    empty: Grid,
    /// One cell of each must be filled.
    earlier: Vec<Grid>,
}

impl Slot {
    /// `false` when a T locking into the slot now is no T-spin, however it gets there.
    fn ready(&self, grid: Grid) -> bool {
        (grid & self.corners).count_ones() >= self.need
            && self.sources.iter().any(|c| c.empty & grid == 0 && c.earlier.iter().all(|&e| e & grid != 0))
    }

    /// Every source has a filled cell: no T-spin of any kind is possible, now or after more
    /// blocks (true when there are no sources).
    fn closed(&self, grid: Grid) -> bool {
        self.sources.iter().all(|c| c.empty & grid != 0)
    }
}

/// Everything [`run`] and [`run_first`] share: the search tables, the T positions and the
/// pieces left once the T is taken.
fn check(req: &SpinRequest) -> Result<(), String> {
    if req.height > MAX_HEIGHT {
        return Err(format!("spin supports a margin height up to {MAX_HEIGHT}"));
    }
    if req.pieces.get(Piece::T) == 0 {
        return Err("Patterns should contain a T".to_owned());
    }
    if full_rows(req.field, req.height) != 0 {
        return Err("Field should not contain filled rows".to_owned());
    }
    // T-spins are judged once for both fields.
    if req.movement.mirror_for(Piece::T).is_some() {
        return Err(format!("The mirror check needs left-right symmetric T kicks ('{}')", req.movement.rotation_system().name()));
    }
    Ok(())
}

fn prepare<'a>(req: &'a SpinRequest<'a>, tables: &'a Tables, budget: u64, first: bool) -> (Search<'a>, Vec<Placement>, u16, PieceCounter) {
    let field = tables.field;
    let fill_rows: u16 = (req.fill_bottom..req.fill_top.min(req.height)).fold(0, |r, y| r | 1 << y);
    let total = req.pieces.total() as usize;
    let any = crate::pattern::Pattern {
        source: String::new(),
        elements: vec![crate::pattern::Element { set: crate::pattern::ALL_PIECES, count: 1 }; total.max(1)],
    };
    let search = Search {
        req,
        pieces: &tables.pieces,
        masks: &tables.masks,
        by_cell: &tables.by_cell,
        by_cell_piece: &tables.by_cell_piece,
        occ: &tables.occ,
        occ_words: tables.occ_words,
        of_piece: &tables.of_piece,
        field_def: FieldDef { height: req.height, grid: field },
        any_order: crate::pattern::Sequences::new(vec![any], total.max(1)),
        budget: AtomicU64::new(budget),
        stop: AtomicBool::new(false),
        first,
    };

    let ts: Vec<Placement> = tables
        .ts
        .iter()
        .copied()
        .filter(|t| {
            let rows = rows_of(mask_of(t), req.height);
            rows.count_ones() >= req.required_lines && rows & fill_rows != 0
        })
        .collect();
    let avail = remove(req.pieces, Piece::T);
    (search, ts, fill_rows, avail)
}

pub fn run(req: &SpinRequest) -> Result<SpinSolutions, String> {
    check(req)?;
    let tables = Tables::new(req.field, req.height, req.pieces.get(Piece::T) >= 2);
    let (search, ts, fill_rows, avail) = prepare(req, &tables, u64::MAX, false);
    // Each T's solutions are packed as soon as they are found, so the full lists never pile up.
    // One task per row choice: a few T positions hold most of the work.
    let tasks: Vec<(&Placement, RowChoice)> = ts.iter().flat_map(|t| row_choices(req, t, fill_rows).into_iter().map(move |c| (t, c))).collect();
    let chunks: Vec<SpinChunk> = tasks
        .par_iter()
        .with_max_len(1)
        .map_init(Builder::new, |builder, &(t, choice)| {
            let mut chunk = SpinChunk::default();
            let mut found = Vec::new();
            search_rows(&search, builder, t, choice, fill_rows, avail, &mut found);
            for s in &found {
                chunk.push(s);
            }
            chunk
        })
        .collect();
    let mut solutions = SpinSolutions::merge(chunks);
    solutions.sort();
    Ok(solutions)
}

/// The result of [`run_first`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstSpin {
    /// The first buildable T-spin ([`Mark::Spin`]) found, if any.
    pub solution: Option<SpinSolution>,
    /// Search steps spent.
    pub steps: u64,
    /// The budget ran out before the search finished (a `None` solution is then not a proof
    /// that no T-spin exists).
    pub exhausted: bool,
}

/// Looks for one buildable T-spin and stops there, spending at most `budget` search steps.
///
/// A step is one node of the exact-cover search, one fill set checked, one scaffold
/// candidate or one roof node. The search runs on the calling thread in a fixed order, so
/// the same request and budget always give the same result on any machine (a wall-clock
/// limit would not).
pub fn run_first(req: &SpinRequest, budget: u64) -> Result<FirstSpin, String> {
    run_first_with(req, budget, &mut Builder::new())
}

/// [`run_first`] with a caller-owned [`Builder`], so its tables and caches are reused across
/// calls (one builder per thread). The result does not depend on what the builder saw before.
pub fn run_first_with(req: &SpinRequest, budget: u64, builder: &mut Builder) -> Result<FirstSpin, String> {
    check(req)?;
    let tables = Tables::new(req.field, req.height, req.pieces.get(Piece::T) >= 2);
    Ok(first_on(req, &tables, budget, builder))
}

fn first_on(req: &SpinRequest, tables: &Tables, budget: u64, builder: &mut Builder) -> FirstSpin {
    let (search, ts, fill_rows, avail) = prepare(req, tables, budget, true);
    let mut solution = None;
    for t in &ts {
        let found = search_t(&search, builder, t, fill_rows, avail);
        if let Some(sol) = found.into_iter().find(|s| s.mark == Mark::Spin) {
            solution = Some(sol);
            break;
        }
        if search.stopped() {
            break;
        }
    }
    let left = search.budget.load(Ordering::Relaxed);
    let exhausted = solution.is_none() && left == 0;
    FirstSpin { solution, steps: budget - left, exhausted }
}

/// Several [`run_first`] queries on one field: the placement tables are built once.
///
/// `base` fixes the field, heights, fill range and roof settings; each query gives its own
/// pieces and required lines. A query returns exactly what [`run_first`] returns for the
/// same request.
pub struct SpinSession<'a> {
    base: SpinRequest<'a>,
    tables: Tables,
}

impl<'a> SpinSession<'a> {
    pub fn new(base: SpinRequest<'a>) -> Result<SpinSession<'a>, String> {
        check(&SpinRequest { pieces: PieceCounter::EMPTY.add(Piece::T), ..base })?;
        // The T may fill cells whenever a query has two of them; queries with one T skip
        // those placements because their piece count rejects them.
        let tables = Tables::new(base.field, base.height, true);
        Ok(SpinSession { base, tables })
    }

    pub fn first(&self, pieces: PieceCounter, required_lines: u32, budget: u64, builder: &mut Builder) -> Result<FirstSpin, String> {
        let req = SpinRequest { pieces, required_lines, ..self.base };
        check(&req)?;
        Ok(first_on(&req, &self.tables, budget, builder))
    }
}

/// The rows complete once the T is down: `rows` by the T, `extra` by the other pieces before it.
#[derive(Clone, Copy, Debug)]
struct RowChoice {
    rows: u16,
    extra: u16,
}

/// Every row choice of a T position, in the order they are searched.
fn row_choices(req: &SpinRequest, t: &Placement, fill_rows: u16) -> Vec<RowChoice> {
    let t_rows = rows_of(mask_of(t), req.height);
    // solution-finder never clears a row below fill-bottom.
    let clearable = t_rows & !((1u16 << req.fill_bottom) - 1);
    // Rows above the fill range can only be completed by pieces that also reach into it
    // (at most 3 rows higher).
    let reach_top = (req.fill_top + 3).min(req.height);
    let other_rows = (req.fill_bottom..reach_top).fold(0u16, |r, y| r | 1 << y) & !t_rows;
    let mut choices = Vec::new();
    // Rows the T clears: a subset of its rows touching the fill range.
    let mut rows = clearable;
    while rows != 0 {
        if rows.count_ones() >= req.required_lines && rows & fill_rows != 0 {
            let mut extra = other_rows;
            loop {
                choices.push(RowChoice { rows, extra });
                if extra == 0 {
                    break;
                }
                extra = (extra - 1) & other_rows;
            }
        }
        rows = (rows - 1) & clearable;
    }
    choices
}

fn search_t(s: &Search, builder: &mut Builder, t: &Placement, fill_rows: u16, avail: PieceCounter) -> Vec<SpinSolution> {
    let mut out = Vec::new();
    for choice in row_choices(s.req, t, fill_rows) {
        if s.stopped() {
            break;
        }
        search_rows(s, builder, t, choice, fill_rows, avail, &mut out);
    }
    out
}

fn search_rows(
    s: &Search,
    builder: &mut Builder,
    t: &Placement,
    RowChoice { rows, extra }: RowChoice,
    fill_rows: u16,
    avail: PieceCounter,
    out: &mut Vec<SpinSolution>,
) {
    let height = s.req.height;
    let field = s.field_def.grid;
    let t_mask = mask_of(t);
    let full = rows | extra;
    // `incidental` rejects every set when the T itself breaks its rule.
    if t_mask & row_mask(full & !fill_rows, height) != 0 && t_mask & row_mask(full & fill_rows, height) == 0 {
        return;
    }
    let row_cells = row_mask(full, height);
    let base_required = row_cells & !field & !t_mask;
    if base_required.count_ones() > 4 * avail.total() {
        return;
    }

    // Corners as seen once the extra rows are gone: filled already (wall, floor, block,
    // or a row that will be full) or fillable.
    let mut filled = 0;
    let mut open: Vec<Grid> = Vec::new();
    for (dx, dy) in [(-1i32, 1i32), (1, 1), (1, -1), (-1, -1)] {
        let cx = t.x as i32 + dx;
        let mut cy = t.y as i32 + dy;
        while (0..height as i32).contains(&cy) && extra & (1 << cy) != 0 {
            cy += dy;
        }
        if !(0..WIDTH as i32).contains(&cx) || cy < 0 {
            filled += 1;
        } else if cy < height as i32 {
            let b = bit(cx as usize, cy as usize);
            if (field | row_cells) & b != 0 {
                filled += 1;
            } else {
                open.push(b);
            }
        }
    }
    let need = 3usize.saturating_sub(filled);
    if need > open.len() {
        return;
    }
    // Cells that every last rotation of the T into its slot needs empty, in the frame without
    // the extra rows (`None`: no rotation can end there). The T's cleared rows stay full there.
    // Every way the T can rotate into its slot, as seen once the extra rows are gone: the
    // cells each kick source needs empty (as grid bits), and the cells under the T. Cells
    // filled for good (walls, the floor, the field, and the rows the T completes) rule a
    // source out up front.
    let (sources, ground, on_floor) = {
        let t_now = visible(t, height, extra);
        let t_cells = t_now.cells();
        let kept: Vec<usize> = (0..height).filter(|&r| extra & (1 << r) == 0).collect();
        let field_now = Columns::from_grid(field, height, extra);
        let vis_rows = kept.iter().enumerate().filter(|&(_, &r)| rows & (1 << r) != 0).fold(0u32, |m, (v, _)| m | 1 << v);
        let known = |x: i32, y: i32| {
            field_now.is_filled(x, y) || ((0..32).contains(&y) && vis_rows & (1 << y) != 0 && !t_cells.contains(&(x as i8, y as i8)))
        };
        // Cells above the field can never be filled, so they are left out.
        let to_grid = |cells: &[(i32, i32)]| {
            cells.iter().filter(|&&(x, y)| (0..WIDTH as i32).contains(&x) && y >= 0 && (y as usize) < kept.len()).fold(0 as Grid, |m, &(x, y)| m | bit(x as usize, kept[y as usize]))
        };
        let sources: Vec<Source> = s
            .req
            .movement
            .tspin_sources(&t_now, known)
            .iter()
            .map(|c| Source { at: (c.rotation, c.x, c.y), empty: to_grid(&c.cells), earlier: c.earlier.iter().map(|e| to_grid(e)).collect() })
            // An earlier kick into empty sky can never be blocked.
            .filter(|c| c.earlier.iter().all(|&e| e != 0))
            .collect();
        let under: Vec<(i32, i32)> = t_cells.iter().map(|&(x, y)| (x as i32, y as i32 - 1)).collect();
        (sources, to_grid(&under), under.iter().any(|&(_, y)| y < 0))
    };
    let slot = Slot { corners: open.iter().fold(0, |m, b| m | b), need: need as u32, sources };
    let props = Props::new(s, t_mask, extra, avail);
    // A set is kept only under the one (rows, extra) pair it really clears, so duplicates
    // can only come from the corner choices below: a set is found under every choice of corners
    // it fills as long as each piece fills a cell the choice requires. The first one counts.
    let found_before = |set: &[u32], grid: Grid, choice: u32| {
        let filled = (0..open.len()).filter(|&i| grid & open[i] != 0).fold(0u32, |m, i| m | 1 << i);
        (0..choice).filter(|c| c.count_ones() as usize == need && c & !filled == 0).any(|c| {
            let required = (0..open.len()).filter(|&i| c & (1 << i) != 0).fold(base_required, |m, i| m | open[i]);
            set.iter().all(|&i| s.masks[i as usize] & required != 0)
        })
    };
    for choice in 0u32..(1 << open.len()) {
        if choice.count_ones() as usize != need {
            continue;
        }
        let corners = (0..open.len()).filter(|&i| choice & (1 << i) != 0).fold(0, |m, i| m | open[i]);
        let mut cover = Cover::new(
            s,
            extra,
            row_cells,
            field | t_mask,
            base_required | corners,
            avail,
            row_mask(full & !fill_rows, height),
            row_mask(full & fill_rows, height),
        );
        // Scaffold and roof pieces only add blocks, so once the field and the pieces chosen so
        // far put a block under the T and block every kick source, no T-spin of any kind can
        // follow, and the whole branch is skipped. `classify` would still list a set whose T
        // floats as unbuildable, so only a T on the ground counts.
        cover.entry = Some(Entry { base: field, ground, on_floor, sources: slot.sources.iter().map(|c| c.empty).collect() });
        cover.props = Some(&props);
        if s.stopped() {
            return;
        }
        // Each set is checked as soon as the cover search finds it, so the first-solution
        // search can stop early.
        cover.run(0, PieceCounter::EMPTY, &mut Vec::new(), &mut |chosen, hanging| {
            if s.stopped() {
                return;
            }
            // The other pieces complete exactly `extra`; the T completes `rows`.
            let grid = chosen.iter().fold(field, |g, &i| g | s.masks[i as usize]);
            if full_rows(grid, height) != extra || full_rows(grid | t_mask, height) != full {
                return;
            }
            if found_before(chosen, grid, choice) || !incidental(s, t, rows | extra, fill_rows, chosen) {
                return;
            }
            let left = chosen.iter().fold(avail, |left, &i| remove(left, s.pieces[i as usize].piece));
            if !props.can_hold(s, hanging, grid, left) {
                return;
            }
            let mut set = chosen.to_vec();
            set.sort_unstable();
            // solution-finder adds corner (wall) pieces only while the fill pieces alone leave
            // fewer than three corners.
            let (line_part, wall_part): (Vec<u32>, Vec<u32>) =
                set.iter().partition(|&&i| s.masks[i as usize] & base_required != 0);
            if !wall_part.is_empty() {
                let grid = line_part.iter().fold(field, |g, &i| g | s.masks[i as usize]);
                let cols = Columns::from_grid(grid, height, extra);
                let t_now = visible(t, height, extra);
                let corners = [(-1, 1), (1, 1), (1, -1), (-1, -1)]
                    .iter()
                    .filter(|&&(dx, dy)| cols.is_filled(t_now.x as i32 + dx, t_now.y as i32 + dy))
                    .count();
                if corners >= 3 {
                    return;
                }
            }
            classify(s, builder, t, rows, extra, &set, avail, &slot, out);
        });
    }
}

/// Rows cleared outside the fill range must be completed only by pieces that also
/// reach a cleared row inside it.
fn incidental(s: &Search, t: &Placement, cleared: u16, fill_rows: u16, set: &[u32]) -> bool {
    let outside = cleared & !fill_rows;
    if outside == 0 {
        return true;
    }
    let inside = row_mask(cleared & fill_rows, s.req.height);
    let out_cells = row_mask(outside, s.req.height);
    std::iter::once(mask_of(t)).chain(set.iter().map(|&i| s.masks[i as usize])).all(|m| m & out_cells == 0 || m & inside != 0)
}

/// Check one fill set: add scaffolds if pieces float, then roofs if the T cannot spin in.
#[allow(clippy::too_many_arguments)]
///
fn classify(s: &Search, builder: &mut Builder, t: &Placement, rows: u16, extra: u16, set: &[u32], avail: PieceCounter, slot: &Slot, out: &mut Vec<SpinSolution>) {
    if !s.step() {
        return;
    }
    let mut found = Vec::new();
    classify_inner(s, builder, t, rows, extra, set, avail, slot, &mut found);
    // solution-finder applies the necessity filter only together with the roof search.
    let before = out.len();
    out.extend(found.into_iter().filter(|sol| !s.req.search_roof || all_necessary(s, builder, sol, rows)));
    if s.first && out[before..].iter().any(|sol| sol.mark == Mark::Spin) {
        s.stop.store(true, Ordering::Relaxed);
    }
}

/// Every piece that does not take part in the T's line clear must be needed: for the
/// T-spin corners, to hold up another piece, or for the T to rotate in.
fn all_necessary(s: &Search, builder: &mut Builder, sol: &SpinSolution, rows: u16) -> bool {
    let height = s.req.height;
    let field = s.field_def.grid;
    let ops: Vec<Placed> = sol.fill.iter().chain(&sol.roof).copied().collect();
    (0..ops.len()).all(|i| {
        let op = &ops[i];
        if rows_of(mask_of(op), height) & rows != 0 {
            return true;
        }
        let others: Vec<Placed> = ops.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, p)| *p).collect();
        let grid = others.iter().fold(field, |g, p| g | mask_of(p));
        let cleared = full_rows(grid, height);
        // A piece split by a cleared row only exists while that row is cleared.
        if others.iter().any(|p| p.need() & !cleared != 0) {
            return true;
        }
        let cols = Columns::from_grid(grid, height, cleared);
        let t_now = visible(&sol.t, height, cleared);
        let corners = [(-1, 1), (1, 1), (1, -1), (-1, -1)]
            .iter()
            .filter(|&&(dx, dy)| cols.is_filled(t_now.x as i32 + dx, t_now.y as i32 + dy))
            .count();
        corners < 3 || first_unsupported(field, &others, &sol.t, height).is_some() || t_spin(builder, s.req.movement, &cols, &t_now, height).0 == TSpin::None
    })
}

#[allow(clippy::too_many_arguments)]
fn classify_inner(s: &Search, builder: &mut Builder, t: &Placement, rows: u16, extra: u16, set: &[u32], avail: PieceCounter, slot: &Slot, out: &mut Vec<SpinSolution>) {
    let req = s.req;
    let height = req.height;
    let field = s.field_def.grid;
    let t_mask = mask_of(t);
    let filled = set.iter().fold(field, |g, &i| g | s.masks[i as usize]);
    // The other pieces complete exactly `extra`; the T completes `rows`.
    if full_rows(filled, height) != extra || full_rows(filled | t_mask, height) != rows | extra {
        return;
    }
    let fill: Vec<Placed> = set.iter().map(|&i| s.pieces[i as usize]).collect();
    let mut remaining = avail;
    for p in &fill {
        remaining = remove(remaining, p.piece);
    }
    let lines = rows.count_ones();
    let make = |side, mark, scaffold: &[Placed], roof: Vec<Placed>, order: Vec<Placed>, kind, name| {
        let all = scaffold.iter().chain(&roof).fold(filled, |g, p| g | mask_of(p)) | t_mask;
        let mut pieces = fill.clone();
        pieces.extend_from_slice(scaffold);
        SpinSolution { mark, side, t: *t, fill: pieces, roof, order, kind, name, lines, holes: holes_after(all, rows | extra, height), cleared: rows | extra }
    };
    let unbuildable = || make(Side::Both, Mark::Unbuildable, &[], Vec::new(), Vec::new(), TSpin::None, TSpinName::Regular);

    // solution-finder adds corner (wall) pieces after the scaffold stage, so a fill piece that
    // only a split wall piece holds up can never be stacked: that wall piece needs a row the
    // fill piece itself completes, and the scaffold stage refuses such a piece.
    {
        let row_cells = row_mask(rows | extra, height) & !field & !t_mask;
        let (line, wall): (Vec<Placed>, Vec<Placed>) = fill.iter().partition(|p| mask_of(*p) & row_cells != 0);
        for w in wall.iter().filter(|w| w.need() != 0) {
            let others = fill.iter().filter(|p| *p != w).fold(field, |g, p| g | mask_of(p));
            let hit = line.iter().any(|a| rows_of(mask_of(a), height) & w.need() != 0 && !is_supported(others & !mask_of(a), a, a.need()));
            if hit {
                return;
            }
        }
    }

    // Scaffolds: extra pieces under floating pieces (fewest first). Each variant is
    // (scaffold, the pieces to stack in the order the build check takes them).
    // A set that cannot be stacked is still listed (as unbuildable) when its T spins in.
    let variants: Vec<(Vec<Placed>, Vec<Placed>)> = if all_supported(field, &fill, t, height) {
        vec![(Vec::new(), fill.clone())]
    } else {
        let found = search_scaffold(s, t, rows, extra, &fill, remaining);
        if found.is_empty() {
            return; // solution-finder drops fill sets it cannot support
        }
        found
    };

    // solution-finder's wall stage: when the fill pieces alone leave fewer than three T
    // corners, the corner that stays empty is closed to the roof pieces.
    let forbidden = {
        let row_cells = row_mask(rows | extra, height) & !field & !t_mask;
        let line_grid = set.iter().filter(|&&i| s.masks[i as usize] & row_cells != 0).fold(field, |g, &i| g | s.masks[i as usize]);
        let all_grid = filled;
        let cells = corner_cells(t, extra, height);
        let count = |g: Grid| cells.iter().filter(|c| c.is_none_or(|b| g & b != 0)).count();
        if count(line_grid) >= 3 {
            0
        } else {
            cells.iter().flatten().filter(|&&b| all_grid & b == 0).fold(0, |m, &b| m | b)
        }
    };
    for (scaffold, stack) in variants {
        // The build check runs only once a T-spin (with or without a roof) needs its answer:
        // most variants never get that far.
        let mut left = remaining;
        for p in &scaffold {
            left = remove(left, p.piece);
        }
        let base = scaffold.iter().fold(filled, |g, p| g | mask_of(p));
        let cols = Columns::from_grid(base, height, extra);
        let t_now = visible(t, height, extra);
        let (kind, name) =
            if slot.ready(base) { t_spin(builder, req.movement, &cols, &t_now, height) } else { (TSpin::None, TSpinName::Regular) };
        if kind != TSpin::None {
            for (side, order) in build_orders(s, builder, &stack) {
                out.push(make(side, if order.is_none() { Mark::Unbuildable } else { Mark::Spin }, &scaffold, Vec::new(), order.unwrap_or_default(), kind, name));
            }
            continue;
        }
        if !Movement::on_ground(&cols, &t_now) {
            out.push(unbuildable());
            continue;
        }
        // solution-finder counts every piece used so far (fill, scaffold and the T) against
        // `--max-roof`: the first roof piece is always allowed, a further one only while
        // pieces + roofs < max-roof.
        let used = fill.len() + scaffold.len() + 1;
        let max_roof = match req.max_roof {
            None => left.total() as usize,
            Some(0) => 0,
            Some(m) => m.saturating_sub(used + 1).max(1).min(left.total() as usize),
        };
        if req.search_roof && max_roof > 0 {
            let mut done: Vec<Placed> = fill.clone();
            done.extend_from_slice(&scaffold);
            // The roofs found do not depend on whether they are checked for a build order (a
            // T-spin ends the search either way), so the check runs on the roofs found. The
            // first-solution search stops at the first roof kept, so it checks as it goes.
            if s.first {
                let broken = build_order(s, builder, &stack).is_none();
                for (roof, order, kind, name) in search_roof(s, builder, t, base, rows, extra, &done, left, max_roof, forbidden, slot, !broken) {
                    out.push(make(Side::Both, if broken { Mark::Unbuildable } else { Mark::Spin }, &scaffold, roof, order, kind, name));
                }
                continue;
            }
            let roofs = search_roof(s, builder, t, base, rows, extra, &done, left, max_roof, forbidden, slot, false);
            if roofs.is_empty() {
                continue;
            }
            // Which fields the pieces below the roof cannot be stacked on: every roof found is
            // listed as unbuildable there, whether or not its own pieces can be.
            let below = build_orders(s, builder, &stack);
            let broken_on = |side: Side| below.iter().any(|(b, order)| order.is_none() && (*b == Side::Both || *b == side));
            let (on_field, on_mirror) = (broken_on(Side::Field), broken_on(Side::Mirror));
            for (roof, _, kind, name) in roofs {
                if on_field && on_mirror {
                    out.push(make(Side::Both, Mark::Unbuildable, &scaffold, roof, Vec::new(), kind, name));
                    continue;
                }
                let all: Vec<Placed> = done.iter().chain(&roof).copied().collect();
                let found = build_orders(s, builder, &all);
                let whole = found.len() == 1 && on_field == on_mirror;
                let sides: &[(Side, bool)] = if whole { &[(Side::Both, on_field)] } else { &[(Side::Field, on_field), (Side::Mirror, on_mirror)] };
                for &(side, broken) in sides {
                    if broken {
                        out.push(make(side, Mark::Unbuildable, &scaffold, roof.clone(), Vec::new(), kind, name));
                    } else if let Some(order) = found.iter().find(|(f, _)| *f == Side::Both || *f == side).and_then(|(_, order)| order.clone()) {
                        out.push(make(side, Mark::Spin, &scaffold, roof.clone(), order, kind, name));
                    }
                }
            }
        }
        // A set whose T cannot spin in even with roofs is not a solution (solution-finder never lists it).
    }
}

/// The four cells diagonal to the T centre, with the rows in `extra` skipped; `None` when the
/// corner is a wall or the floor (always filled).
fn corner_cells(t: &Placement, extra: u16, height: usize) -> Vec<Option<Grid>> {
    [(-1i32, 1i32), (1, 1), (1, -1), (-1, -1)]
        .iter()
        .filter_map(|&(dx, dy)| {
            let cx = t.x as i32 + dx;
            let mut cy = t.y as i32 + dy;
            while (0..height as i32).contains(&cy) && extra & (1 << cy) != 0 {
                cy += dy;
            }
            if !(0..WIDTH as i32).contains(&cx) || cy < 0 {
                Some(None)
            } else if cy < height as i32 {
                Some(Some(bit(cx as usize, cy as usize)))
            } else {
                None
            }
        })
        .collect()
}

/// `p` as seen after `cleared` rows are gone.
fn visible(p: &Placement, height: usize, cleared: u16) -> Placement {
    crate::buildup::current_placement(&pack_piece(&Placed::from(*p), height), cleared)
}

/// Does every piece (and the T) rest on something: the floor, a block or another piece?
/// (A necessary condition for stacking; full rows count as support.)
fn all_supported(field: Grid, pieces: &[Placed], t: &Placement, height: usize) -> bool {
    first_unsupported(field, pieces, t, height).is_none()
}

/// The first piece (the T last) that rests on nothing. Like solution-finder, a piece rests on
/// the field alone, or on the other pieces once the rows that one piece completes by itself
/// below it are gone (they clear at once and cannot hold anything); a piece split by cleared
/// rows rests on the row below the gap.
fn first_unsupported(field: Grid, pieces: &[Placed], t: &Placement, height: usize) -> Option<Placed> {
    let all = pieces.iter().fold(field, |g, p| g | mask_of(p));
    let t_rows = rows_of(mask_of(t), height);
    // Rows completed by a single piece (the T's rows do not count).
    let full = full_rows(all, height);
    let one_piece = (0..height).filter(|&r| full & (1 << r) != 0 && t_rows & (1 << r) == 0).fold(0u16, |m, r| {
        let touching = pieces.iter().filter(|p| rows_of(mask_of(*p), height) & (1 << r) != 0).count();
        if touching == 1 { m | 1 << r } else { m }
    });
    let supported = |p: &Placed| {
        let own = mask_of(p);
        let using = rows_of(own, height);
        if is_supported(field, p, p.need()) {
            return true;
        }
        let below = ((1u16 << using.trailing_zeros()) - 1) & one_piece & !using;
        is_supported(all & !own, p, p.need() | below)
    };
    if let Some(p) = pieces.iter().copied().find(|p| !supported(p)) {
        return Some(p);
    }
    // The T comes last: it may rest on anything, the others cannot rest on it.
    let t_placed = Placed::from(*t);
    (!supported(&t_placed)).then_some(t_placed)
}

/// Is some cell of `p` right above a block of `blocks` (or the floor), not counting the rows
/// in `skip` (they are gone)?
fn is_supported(blocks: Grid, p: &Placed, skip: u16) -> bool {
    let mut cells = mask_of(p);
    loop {
        if cells & ROW != 0 {
            return true;
        }
        let below = cells >> WIDTH;
        if skip == 0 {
            return blocks & below != 0;
        }
        let gone = row_mask(skip, MAX_HEIGHT);
        if blocks & below & !gone != 0 {
            return true;
        }
        // Cells above a row that is gone look further down.
        cells = below & gone;
        if cells == 0 {
            return false;
        }
    }
}

fn t_spin(builder: &mut Builder, movement: &Movement, cols: &Columns, t: &Placement, height: usize) -> (TSpin, TSpinName) {
    // Fewer than three filled corners is never a T-spin; skip the reachability search then.
    let (x, y) = (t.x as i32, t.y as i32);
    if [(-1, 1), (1, 1), (1, -1), (-1, -1)].iter().filter(|&&(dx, dy)| cols.is_filled(x + dx, y + dy)).count() < 3 {
        return (TSpin::None, TSpinName::Regular);
    }
    // Every remaining case needs the T's reach map (`tspin_forms` uses it), so take it from the
    // cache up front.
    let mut map = if movement.hard_only(Piece::T) { None } else { Some(builder.reach_map(movement, cols, Piece::T, height, false)) };
    if !movement.reachable(cols, t, height, &mut map) {
        return (TSpin::None, TSpinName::Regular);
    }
    movement.tspin_named(cols, t, height, &mut map)
}

/// [`Movement::tspin_possible_with_more_blocks`] with the loose map from the builder's cache
/// (`None`: not possible).
fn loose_possible(s: &Search, builder: &mut Builder, cols: &Columns, t: &Placement) -> Option<ReachMap> {
    let m = s.req.movement;
    if m.hard_only(Piece::T) {
        return None;
    }
    let loose = builder.reach_map(m, cols, Piece::T, s.req.height, true);
    m.tspin_possible_in_loose_map(cols, t, &loose).then_some(loose)
}

type Order = Option<Vec<Placed>>;

fn build_order(s: &Search, builder: &mut Builder, pieces: &[Placed]) -> Order {
    build_orders(s, builder, pieces).swap_remove(0).1
}

/// A build order on the field and, when the request asks for it and it is another one, on its
/// mirror image (the first-solution search only looks at the field).
fn build_orders(s: &Search, builder: &mut Builder, pieces: &[Placed]) -> Vec<(Side, Order)> {
    if pieces.is_empty() {
        return vec![(Side::Both, Some(Vec::new()))];
    }
    let packs: Vec<PackPiece> = pieces.iter().map(|p| pack_piece(p, s.req.height)).collect();
    let refs: Vec<&PackPiece> = packs.iter().collect();
    let ctx = BuildContext { field: &s.field_def, movement: s.req.movement, sequences: &s.any_order, use_hold: false, line_clear: true };
    let placed = |order: Vec<u8>| order.iter().map(|&i| pieces[i as usize]).collect();
    let (order, image) = builder.find_order_mirrored(&ctx, &refs);
    if s.first || order == image {
        vec![(Side::Both, order.map(placed))]
    } else {
        vec![(Side::Field, order.map(placed)), (Side::Mirror, image.map(placed))]
    }
}

/// Every set of extra pieces that holds up the floating pieces, found like solution-finder's
/// scaffold stage: breadth first by piece count, each step putting a piece under a floating
/// piece, skipping a set that equals a known solution or a known solution with one piece swapped.
/// Each entry is `(scaffold, fill and scaffold pieces in the order they were added)`.
fn search_scaffold(
    s: &Search,
    t: &Placement,
    rows: u16,
    extra: u16,
    fill: &[Placed],
    remaining: PieceCounter,
) -> Vec<(Vec<Placed>, Vec<Placed>)> {
    // Every scaffold needs a piece.
    if remaining.total() == 0 {
        return Vec::new();
    }
    let height = s.req.height;
    let field = s.field_def.grid;
    let t_mask = mask_of(t);
    let mut found: Vec<(Vec<Placed>, Vec<Placed>)> = Vec::new();
    let mut solutions: FxHashSet<Vec<Placed>> = FxHashSet::default();
    let mut level: Vec<Vec<Placed>> = vec![Vec::new()];
    while !level.is_empty() {
        let mut next_level: Vec<Vec<Placed>> = Vec::new();
        for chain in &level {
            if !s.step() {
                return found;
            }
            let mut pieces = fill.to_vec();
            pieces.extend_from_slice(chain);
            let Some(floating) = first_unsupported(field, &pieces, t, height) else {
                continue;
            };
            let mut left = remaining;
            for p in chain {
                left = remove(left, p.piece);
            }
            if left.total() == 0 {
                continue;
            }
            let occupied = pieces.iter().fold(field | t_mask, |g, p| g | mask_of(p));
            let non_t = occupied & !t_mask;
            let own = mask_of(&floating);
            let floating_rows = rows_of(own, height);
            let under = floating.cells().iter().filter(|c| c.1 > 0).fold(0, |g, &(x, y)| g | bit(x as usize, y as usize - 1)) & !own;
            // Placements of the pieces left touching a cell under the floating piece, in table
            // order (each placement once).
            let mut candidates: Vec<u32> = Vec::new();
            let mut cells = under;
            while cells != 0 {
                let c = cells.trailing_zeros() as usize;
                for piece in Piece::ALL {
                    if left.get(piece) > 0 {
                        candidates.extend_from_slice(&s.by_cell_piece[c * 7 + piece.index()]);
                    }
                }
                cells &= cells - 1;
            }
            candidates.sort_unstable();
            candidates.dedup();
            for &i in &candidates {
                let i = i as usize;
                let m = s.masks[i];
                if m & occupied != 0 {
                    continue;
                }
                let p = s.pieces[i];
                if p.need() & !extra != 0 || p.need() & floating_rows != 0 || full_rows(non_t | m, height) != extra || full_rows(non_t | m | t_mask, height) != rows | extra {
                    continue;
                }
                let mut keys = chain.clone();
                keys.push(p);
                keys.sort();
                let swapped = solutions.contains(&keys)
                    || chain.iter().any(|q| {
                        let mut k: Vec<Placed> = keys.iter().filter(|x| *x != q).copied().collect();
                        k.sort();
                        solutions.contains(&k)
                    });
                if swapped {
                    continue;
                }
                let mut next = chain.clone();
                next.push(p);
                let mut all = fill.to_vec();
                all.extend_from_slice(&next);
                if first_unsupported(field, &all, t, height).is_none() {
                    solutions.insert(keys.clone());
                    found.push((keys, all));
                } else {
                    next_level.push(next);
                }
            }
        }
        level = next_level;
    }
    found
}

type Roofed = (Vec<Placed>, Vec<Placed>, TSpin, TSpinName);

/// Smallest sets of extra pieces (each resting on the stack) that let the T spin in.
#[allow(clippy::too_many_arguments)]
fn search_roof(
    s: &Search,
    builder: &mut Builder,
    t: &Placement,
    filled: Grid,
    rows: u16,
    extra: u16,
    done: &[Placed],
    remaining: PieceCounter,
    max_roof: usize,
    forbidden: Grid,
    slot: &Slot,
    check_build: bool,
) -> Vec<Roofed> {
    let height = s.req.height;
    let t_mask = mask_of(t);
    if slot.closed(filled) {
        return Vec::new();
    }
    // Rows left once the extra rows are gone, bottom up: a roof piece rests on the cell
    // below one of its cells in that frame.
    let kept: Vec<usize> = (0..height).filter(|&r| extra & (1 << r) == 0).collect();
    // Placements avoiding the blocked cells, as a bit set (same order as `s.pieces`).
    let words = s.occ_words;
    let mut free = vec![!0u64; words];
    if !s.pieces.len().is_multiple_of(64) {
        free[words - 1] = (1u64 << (s.pieces.len() % 64)) - 1;
    }
    let mut blocked = (filled | t_mask | forbidden) & area_mask(height);
    while blocked != 0 {
        let c = blocked.trailing_zeros() as usize;
        for (f, &o) in free.iter_mut().zip(&s.occ[c * words..(c + 1) * words]) {
            *f &= !o;
        }
        blocked &= blocked - 1;
    }
    // The corners and the earlier kicks still open must be filled by pieces of some roof: a source
    // stays only when the pieces left can do that without touching it.
    let mut usable = vec![0u64; words];
    for piece in Piece::ALL.into_iter().filter(|&p| remaining.get(p) > 0) {
        for (u, &o) in usable.iter_mut().zip(&s.of_piece[piece.index() * words..(piece.index() + 1) * words]) {
            *u |= o;
        }
    }
    for (f, u) in free.iter_mut().zip(&usable) {
        *f &= u;
    }
    let touching = |list: &[u64], cells: Grid| -> Vec<u64> {
        let mut out = vec![0u64; words];
        let mut cells = cells;
        while cells != 0 {
            let c = cells.trailing_zeros() as usize;
            for ((o, &l), &touch) in out.iter_mut().zip(list).zip(&s.occ[c * words..(c + 1) * words]) {
                *o |= l & touch;
            }
            cells &= cells - 1;
        }
        out
    };
    let missing_corners = slot.need.saturating_sub((slot.corners & filled).count_ones());
    let mut sources: Vec<&Source> = slot
        .sources
        .iter()
        .filter(|c| c.empty & filled == 0)
        .filter(|c| {
            let blocking = touching(&free, c.empty);
            let clear: Vec<u64> = free.iter().zip(&blocking).map(|(f, b)| f & !b).collect();
            let fillable = |cells: Grid| touching(&clear, cells).iter().any(|&w| w != 0);
            c.earlier.iter().all(|&e| e & filled != 0 || fillable(e))
                && (missing_corners == 0 || {
                    let mut open = slot.corners & !filled;
                    let mut n = 0;
                    while open != 0 {
                        n += fillable(open & open.wrapping_neg()) as u32;
                        open &= open - 1;
                    }
                    n >= missing_corners
                })
        })
        .collect();
    if sources.is_empty() {
        return Vec::new();
    }
    // Last, as it needs a search: the T must get to the source and into the slot.
    let Some(loose) = loose_possible(s, builder, &Columns::from_grid(filled, height, extra), &visible(t, height, extra)) else {
        return Vec::new();
    };
    sources.retain(|c| loose.contains_exact(c.at.0, c.at.1, c.at.2));
    if sources.is_empty() {
        return Vec::new();
    }
    let free_indices = free.iter().enumerate().flat_map(|(w, &bits)| {
        std::iter::successors((bits != 0).then_some(bits), |&b| {
            let b = b & (b - 1);
            (b != 0).then_some(b)
        })
        .map(move |b| w * 64 + b.trailing_zeros() as usize)
    });
    let candidates: Vec<RoofPiece> = free_indices
        .filter_map(|i| {
            let (p, m) = (s.pieces[i], s.masks[i]);
            debug_assert!(m & (filled | t_mask | forbidden) == 0);
            // A piece that closes every kick source can be in no roof.
            if p.need() & !extra != 0 || sources.iter().all(|c| c.empty & m != 0) {
                return None;
            }
            let (mut support, mut on_floor) = (0, false);
            for (x, y) in p.cells() {
                let below = y as usize - (extra & ((1u16 << y) - 1)).count_ones() as usize;
                match below.checked_sub(1) {
                    None => on_floor = true,
                    Some(v) => support |= bit(x as usize, kept[v]),
                }
            }
            Some(RoofPiece { placed: p, mask: m, support, on_floor })
        })
        .collect();

    // Every inclusion-minimal roof: a set that works is not extended further (any
    // extra piece would be unnecessary).
    let mut found: Vec<Roofed> = Vec::new();
    let mut chosen: Vec<u32> = Vec::new();
    let ctx = RoofCtx { s, t, rows, extra, done, candidates: &candidates, slot, k: max_roof, check_build };
    if !s.first {
        let mut roofs = RoofSearch { c: &ctx, base: filled, chosen, banned: vec![false; candidates.len()], lists: Vec::new(), found };
        roofs.run(builder, filled, remaining);
        #[cfg(test)]
        tests::same_roofs(&ctx, builder, filled, remaining, &roofs.found);
        return roofs.found;
    }
    let mut seen: FxHashSet<Vec<u32>> = FxHashSet::default();
    roof_dfs(&ctx, builder, filled, remaining, &mut chosen, &mut seen, &mut found);
    found
}

struct RoofPiece {
    placed: Placed,
    mask: Grid,
    /// Cells it can rest on, and whether it rests on the floor.
    support: Grid,
    on_floor: bool,
}

struct RoofCtx<'a> {
    s: &'a Search<'a>,
    t: &'a Placement,
    rows: u16,
    extra: u16,
    done: &'a [Placed],
    candidates: &'a [RoofPiece],
    slot: &'a Slot,
    k: usize,
    check_build: bool,
}

/// The full roof search, led by what is still missing. While a chosen piece rests on nothing, some
/// other piece of the roof has to hold it up; while the slot is not ready, some piece has to fill a
/// corner or block an earlier kick. Only pieces that do so are tried, so pieces may float for a
/// while. Once nothing is missing and the T still cannot get in, a piece may be there just to
/// guide it, and every supported piece is tried.
///
/// Each roof holds at least one of the pieces tried at a step, and it is looked for under the first of
/// them only: the later ones run without the earlier ones, so no set comes up twice.
struct RoofSearch<'a, 'b> {
    c: &'a RoofCtx<'b>,
    /// Blocks without the roof.
    base: Grid,
    chosen: Vec<u32>,
    /// Candidates tried before in a step above.
    banned: Vec<bool>,
    /// One reused list per depth.
    lists: Vec<Vec<u32>>,
    found: Vec<Roofed>,
}

impl RoofSearch<'_, '_> {
    /// The free cells that would hold up the chosen pieces not standing on the blocks yet (`None`:
    /// all stand).
    fn missing_support(&self, filled: Grid) -> Option<Grid> {
        let mut standing = self.base;
        let mut open: u32 = (1 << self.chosen.len()) - 1;
        // Two floating pieces must not count as each other's support.
        while standing != filled {
            let before = open;
            for (i, &p) in self.chosen.iter().enumerate().filter(|(i, _)| before >> i & 1 != 0) {
                let p = &self.c.candidates[p as usize];
                if p.on_floor || p.support & standing != 0 {
                    standing |= p.mask;
                    open &= !(1 << i);
                }
            }
            if open == before {
                let under = (0..self.chosen.len()).filter(|i| open >> i & 1 != 0);
                return Some(under.fold(0, |m, i| m | self.c.candidates[self.chosen[i] as usize].support) & !filled);
            }
        }
        None
    }

    /// Can the chosen pieces be added one by one, each resting on something, without the T spinning in
    /// before the last one? (Otherwise a smaller roof does.)
    fn in_some_order(&self, builder: &mut Builder) -> bool {
        // Per subset: 0 unknown, 1 no, 2 yes.
        let mut known = vec![0u8; 1 << self.chosen.len()];
        self.reachable_subset(builder, (1 << self.chosen.len()) - 1, true, &mut known)
    }

    fn reachable_subset(&self, builder: &mut Builder, set: usize, last: bool, known: &mut [u8]) -> bool {
        if set == 0 {
            return true;
        }
        if known[set] == 0 {
            let c = self.c;
            let grid = |set: usize| (0..self.chosen.len()).filter(|i| set >> i & 1 != 0).fold(self.base, |g, i| g | c.candidates[self.chosen[i] as usize].mask);
            let filled = grid(set);
            let height = c.s.req.height;
            let spins = !last
                && c.slot.ready(filled)
                && t_spin(builder, c.s.req.movement, &Columns::from_grid(filled, height, c.extra), &visible(c.t, height, c.extra), height).0 != TSpin::None;
            let ok = !spins
                && (0..self.chosen.len()).filter(|i| set >> i & 1 != 0).any(|i| {
                    let p = &c.candidates[self.chosen[i] as usize];
                    let rest = set & !(1 << i);
                    (p.on_floor || p.support & grid(rest) != 0) && self.reachable_subset(builder, rest, false, known)
                });
            known[set] = 1 + ok as u8;
        }
        known[set] == 2
    }

    fn run(&mut self, builder: &mut Builder, filled: Grid, remaining: PieceCounter) {
        let c = self.c;
        if !c.s.step() || c.slot.closed(filled) {
            return;
        }
        let height = c.s.req.height;
        let t_mask = mask_of(c.t);
        let left = c.k - self.chosen.len();
        let under = self.missing_support(filled);
        let ready = c.slot.ready(filled);
        if left == 0 && !(ready && under.is_none()) {
            return;
        }
        let depth = self.chosen.len();
        if self.lists.len() == depth {
            self.lists.push(Vec::new());
        }
        let mut list = std::mem::take(&mut self.lists[depth]);
        list.clear();
        let free = |banned: &[bool], i: usize, p: &RoofPiece| !banned[i] && p.mask & (filled | t_mask) == 0 && remaining.get(p.placed.piece) > 0;
        if let Some(under) = under {
            for (i, p) in c.candidates.iter().enumerate() {
                if p.mask & under != 0 && free(&self.banned, i, p) {
                    list.push(i as u32);
                }
            }
        } else if !ready {
            let missing = c.slot.need.saturating_sub((filled & c.slot.corners).count_ones());
            if missing > 0 {
                // With `n` corners open, one of any `n - missing + 1` of them gets filled.
                let mut corners = c.slot.corners & !filled;
                if corners.count_ones() < missing {
                    self.lists[depth] = list;
                    return;
                }
                for _ in 1..missing {
                    corners &= corners - 1;
                }
                for (i, p) in c.candidates.iter().enumerate() {
                    if p.mask & corners != 0 && free(&self.banned, i, p) {
                        list.push(i as u32);
                    }
                }
            } else {
                // For every source still open, the first earlier kick that is not blocked.
                let next: Vec<(Grid, Grid)> = c
                    .slot
                    .sources
                    .iter()
                    .filter(|s| s.empty & filled == 0)
                    .filter_map(|s| s.earlier.iter().find(|&&e| e & filled == 0).map(|&e| (s.empty, e)))
                    .collect();
                for (i, p) in c.candidates.iter().enumerate() {
                    if next.iter().any(|&(empty, e)| p.mask & e != 0 && p.mask & empty == 0) && free(&self.banned, i, p) {
                        list.push(i as u32);
                    }
                }
            }
        } else {
            let cols = Columns::from_grid(filled, height, c.extra);
            let t_now = visible(c.t, height, c.extra);
            let mut way = None;
            if depth > 0 {
                let (kind, name) = t_spin(builder, c.s.req.movement, &cols, &t_now, height);
                if kind != TSpin::None {
                    if self.in_some_order(builder) {
                        let mut key: Vec<Placed> = self.chosen.iter().map(|&i| c.candidates[i as usize].placed).collect();
                        key.sort();
                        self.found.push((key, Vec::new(), kind, name));
                    }
                    // A larger roof needs every piece only when it would fail without the last one,
                    // so another piece has to stand in the T's way first.
                    if left < 2 {
                        self.lists[depth] = list;
                        return;
                    }
                    let kept: Vec<usize> = (0..height).filter(|&r| c.extra & (1 << r) == 0).collect();
                    let cells = c.s.req.movement.tspin_way(&cols, &t_now, height).expect("the T spins in");
                    way = Some(cells.iter().filter(|c| (c.1 as usize) < kept.len()).fold(0, |m, &(x, y)| m | bit(x as usize, kept[y as usize])));
                } else if left == 0 || loose_possible(c.s, builder, &cols, &t_now).is_none() {
                    self.lists[depth] = list;
                    return;
                }
            }
            for (i, p) in c.candidates.iter().enumerate() {
                let wanted = match way {
                    Some(way) => p.mask & way != 0,
                    None => p.on_floor || p.support & filled != 0,
                };
                if wanted && free(&self.banned, i, p) {
                    list.push(i as u32);
                }
            }
        }
        for &i in &list {
            let p = &c.candidates[i as usize];
            let next = filled | p.mask;
            if full_rows(next, height) == c.extra && full_rows(next | t_mask, height) == c.rows | c.extra {
                self.chosen.push(i);
                self.run(builder, next, remove(remaining, p.placed.piece));
                self.chosen.pop();
            }
            self.banned[i as usize] = true;
        }
        for &i in &list {
            self.banned[i as usize] = false;
        }
        self.lists[depth] = list;
    }
}

/// The search for one roof ([`run_first`]): adds supported pieces in table order.
fn roof_dfs(
    c: &RoofCtx,
    builder: &mut Builder,
    filled: Grid,
    remaining: PieceCounter,
    chosen: &mut Vec<u32>,
    seen: &mut FxHashSet<Vec<u32>>,
    found: &mut Vec<Roofed>,
) {
    // The first-solution search needs only one roof.
    if !c.s.step() || (c.s.first && !found.is_empty()) {
        return;
    }
    let height = c.s.req.height;
    let t_mask = mask_of(c.t);
    if !chosen.is_empty() {
        let mut key = chosen.clone();
        key.sort_unstable();
        if !seen.insert(key) {
            return;
        }
        // Roof pieces only add blocks: when every kick source is closed, neither this set nor
        // any larger one is a roof.
        if c.slot.closed(filled) {
            return;
        }
        // A T-spin now is also possible with more blocks, so it is checked first; the looser
        // check below only prunes the larger sets. ([`search_roof`] checks the empty set.)
        let (kind, name) = if c.slot.ready(filled) {
            let cols = Columns::from_grid(filled, height, c.extra);
            t_spin(builder, c.s.req.movement, &cols, &visible(c.t, height, c.extra), height)
        } else {
            (TSpin::None, TSpinName::Regular)
        };
        if kind != TSpin::None {
            let mut key: Vec<Placed> = chosen.iter().map(|&i| c.candidates[i as usize].placed).collect();
            key.sort();
            let all: Vec<Placed> = c.done.iter().chain(&key).copied().collect();
            if !c.check_build {
                found.push((key, Vec::new(), kind, name));
            } else if let Some(order) = build_order(c.s, builder, &all) {
                found.push((key, order, kind, name));
            }
            return;
        }
    }
    if chosen.len() >= c.k {
        return;
    }
    // The last piece has to make the slot ready.
    let last = chosen.len() + 1 == c.k;
    // Checked once a larger set is about to be tried (the empty set was checked by the caller).
    let mut loose_checked = chosen.is_empty();
    for (i, p) in c.candidates.iter().enumerate() {
        if p.mask & (filled | t_mask) != 0 || remaining.get(p.placed.piece) == 0 || !(p.on_floor || p.support & filled != 0) {
            continue;
        }
        let next = filled | p.mask;
        if last && !c.slot.ready(next) {
            continue;
        }
        if full_rows(next, height) != c.extra || full_rows(next | t_mask, height) != c.rows | c.extra {
            continue;
        }
        if !loose_checked {
            loose_checked = true;
            let cols = Columns::from_grid(filled, height, c.extra);
            if loose_possible(c.s, builder, &cols, &visible(c.t, height, c.extra)).is_none() {
                return;
            }
        }
        chosen.push(i as u32);
        roof_dfs(c, builder, next, remove(remaining, p.placed.piece), chosen, seen, found);
        chosen.pop();
    }
}

/// Holes after the T-spin clears `rows`, counted as the Java version does: empty cells that sit
/// directly under a block (the field shifted down one row, minus the field itself).
fn holes_after(grid: Grid, rows: u16, height: usize) -> u32 {
    let mut cols = Columns::from_grid(grid, height, rows);
    cols.clear_lines();
    cols.0.iter().map(|&c| ((c >> 1) & !c).count_ones()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kicks::RotationSystem;
    use crate::reach::DropType;

    /// Every roof search of the tests is repeated by adding supported pieces in every order. Both ways
    /// must find the same roofs, apart from those with a piece the T-spin works without (they are
    /// dropped later in any case).
    pub(super) fn same_roofs(c: &RoofCtx, builder: &mut Builder, filled: Grid, remaining: PieceCounter, found: &[Roofed]) {
        let height = c.s.req.height;
        let mut listed = Vec::new();
        roof_dfs(c, builder, filled, remaining, &mut Vec::new(), &mut FxHashSet::default(), &mut listed);
        let mut needed = |roofs: &[Roofed]| -> Vec<Vec<Placed>> {
            let mut out: Vec<Vec<Placed>> = roofs.iter().map(|r| r.0.clone()).collect();
            out.retain(|roof| {
                (0..roof.len()).all(|i| {
                    let rest: Vec<&RoofPiece> = roof.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, p)| c.candidates.iter().find(|q| q.placed == *p).unwrap()).collect();
                    let grid = rest.iter().fold(filled, |g, p| g | p.mask);
                    rest.iter().any(|p| !p.on_floor && p.support & grid == 0)
                        || t_spin(builder, c.s.req.movement, &Columns::from_grid(grid, height, c.extra), &visible(c.t, height, c.extra), height).0 == TSpin::None
                })
            });
            out.sort();
            out
        };
        assert_eq!(needed(&listed), needed(found));
    }

    /// Roofs that need a piece only because another one is in the T's way (see [`RoofSearch`]).
    #[test]
    fn roofs_with_a_guide_piece() {
        let field = (0..3).flat_map(|x| [(x, 0), (x + 7, 0)]).chain([(0, 1), (1, 1), (7, 1), (8, 1), (9, 1), (0, 2), (1, 2)]).fold(0, |g, (x, y)| g | bit(x, y));
        let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let pieces = "TLTILJO".chars().fold(PieceCounter::EMPTY, |c, p| c.add(Piece::from_char(p).unwrap()));
        let req = SpinRequest { field, height: 6, fill_bottom: 0, fill_top: 4, required_lines: 2, pieces, search_roof: true, max_roof: None, movement: &movement };
        let all = run(&req).unwrap();
        // `same_roofs` does the comparing; larger roofs must be there to compare.
        assert!((0..all.len()).any(|i| all.get(i).roof.len() >= 3));
    }

    /// solution-finder's documentation example (`spin -t v115@zgD8FeE8EeF8DeG8CeH8LeAgH -p *p7 -ft 4`)
    /// reports 201 solutions; the same 201 fields are found here.
    #[test]
    fn docs_example_matches_solution_finder() {
        let rows = ["XXXX______", "XXXXX_____", "XXXXXX____", "XXXXXXX___", "XXXXXXXX__"];
        let mut field: Grid = 0;
        for (y, row) in rows.iter().rev().enumerate() {
            for (x, c) in row.chars().enumerate() {
                if c == 'X' {
                    field |= bit(x, y);
                }
            }
        }
        let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let pieces = Piece::ALL.iter().fold(PieceCounter::EMPTY, |c, &p| c.add(p));
        let req = SpinRequest {
            field,
            height: 6,
            fill_bottom: 0,
            fill_top: 4,
            required_lines: 2,
            pieces,
            search_roof: true,
            max_roof: None,
            movement: &movement,
        };
        let solutions = run(&req).unwrap();
        assert_eq!(solutions.iter().filter(|s| s.mark == Mark::Spin).count(), 201);
    }

    /// Every exact cover of `required`, found by always branching on the lowest uncovered cell
    /// and testing each piece in full there (blocked cells, used cells, pieces left).
    #[allow(clippy::too_many_arguments)]
    fn covers_lowest_first(s: &Search, required: Grid, blocked: Grid, avail: PieceCounter, used: Grid, counter: PieceCounter, chosen: &mut Vec<u32>, out: &mut Vec<Vec<u32>>) {
        let uncovered = required & !used;
        if uncovered == 0 {
            let mut set = chosen.clone();
            set.sort_unstable();
            out.push(set);
            return;
        }
        for &i in &s.by_cell[uncovered.trailing_zeros() as usize] {
            let m = s.masks[i as usize];
            let placed = &s.pieces[i as usize];
            let next = counter.add(placed.piece);
            if m & (used | blocked) == 0 && placed.need() == 0 && avail.contains(next) {
                chosen.push(i);
                covers_lowest_first(s, required, blocked, avail, used | m, next, chosen, out);
                chosen.pop();
            }
        }
    }

    /// Branching on the cell with the fewest fitting pieces, and stopping where some cell has
    /// none, finds the same covers as the plain lowest-cell search.
    #[test]
    fn cover_search_finds_every_cover() {
        let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let left2 = (0..4).fold(0, |g, y| g | bit(0, y) | bit(1, y));
        for (field, height, rows, pieces) in [
            (docs_field(), 6, 0b1111u16, "TIJLOSZ"),
            (docs_field(), 6, 0b11, "IJLOSZ"),
            (0, 4, 0b11, "IJLOSZ"),
            (left2, 4, 0b111, "IJLOSZT"),
            (left2, 4, 0b1111, "IIJJLLOOSSZZ"),
        ] {
            let avail = pieces.chars().fold(PieceCounter::EMPTY, |c, ch| c.add(Piece::from_char(ch).unwrap()));
            let req = SpinRequest {
                field,
                height,
                fill_bottom: 0,
                fill_top: height,
                required_lines: 1,
                pieces: avail,
                search_roof: false,
                max_roof: None,
                movement: &movement,
            };
            let tables = Tables::new(field, height, false);
            let (search, ..) = prepare(&req, &tables, u64::MAX, false);
            let required = row_mask(rows, height) & !field;
            let mut want = Vec::new();
            covers_lowest_first(&search, required, field, avail, 0, PieceCounter::EMPTY, &mut Vec::new(), &mut want);
            let mut cover = Cover::new(&search, 0, 0, field, required, avail, 0, 0);
            let mut got = Vec::new();
            cover.run(0, PieceCounter::EMPTY, &mut Vec::new(), &mut |chosen, _| {
                let mut set = chosen.to_vec();
                set.sort_unstable();
                got.push(set);
            });
            want.sort_unstable();
            got.sort_unstable();
            assert!(!want.is_empty());
            assert_eq!(got, want, "rows {rows:b}, pieces {pieces}");
        }
    }

    fn docs_field() -> Grid {
        let rows = ["XXXX______", "XXXXX_____", "XXXXXX____", "XXXXXXX___", "XXXXXXXX__"];
        let mut field: Grid = 0;
        for (y, row) in rows.iter().rev().enumerate() {
            for (x, c) in row.chars().enumerate() {
                if c == 'X' {
                    field |= bit(x, y);
                }
            }
        }
        field
    }

    /// The first-solution search agrees with the full search on whether a T-spin exists,
    /// returns one of its solutions, and spends the same steps every time.
    #[test]
    fn run_first_finds_a_listed_solution_deterministically() {
        let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        for (pieces, lines) in [("TIJLOSZ", 2), ("TIJLOSZ", 3), ("TO", 2), ("TSZ", 1), ("IJLOSZT", 1)] {
            let counter = pieces.chars().fold(PieceCounter::EMPTY, |c, ch| c.add(Piece::from_char(ch).unwrap()));
            let req = SpinRequest {
                field: docs_field(),
                height: 6,
                fill_bottom: 0,
                fill_top: 4,
                required_lines: lines,
                pieces: counter,
                search_roof: true,
                max_roof: None,
                movement: &movement,
            };
            let all: Vec<SpinSolution> = run(&req).unwrap().into_iter().filter(|s| s.mark == Mark::Spin).collect();
            let first = run_first(&req, u64::MAX - 1).unwrap();
            assert!(!first.exhausted);
            assert_eq!(first.solution.is_some(), !all.is_empty(), "{pieces} {lines}");
            if let Some(sol) = &first.solution {
                assert!(all.iter().any(|a| a.t == sol.t && a.fill == sol.fill && a.roof == sol.roof), "{pieces} {lines}");
            }
            assert_eq!(run_first(&req, u64::MAX - 1).unwrap(), first);
        }
    }

    /// A session query returns exactly what `run_first` returns, steps included, for one-T and
    /// two-T piece sets alike.
    #[test]
    fn session_matches_run_first() {
        let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let base = SpinRequest {
            field: docs_field(),
            height: 6,
            fill_bottom: 0,
            fill_top: 4,
            required_lines: 1,
            pieces: PieceCounter::EMPTY.add(Piece::T),
            search_roof: true,
            max_roof: None,
            movement: &movement,
        };
        let session = SpinSession::new(base).unwrap();
        let mut builder = Builder::new();
        for pieces in ["T", "TO", "TIJ", "TSZL", "TIJLOS", "TIJLOSZ", "TTIJLO", "TTSZ"] {
            let counter = pieces.chars().fold(PieceCounter::EMPTY, |c, ch| c.add(Piece::from_char(ch).unwrap()));
            for lines in [1, 2, 3] {
                for budget in [0, 50, 500, 5000, u64::MAX - 1] {
                    let req = SpinRequest { pieces: counter, required_lines: lines, ..base };
                    let alone = run_first(&req, budget).unwrap();
                    let shared = session.first(counter, lines, budget, &mut builder).unwrap();
                    assert_eq!(alone, shared, "{pieces} {lines} {budget}");
                }
            }
        }
        assert!(session.first(PieceCounter::EMPTY.add(Piece::O), 2, 100, &mut builder).is_err());
    }

    /// A budget that runs out stops the search and says so; a larger one only finds more.
    #[test]
    fn run_first_respects_the_budget() {
        let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let counter = "TIJLOSZ".chars().fold(PieceCounter::EMPTY, |c, ch| c.add(Piece::from_char(ch).unwrap()));
        let req = SpinRequest {
            field: docs_field(),
            height: 6,
            fill_bottom: 0,
            fill_top: 4,
            required_lines: 2,
            pieces: counter,
            search_roof: true,
            max_roof: None,
            movement: &movement,
        };
        let none = run_first(&req, 0).unwrap();
        assert!(none.solution.is_none() && none.exhausted && none.steps == 0);
        let full = run_first(&req, u64::MAX - 1).unwrap();
        assert!(full.solution.is_some());
        let tight = run_first(&req, full.steps).unwrap();
        assert_eq!(tight.solution, full.solution);
        for budget in [1, full.steps / 2, full.steps - 1] {
            let short = run_first(&req, budget).unwrap();
            assert!(short.steps <= budget);
            assert!(short.solution == full.solution || (short.solution.is_none() && short.exhausted), "{budget}");
        }
    }

    /// With the mirror check, the solutions of the field and of its mirror image are exactly those
    /// of two separate runs, although SRS builds some on one of them only, and every build order
    /// can be stacked on the fields it is listed for.
    #[test]
    fn mirror_check_gives_both_fields() {
        let grid = |rows: [&str; 2]| rows.iter().rev().enumerate().flat_map(|(y, r)| r.chars().enumerate().filter(|c| c.1 == 'X').map(move |(x, _)| bit(x, y))).fold(0, |a, b| a | b);
        let plain = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let checked = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap().with_mirror_check();
        let solve = |rows: [&str; 2], pieces: &str, movement: &Movement| {
            let req = SpinRequest {
                field: grid(rows),
                height: 5,
                fill_bottom: 0,
                fill_top: 3,
                required_lines: 2,
                pieces: pieces.chars().fold(PieceCounter::EMPTY, |c, p| c.add(Piece::from_char(p).unwrap())),
                search_roof: true,
                max_roof: None,
                movement,
            };
            run(&req).unwrap()
        };
        // Cells instead of positions: a mirrored shape can have its axis on another cell.
        type Key = (Mark, Vec<(Piece, Vec<(i8, i8)>)>, u32, u32);
        let key = |s: &SpinSolution, flip: bool| -> Key {
            let mut pieces: Vec<_> = s
                .operations()
                .iter()
                .map(|p| {
                    let mut cells = p.cells().map(|(x, y)| (if flip { WIDTH as i8 - 1 - x } else { x }, y)).to_vec();
                    cells.sort_unstable();
                    (if flip { p.piece.mirrored() } else { p.piece }, cells)
                })
                .collect();
            pieces.sort();
            (s.mark, pieces, s.lines, s.holes)
        };
        let keys = |list: &SpinSolutions, skip: Side, flip: bool| {
            let mut out: Vec<Key> = list.iter().filter(|s| s.side != skip).map(|s| key(&s, flip)).collect();
            out.sort();
            out
        };
        // Every piece before the T locks at its place (up to the first cleared line).
        let stacks = |s: &SpinSolution, mut filled: Grid, flip: bool| {
            let cell = |&(x, y): &(i8, i8)| bit(if flip { WIDTH - 1 - x as usize } else { x as usize }, y as usize);
            s.order.iter().all(|p| {
                if full_rows(filled, 5) != 0 {
                    return true;
                }
                let mask = p.cells().iter().fold(0, |m, c| m | cell(c));
                let piece = if flip { p.piece.mirrored() } else { p.piece };
                let locked = plain.locked_placements(&Columns::from_grid(filled, 5, 0), piece, 5);
                filled |= mask;
                locked.iter().any(|q| q.cells().iter().fold(0, |m, &(x, y)| m | bit(x as usize, y as usize)) == mask)
            })
        };
        for (rows, pieces) in [(["__XX__X___", "__X___X_X_"], "TILJSOO"), (["__XX____XX", "__X______X"], "TIILJSO")] {
            let flipped = rows.map(|r| r.chars().rev().collect::<String>());
            let mirrored: String = pieces.chars().map(|c| Piece::from_char(c).unwrap().mirrored().name()).collect();
            let both = solve(rows, pieces, &checked);
            let field = solve(rows, pieces, &plain);
            let mirror = solve([&flipped[0], &flipped[1]], &mirrored, &plain);
            assert!(field.iter().chain(mirror.iter()).all(|s| s.side == Side::Both));
            assert!(both.iter().any(|s| s.side != Side::Both));
            assert!(keys(&both, Side::Mirror, false) == keys(&field, Side::Mirror, false), "field {rows:?}");
            assert!(keys(&both, Side::Field, false) == keys(&mirror, Side::Mirror, true), "mirror image of {rows:?}");
            let (here, there) = (grid(rows), grid([&flipped[0], &flipped[1]]));
            for s in both.iter() {
                assert!(s.side == Side::Mirror || stacks(&s, here, false), "{s:?}");
                assert!(s.side == Side::Field || stacks(&s, there, true), "{s:?}");
            }
        }
    }
}
