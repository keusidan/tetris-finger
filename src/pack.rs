//! Enumerating perfect-clear piece sets (exact cover of the empty cells).
//!
//! A [`PackPiece`] is a piece position in *original* coordinates. Its rows may be
//! non-contiguous: e.g. a vertical I that uses rows 0, 1 and 3 needs row 2 to be
//! cleared before it is placed (`need`). This is what solution-finder calls a
//! "separable mino", and it is how line clears in the middle of a setup are covered.
//!
//! The search always covers the lowest, leftmost empty cell next, so every set of
//! pieces is produced exactly once.

use crate::field::{FieldDef, Grid, WIDTH, bit};
use crate::pattern::{CounterFilter, PieceCounter};
use crate::piece::{Piece, Rotation, shape};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PackPiece {
    pub piece: Piece,
    pub rotation: Rotation,
    pub x: i8,
    /// Row of the axis block in original coordinates.
    pub axis_row: u8,
    pub mask: Grid,
    /// Rows occupied by this piece.
    pub using: u16,
    /// Rows that must already be cleared when this piece is placed.
    pub need: u16,
}

pub struct Packer {
    pub height: usize,
    pub field: Grid,
    pub pieces: Vec<PackPiece>,
    /// Indices into `pieces`, grouped by the lowest cell each piece covers.
    by_min_cell: Vec<Vec<u32>>,
    /// Indices into `pieces`, for every cell the piece covers.
    by_cell: Vec<Vec<u32>>,
    area: Grid,
}

/// Visit every increasing choice of `k` rows out of `0..height`.
fn row_choices(height: usize, k: usize, f: &mut impl FnMut(&[u8])) {
    fn go(start: usize, height: usize, k: usize, buf: &mut Vec<u8>, f: &mut impl FnMut(&[u8])) {
        if buf.len() == k {
            f(buf);
            return;
        }
        for y in start..height {
            if height - y < k - buf.len() {
                break;
            }
            buf.push(y as u8);
            go(y + 1, height, k, buf, f);
            buf.pop();
        }
    }
    go(0, height, k, &mut Vec::with_capacity(k), f);
}

impl Packer {
    pub fn new(field: &FieldDef) -> Packer {
        let height = field.height;
        let mut pieces = Vec::new();
        for piece in Piece::ALL {
            for &rotation in piece.canonical_rotations() {
                let s = shape(piece, rotation);
                let k = (s.max_y - s.min_y + 1) as usize;
                row_choices(height, k, &mut |rows| {
                    let using: u16 = rows.iter().fold(0, |acc, &y| acc | 1 << y);
                    let span: u16 = ((1u32 << (rows[k - 1] + 1)) - (1u32 << rows[0])) as u16;
                    let need = span & !using;
                    for x in -(s.min_x as i32)..(WIDTH as i32 - s.max_x as i32) {
                        let mut mask: Grid = 0;
                        for &(dx, dy) in &s.cells {
                            let row = rows[(dy - s.min_y) as usize] as usize;
                            mask |= bit((x + dx as i32) as usize, row);
                        }
                        if mask & field.grid != 0 {
                            continue;
                        }
                        pieces.push(PackPiece {
                            piece,
                            rotation,
                            x: x as i8,
                            axis_row: rows[(-s.min_y) as usize],
                            mask,
                            using,
                            need,
                        });
                    }
                });
            }
        }

        let mut by_min_cell = vec![Vec::new(); height * WIDTH];
        for (index, p) in pieces.iter().enumerate() {
            by_min_cell[p.mask.trailing_zeros() as usize].push(index as u32);
        }
        let mut by_cell = vec![Vec::new(); height * WIDTH];
        for (index, p) in pieces.iter().enumerate() {
            let mut m = p.mask;
            while m != 0 {
                by_cell[m.trailing_zeros() as usize].push(index as u32);
                m &= m - 1;
            }
        }
        Packer { height, field: field.grid, pieces, by_min_cell, by_cell, area: crate::field::area_mask(height) }
    }

    /// Split the search into independent subtrees (for parallel execution).
    /// Each task is a partial cover; finished covers may appear as tasks too.
    pub fn split(&self, counters: &CounterFilter, min_tasks: usize) -> Vec<PackTask> {
        let mut tasks = vec![PackTask { filled: self.field, counter: PieceCounter::EMPTY, chosen: Vec::new() }];
        for _ in 0..6 {
            if tasks.len() >= min_tasks {
                break;
            }
            let mut next = Vec::with_capacity(tasks.len() * 8);
            let mut expanded = false;
            for task in tasks {
                let empty = self.area & !task.filled;
                if empty == 0 {
                    next.push(task);
                    continue;
                }
                expanded = true;
                for &index in &self.by_min_cell[empty.trailing_zeros() as usize] {
                    let p = &self.pieces[index as usize];
                    if p.mask & task.filled != 0 {
                        continue;
                    }
                    let counter = task.counter.add(p.piece);
                    if !counters.allows(counter) {
                        continue;
                    }
                    let mut chosen = task.chosen.clone();
                    chosen.push(index);
                    if p.need != 0 && !self.line_clear_order_exists(&chosen) {
                        continue;
                    }
                    next.push(PackTask { filled: task.filled | p.mask, counter, chosen });
                }
            }
            tasks = next;
            if !expanded {
                break;
            }
        }
        tasks
    }

    /// Depth-first enumeration of all covers extending `task`.
    /// Only covers that admit an order of line clears are reported.
    pub fn search(&self, task: &PackTask, counters: &CounterFilter, on_cover: &mut impl FnMut(&[u32])) {
        self.search_while(task, counters, &mut |chosen| {
            on_cover(chosen);
            true
        });
    }

    /// Like [`Packer::search`], but stops as soon as `on_cover` returns `false` (for callers
    /// that only need one cover with some property). Returns `false` when it stopped early.
    pub fn search_while(&self, task: &PackTask, counters: &CounterFilter, on_cover: &mut impl FnMut(&[u32]) -> bool) -> bool {
        // Pieces placed plus empty cells / 4 stays the same down the search: when it exceeds every
        // allowed multiset, there is no cover.
        if task.counter.total() as u32 + (self.area & !task.filled).count_ones().div_ceil(4) > counters.max_total() {
            return true;
        }
        let mut chosen = task.chosen.clone();
        let mut separated: Vec<(u16, u16)> = chosen
            .iter()
            .map(|&i| &self.pieces[i as usize])
            .filter(|p| p.need != 0)
            .map(|p| (p.need, p.using))
            .collect();
        self.search_rec(task.filled, task.counter, counters, &mut chosen, &mut separated, on_cover)
    }

    fn search_rec(
        &self,
        filled: Grid,
        counter: PieceCounter,
        counters: &CounterFilter,
        chosen: &mut Vec<u32>,
        separated: &mut Vec<(u16, u16)>,
        on_cover: &mut impl FnMut(&[u32]) -> bool,
    ) -> bool {
        let empty = self.area & !filled;
        if empty == 0 {
            return on_cover(chosen);
        }
        if !parity_feasible(empty, counter, counters) {
            return true;
        }
        // Piece types already checked against the counters at this node, and those allowed.
        let (mut checked, mut allowed) = (0u8, 0u8);
        // For each piece type placed here, the types the counters still allow after it
        // (`u8::MAX` until needed; bit 7 is never a piece, so the value is never a real mask).
        let mut after = [u8::MAX; 7];
        for &index in &self.by_min_cell[empty.trailing_zeros() as usize] {
            let p = &self.pieces[index as usize];
            if p.mask & filled != 0 {
                continue;
            }
            let next_counter = counter.add(p.piece);
            let bit = 1u8 << p.piece.index();
            if checked & bit == 0 {
                checked |= bit;
                if counters.allows(next_counter) {
                    allowed |= bit;
                }
            }
            if allowed & bit == 0 {
                continue;
            }
            if p.need != 0 {
                separated.push((p.need, p.using));
                if !self.rows_clearable(separated) {
                    separated.pop();
                    continue;
                }
            }
            let types = &mut after[p.piece.index()];
            if !self.neighbours_coverable(filled | p.mask, p.mask, || {
                if *types == u8::MAX {
                    *types = Piece::ALL.iter().filter(|&&t| counters.allows(next_counter.add(t))).fold(0, |m, t| m | 1 << t.index());
                }
                *types
            }) {
                if p.need != 0 {
                    separated.pop();
                }
                continue;
            }
            chosen.push(index);
            let go_on = self.search_rec(filled | p.mask, next_counter, counters, chosen, separated, on_cover);
            chosen.pop();
            if p.need != 0 {
                separated.pop();
            }
            if !go_on {
                return false;
            }
        }
        true
    }

    /// Every empty cell next to the piece just placed can still be covered by some piece of a
    /// type the counters still allow (`types`, a bit per piece index, asked for only when an
    /// empty neighbour exists). Line-clear order is ignored, so a failure is certain; the
    /// allowed multisets are closed under taking fewer pieces, so a type that does not fit
    /// now cannot fit later either.
    #[inline]
    fn neighbours_coverable(&self, filled: Grid, placed: Grid, types: impl FnOnce() -> u8) -> bool {
        const NOT_LEFT: Grid = !column_mask(0);
        const NOT_RIGHT: Grid = !column_mask(WIDTH - 1);
        let around = ((placed & NOT_RIGHT) << 1) | ((placed & NOT_LEFT) >> 1) | (placed << WIDTH) | (placed >> WIDTH);
        let mut cells = around & self.area & !filled;
        if cells == 0 {
            return true;
        }
        let types = types();
        while cells != 0 {
            let c = cells.trailing_zeros() as usize;
            cells &= cells - 1;
            if !self.by_cell[c].iter().any(|&i| {
                let p = &self.pieces[i as usize];
                p.mask & filled == 0 && types >> p.piece.index() & 1 != 0
            }) {
                return false;
            }
        }
        true
    }

    /// Is there an order of line clears that lets every piece be placed?
    /// (solution-finder's `BuildUp.checksKeyDirectly`)
    pub fn line_clear_order_exists(&self, chosen: &[u32]) -> bool {
        let separated: Vec<(u16, u16)> = chosen
            .iter()
            .map(|&i| &self.pieces[i as usize])
            .filter(|p| p.need != 0)
            .map(|p| (p.need, p.using))
            .collect();
        self.rows_clearable(&separated)
    }

    /// Fixed point over the pieces that need rows cleared first, as `(need, using)`.
    /// Pieces without `need` can always go first, so they never block a row; a
    /// failure therefore needs a cycle among separated pieces, and adding pieces
    /// never turns a failure into a success (so partial sets can be pruned).
    fn rows_clearable(&self, separated: &[(u16, u16)]) -> bool {
        let fill: u16 = ((1u32 << self.height) - 1) as u16;
        let mut cleared: u16 = 0;
        let mut pending: u32 = if separated.len() >= 32 { u32::MAX } else { (1u32 << separated.len()) - 1 };
        loop {
            let mut next_cleared = fill;
            let mut still = 0u32;
            let mut bits = pending;
            while bits != 0 {
                let i = bits.trailing_zeros();
                bits &= bits - 1;
                let (need, using) = separated[i as usize];
                if need & !cleared != 0 {
                    still |= 1 << i;
                    next_cleared &= !using;
                }
            }
            if still == 0 {
                return true;
            }
            if next_cleared == cleared {
                return false;
            }
            cleared = next_cleared;
            pending = still;
        }
    }
}

/// Cells in column `x`.
const fn column_mask(x: usize) -> Grid {
    let mut mask: Grid = 0;
    let mut y = 0;
    while y < crate::field::MAX_HEIGHT {
        mask |= 1 << (y * WIDTH + x);
        y += 1;
    }
    mask
}

/// Cells in even columns.
const EVEN_COLUMNS: Grid = {
    let mut mask: Grid = 0;
    let mut i = 0;
    while i < crate::field::MAX_HEIGHT * WIDTH {
        if (i % WIDTH).is_multiple_of(2) {
            mask |= 1 << i;
        }
        i += 1;
    }
    mask
};

/// Column parity. Count empty cells in even minus odd columns: O, S, Z and
/// horizontal I/T cover two of each, L and J and vertical T are off by 2,
/// vertical I by 4. (Checkerboard parity is not used: a piece spanning a row that
/// is cleared in between changes colour pattern; columns are unaffected.)
/// So the remaining pieces must be able to absorb the imbalance.
#[inline]
pub fn parity_feasible(empty: Grid, counter: PieceCounter, counters: &CounterFilter) -> bool {
    let even = (empty & EVEN_COLUMNS).count_ones() as i32;
    let odd = (empty & !EVEN_COLUMNS).count_ones() as i32;
    let imbalance = (even - odd).unsigned_abs();
    if imbalance == 0 {
        return true;
    }
    let pieces = empty.count_ones() / 4;
    let max = counters.max_counts();
    let left = |p: Piece| (max[p.index()] as u32).saturating_sub(counter.get(p) as u32);
    let i = left(Piece::I).min(pieces);
    let ljt = (left(Piece::L) + left(Piece::J) + left(Piece::T)).min(pieces - i);
    4 * i + 2 * ljt >= imbalance
}

#[derive(Clone, Debug)]
pub struct PackTask {
    pub filled: Grid,
    pub counter: PieceCounter,
    pub chosen: Vec<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_covers_of_small_field() {
        // 1 row with 4 empty cells: only a horizontal I fits.
        let f = FieldDef::from_rows(&["XXX____XXX"], 1).unwrap();
        let packer = Packer::new(&f);
        let all = CounterFilter::new(vec![PieceCounter(0x000f_0f0f_0f0f_0f0f)]);
        let mut covers = Vec::new();
        for task in packer.split(&all, 1) {
            packer.search(&task, &all, &mut |c| covers.push(c.to_vec()));
        }
        assert_eq!(covers.len(), 1);
        assert_eq!(packer.pieces[covers[0][0] as usize].piece, Piece::I);
    }

    #[test]
    fn search_while_stops_at_the_first_false() {
        let f = FieldDef::from_rows(&["XXXX______", "XXXX______"], 2).unwrap();
        let packer = Packer::new(&f);
        let all = CounterFilter::new(vec![PieceCounter(0x000f_0f0f_0f0f_0f0f)]);
        let tasks = packer.split(&all, 1);
        let mut every = 0;
        for task in &tasks {
            packer.search(task, &all, &mut |_| every += 1);
        }
        assert!(every > 1);
        let mut seen = 0;
        let mut all_done = true;
        for task in &tasks {
            all_done &= packer.search_while(task, &all, &mut |_| {
                seen += 1;
                seen < 2
            });
            if !all_done {
                break;
            }
        }
        assert!(!all_done);
        assert_eq!(seen, 2);
    }

    #[test]
    fn too_few_pieces_means_no_cover() {
        // 8 empty cells, at most one piece.
        let f = FieldDef::from_rows(&["XX____XXXX", "XXXX____XX"], 2).unwrap();
        let packer = Packer::new(&f);
        let one = CounterFilter::new(vec![PieceCounter::EMPTY.add(Piece::I)]);
        assert_eq!(one.max_total(), 1);
        let mut n = 0;
        for task in packer.split(&one, 1) {
            packer.search(&task, &one, &mut |_| n += 1);
        }
        assert_eq!(n, 0);
    }

    #[test]
    fn neighbours_need_a_piece_type_still_allowed() {
        // Two empty columns 4 deep: a vertical I in the second leaves a well only an I fills.
        let f = FieldDef::from_rows(&["__XXXXXXXX"; 4], 4).unwrap();
        let packer = Packer::new(&f);
        let second = packer.pieces.iter().find(|p| p.piece == Piece::I && p.mask & bit(1, 0) != 0).unwrap().mask;
        let filled = packer.field | second;
        assert!(packer.neighbours_coverable(filled, second, || 1 << Piece::I.index()));
        assert!(!packer.neighbours_coverable(filled, second, || 0x7f & !(1 << Piece::I.index())));
        // The search agrees: two I pieces give one cover, a single I none.
        let count = |max: PieceCounter| {
            let counters = CounterFilter::new(vec![max]);
            let mut n = 0;
            for task in packer.split(&counters, 1) {
                packer.search(&task, &counters, &mut |_| n += 1);
            }
            n
        };
        assert_eq!(count(PieceCounter::EMPTY.add(Piece::I).add(Piece::I)), 1);
        assert_eq!(count(PieceCounter::EMPTY.add(Piece::I).add(Piece::T)), 0);
    }

    #[test]
    fn separable_pieces_have_need_rows() {
        let f = FieldDef::from_rows(&["_XXXXXXXXX", "_XXXXXXXXX", "XXXXXXXXXX", "_XXXXXXXXX", "_XXXXXXXXX"], 5)
            .unwrap();
        let packer = Packer::new(&f);
        let vertical: Vec<&PackPiece> = packer.pieces.iter().filter(|p| p.piece == Piece::I).collect();
        assert_eq!(vertical.len(), 1);
        assert_eq!(vertical[0].need, 0b00100);
        assert_eq!(vertical[0].using, 0b11011);
    }
}
