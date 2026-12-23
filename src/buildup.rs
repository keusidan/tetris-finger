//! Can a set of pieces actually be built in order from the given piece sequences?
//!
//! The search walks states `(placed set, position in the sequence automaton, hold)`.
//! Two memo tables keep it small:
//! * which pieces of a given type can be placed (on ground and reachable) after a
//!   given subset has been placed — the movement flood fill runs once per entry;
//! * states already known to fail.

use crate::field::{Columns, FieldDef, Grid, ROW, WIDTH, full_rows};
use crate::pack::PackPiece;
use crate::pattern::{SeqState, Sequences};
use crate::piece::{Piece, Placement};
use crate::reach::{Movement, ReachMap};
use rustc_hash::FxHashMap;

pub struct BuildContext<'a> {
    pub field: &'a FieldDef,
    pub movement: &'a Movement,
    pub sequences: &'a Sequences,
    pub use_hold: bool,
    /// Full rows are cleared (perfect clear search). `false` keeps them as blocks (setup).
    pub line_clear: bool,
}

/// Memo keyed by small integers. Entries are tagged with a generation number, so
/// starting a new candidate is O(1) instead of clearing a table.
#[derive(Default)]
struct Memo {
    generation: u32,
    dense: Vec<(u32, u32)>,
    use_dense: bool,
    sparse: FxHashMap<u64, u32>,
}

impl Memo {
    /// Keys up to 2^20 use a flat array; larger key spaces fall back to a hash map.
    const DENSE_BITS: usize = 20;

    fn reset(&mut self, key_bits: usize) {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.dense.iter_mut().for_each(|e| e.0 = 0);
            self.generation = 1;
        }
        self.use_dense = key_bits <= Self::DENSE_BITS;
        if self.use_dense {
            if self.dense.len() < 1 << key_bits {
                self.dense.resize(1 << key_bits, (0, 0));
            }
        } else {
            self.sparse.clear();
        }
    }

    #[inline]
    fn get(&self, key: u64) -> Option<u32> {
        if self.use_dense {
            let (g, v) = self.dense[key as usize];
            (g == self.generation).then_some(v)
        } else {
            self.sparse.get(&key).copied()
        }
    }

    #[inline]
    fn set(&mut self, key: u64, value: u32) {
        if self.use_dense {
            self.dense[key as usize] = (self.generation, value);
        } else {
            self.sparse.insert(key, value);
        }
    }
}

/// Per-thread scratch space, reused between candidates.
#[derive(Default)]
pub struct Builder {
    /// `(placed << 3 | piece)` -> pieces of that type that can lock now.
    placeable: Memo,
    /// `placed` -> can every remaining piece still be placed in some order? (0/1)
    completable: Memo,
    /// Sequence-search states known to fail, tagged with `search_generation`.
    failed: FxHashMap<(u32, u64, u8), u32>,
    /// One per `find_order` call (the failures depend on the sequences).
    search_generation: u32,
    /// The pieces and field `placeable` and `completable` hold answers for. Those answers do not
    /// depend on the sequences, so consecutive queries about the same set share them.
    memo_for: Option<MemoOwner>,
    path: Vec<u8>,
    /// Visible field of the last `filled` grid seen (several piece types query the same state).
    last_field: Option<(Grid, u16, Columns)>,
    /// Reachable positions per (visible field, piece), shared by every candidate this builder checks:
    /// candidate sets of one search share most of their intermediate fields.
    reach: ReachCache,
    /// Did an answer in `placeable` for this set differ on the field's mirror image? Only watched
    /// with [`Movement::with_mirror_check`].
    mirror_differs: bool,
    /// Reachable positions and searches with [`Movement::mirror`].
    mirror: Option<Box<Builder>>,
}

/// Flood-fill results keyed by the visible field and the piece. Valid for one movement and clear
/// line (`owner`); bounded, cleared when full.
#[derive(Default)]
struct ReachCache {
    owner: (usize, usize),
    /// Key: visible field, piece index | 8 for the loose map.
    maps: FxHashMap<(Columns, u8), ReachMap>,
}

impl ReachCache {
    const MAX_ENTRIES: usize = 1 << 16;

    fn get(&mut self, movement: &Movement, cols: &Columns, piece: Piece, height: usize) -> ReachMap {
        self.get_kind(movement, cols, piece, height, false)
    }

    fn get_kind(&mut self, movement: &Movement, cols: &Columns, piece: Piece, height: usize, loose: bool) -> ReachMap {
        let owner = (movement as *const Movement as usize, height);
        if self.owner != owner {
            self.maps.clear();
            self.owner = owner;
        }
        let key = (*cols, piece.index() as u8 | if loose { 8 } else { 0 });
        if let Some(map) = self.maps.get(&key) {
            return *map;
        }
        if self.maps.len() >= Self::MAX_ENTRIES {
            self.maps.clear();
        }
        let map = if loose { movement.loose_reach_map(cols, piece, height) } else { movement.reach_map(cols, piece, height) };
        self.maps.insert(key, map);
        map
    }
}

const NO_HOLD: u8 = 7;

#[derive(PartialEq)]
struct MemoOwner {
    pieces: Vec<PackPiece>,
    grid: Grid,
    height: usize,
    line_clear: bool,
    movement: usize,
}

impl Builder {
    /// [`Movement::reach_map`] (or with `loose` [`Movement::loose_reach_map`]) through this
    /// builder's cache.
    pub fn reach_map(&mut self, movement: &Movement, cols: &Columns, piece: Piece, height: usize, loose: bool) -> ReachMap {
        self.reach.get_kind(movement, cols, piece, height, loose)
    }

    pub fn new() -> Builder {
        Builder::default()
    }

    /// Start answering queries about `pieces`: keep the memo tables when they already belong to
    /// this set on this field, otherwise start them afresh.
    fn begin(&mut self, ctx: &BuildContext, pieces: &[&PackPiece]) {
        let same = self.memo_for.as_ref().is_some_and(|o| {
            o.grid == ctx.field.grid
                && o.height == ctx.field.height
                && o.line_clear == ctx.line_clear
                && o.movement == ctx.movement as *const Movement as usize
                && o.pieces.len() == pieces.len()
                && o.pieces.iter().zip(pieces).all(|(a, b)| a == *b)
        });
        if same {
            return;
        }
        self.placeable.reset(pieces.len() + 3);
        self.completable.reset(pieces.len());
        self.mirror_differs = false;
        self.memo_for = Some(MemoOwner {
            pieces: pieces.iter().map(|&&p| p).collect(),
            grid: ctx.field.grid,
            height: ctx.field.height,
            line_clear: ctx.line_clear,
            movement: ctx.movement as *const Movement as usize,
        });
        if ctx.line_clear && some_piece_floats(ctx.field, pieces) {
            self.completable.set(0, 0);
        }
    }

    /// Returns a build order (indices into `pieces`) if one exists.
    pub fn find_order(&mut self, ctx: &BuildContext, pieces: &[&PackPiece]) -> Option<Vec<u8>> {
        assert!(pieces.len() <= 32, "too many pieces for one candidate");
        self.begin(ctx, pieces);
        self.search_generation = self.search_generation.wrapping_add(1);
        if self.failed.len() > 1 << 20 || self.search_generation == 0 {
            self.failed.clear();
            self.search_generation = 1;
        }
        self.path.clear();

        // Most candidate sets cannot be stacked in any order at all; reject those
        // before looking at piece sequences.
        if !self.completable(ctx, pieces, 0, ctx.field.grid) {
            return None;
        }

        let mut out = [(Piece::T, ctx.sequences.roots().next()?); 7];
        for root in ctx.sequences.roots() {
            if ctx.use_hold {
                // Like solution-finder: the first piece starts "in hand" as the hold candidate.
                let n = ctx.sequences.next(root, &mut out);
                for &(first, state) in &out[..n] {
                    if self.dfs(ctx, pieces, 0, ctx.field.grid, state, first as u8) {
                        return Some(self.path.clone());
                    }
                }
            } else if self.dfs(ctx, pieces, 0, ctx.field.grid, root, NO_HOLD) {
                return Some(self.path.clone());
            }
        }
        None
    }

    /// Did the search about the last piece set meet a position that is reachable here but not on the
    /// field's mirror image, or the other way round? `false` proves that every query about that set
    /// has the same answer on both. Needs [`Movement::with_mirror_check`].
    pub fn mirror_differs(&self) -> bool {
        self.mirror_differs
    }

    /// [`Builder::find_order`] here and on the field's mirror image (its order is given for the
    /// pieces on this field). The second search only runs when the first one met a difference.
    /// Needs [`Movement::with_mirror_check`].
    pub fn find_order_mirrored(&mut self, ctx: &BuildContext, pieces: &[&PackPiece]) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
        let here = self.find_order(ctx, pieces);
        let image = match ctx.movement.mirror() {
            Some(movement) if self.mirror_differs => self.mirror.get_or_insert_default().find_order(&BuildContext { movement, ..*ctx }, pieces),
            _ => here.clone(),
        };
        (here, image)
    }

    /// For a piece set that can be stacked in some order, report every move
    /// `(field before, piece, field after)` that keeps the set completable.
    /// Returns false when the set cannot be stacked at all.
    pub fn stack_graph(&mut self, ctx: &BuildContext, pieces: &[&PackPiece], emit: &mut impl FnMut(Grid, &PackPiece, Grid)) -> bool {
        assert!(pieces.len() <= 32, "too many pieces for one candidate");
        self.begin(ctx, pieces);
        if !self.completable(ctx, pieces, 0, ctx.field.grid) {
            return false;
        }
        let all = if pieces.len() == 32 { u32::MAX } else { (1u32 << pieces.len()) - 1 };
        let mut seen: rustc_hash::FxHashSet<u32> = rustc_hash::FxHashSet::default();
        let mut stack = vec![(0u32, ctx.field.grid)];
        seen.insert(0);
        while let Some((placed, filled)) = stack.pop() {
            if placed == all {
                continue;
            }
            let mut types = 0u8;
            for (i, p) in pieces.iter().enumerate() {
                if placed & (1 << i) == 0 {
                    types |= 1 << p.piece.index();
                }
            }
            while types != 0 {
                let piece = Piece::from_index(types.trailing_zeros() as usize);
                types &= types - 1;
                let mut candidates = self.placeable_mask(ctx, pieces, placed, filled, piece);
                while candidates != 0 {
                    let i = candidates.trailing_zeros();
                    candidates &= candidates - 1;
                    let next = placed | 1 << i;
                    let next_filled = filled | pieces[i as usize].mask;
                    if !self.completable(ctx, pieces, next, next_filled) {
                        continue;
                    }
                    emit(filled, pieces[i as usize], next_filled);
                    if seen.insert(next) {
                        stack.push((next, next_filled));
                    }
                }
            }
        }
        true
    }

    /// Number of distinct orders in which the whole set can be stacked (ignoring sequences).
    pub fn count_orders(&mut self, ctx: &BuildContext, pieces: &[&PackPiece]) -> u64 {
        self.begin(ctx, pieces);
        let mut memo: FxHashMap<u32, u64> = FxHashMap::default();
        self.count_rec(ctx, pieces, 0, ctx.field.grid, &mut memo)
    }

    /// Depth-first search in the given list order (solution-finder's `BuildUpStream`): the first complete
    /// stack order whose piece sequence `accept` takes. Returns indices into `pieces`.
    pub fn first_accepted_order(&mut self, ctx: &BuildContext, pieces: &[&PackPiece], accept: &dyn Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
        assert!(pieces.len() <= 32, "too many pieces for one candidate");
        self.begin(ctx, pieces);
        if !self.completable(ctx, pieces, 0, ctx.field.grid) {
            return None;
        }
        let mut path = Vec::with_capacity(pieces.len());
        let mut seq = Vec::with_capacity(pieces.len());
        self.accepted_dfs(ctx, pieces, 0, ctx.field.grid, &mut path, &mut seq, accept).then_some(path)
    }

    #[allow(clippy::too_many_arguments)]
    fn accepted_dfs(
        &mut self,
        ctx: &BuildContext,
        pieces: &[&PackPiece],
        placed: u32,
        filled: Grid,
        path: &mut Vec<u8>,
        seq: &mut Vec<u8>,
        accept: &dyn Fn(&[u8]) -> bool,
    ) -> bool {
        if placed.count_ones() as usize == pieces.len() {
            return accept(seq);
        }
        for i in 0..pieces.len() {
            if placed & (1 << i) != 0 {
                continue;
            }
            let p = pieces[i];
            if self.placeable_mask(ctx, pieces, placed, filled, p.piece) & (1 << i) == 0 {
                continue;
            }
            if !self.completable(ctx, pieces, placed | 1 << i, filled | p.mask) {
                continue;
            }
            path.push(i as u8);
            seq.push(p.piece.index() as u8);
            if self.accepted_dfs(ctx, pieces, placed | 1 << i, filled | p.mask, path, seq, accept) {
                return true;
            }
            path.pop();
            seq.pop();
        }
        false
    }

    fn count_rec(&mut self, ctx: &BuildContext, pieces: &[&PackPiece], placed: u32, filled: Grid, memo: &mut FxHashMap<u32, u64>) -> u64 {
        let all = if pieces.len() == 32 { u32::MAX } else { (1u32 << pieces.len()) - 1 };
        if placed == all {
            return 1;
        }
        if let Some(&v) = memo.get(&placed) {
            return v;
        }
        let mut types = 0u8;
        for (i, p) in pieces.iter().enumerate() {
            if placed & (1 << i) == 0 {
                types |= 1 << p.piece.index();
            }
        }
        let mut total = 0u64;
        while types != 0 {
            let piece = Piece::from_index(types.trailing_zeros() as usize);
            types &= types - 1;
            let mut candidates = self.placeable_mask(ctx, pieces, placed, filled, piece);
            while candidates != 0 {
                let i = candidates.trailing_zeros();
                candidates &= candidates - 1;
                total += self.count_rec(ctx, pieces, placed | 1 << i, filled | pieces[i as usize].mask, memo);
            }
        }
        memo.insert(placed, total);
        total
    }

    fn dfs(
        &mut self,
        ctx: &BuildContext,
        pieces: &[&PackPiece],
        placed: u32,
        filled: Grid,
        state: SeqState,
        hold: u8,
    ) -> bool {
        if placed.count_ones() as usize == pieces.len() {
            return true;
        }
        let key = (placed, state.key(), hold);
        let generation = self.search_generation;
        if self.failed.get(&key) == Some(&generation) {
            return false;
        }

        let mut out = [(Piece::T, state); 7];
        let n = ctx.sequences.next(state, &mut out);

        if hold != NO_HOLD {
            let hold_piece = Piece::from_index(hold as usize);
            if n == 0 {
                if self.try_piece(ctx, pieces, placed, filled, hold_piece, state, NO_HOLD) {
                    return true;
                }
            } else {
                for &(current, next) in &out[..n] {
                    // Swap: place the held piece, the current piece goes to hold.
                    if self.try_piece(ctx, pieces, placed, filled, hold_piece, next, current as u8) {
                        return true;
                    }
                }
            }
        }
        for &(current, next) in &out[..n] {
            if self.try_piece(ctx, pieces, placed, filled, current, next, hold) {
                return true;
            }
        }

        self.failed.insert(key, generation);
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn try_piece(
        &mut self,
        ctx: &BuildContext,
        pieces: &[&PackPiece],
        placed: u32,
        filled: Grid,
        piece: Piece,
        next: SeqState,
        next_hold: u8,
    ) -> bool {
        let mut candidates = self.placeable_mask(ctx, pieces, placed, filled, piece);
        while candidates != 0 {
            let index = candidates.trailing_zeros();
            candidates &= candidates - 1;
            let p = pieces[index as usize];
            if !self.completable(ctx, pieces, placed | 1 << index, filled | p.mask) {
                continue;
            }
            self.path.push(index as u8);
            if self.dfs(ctx, pieces, placed | 1 << index, filled | p.mask, next, next_hold) {
                return true;
            }
            self.path.pop();
        }
        false
    }

    fn completable(&mut self, ctx: &BuildContext, pieces: &[&PackPiece], placed: u32, filled: Grid) -> bool {
        let all = if pieces.len() == 32 { u32::MAX } else { (1u32 << pieces.len()) - 1 };
        if placed == all {
            return true;
        }
        if let Some(known) = self.completable.get(placed as u64) {
            return known != 0;
        }
        let mut types = 0u8;
        for (i, p) in pieces.iter().enumerate() {
            if placed & (1 << i) == 0 {
                types |= 1 << p.piece.index();
            }
        }
        let mut result = false;
        'outer: while types != 0 {
            let piece = Piece::from_index(types.trailing_zeros() as usize);
            types &= types - 1;
            let mut candidates = self.placeable_mask(ctx, pieces, placed, filled, piece);
            while candidates != 0 {
                let i = candidates.trailing_zeros();
                candidates &= candidates - 1;
                if self.completable(ctx, pieces, placed | 1 << i, filled | pieces[i as usize].mask) {
                    result = true;
                    break 'outer;
                }
            }
        }
        self.completable.set(placed as u64, result as u32);
        result
    }

    /// Pieces of type `piece` (not yet placed) that can lock right now.
    fn placeable_mask(&mut self, ctx: &BuildContext, pieces: &[&PackPiece], placed: u32, filled: Grid, piece: Piece) -> u32 {
        let key = (placed as u64) << 3 | piece.index() as u64;
        if let Some(mask) = self.placeable.get(key) {
            return mask;
        }

        let height = ctx.field.height;
        let mut wanted = 0u32;
        for (i, p) in pieces.iter().enumerate() {
            if p.piece == piece && placed & (1 << i) == 0 {
                wanted |= 1 << i;
            }
        }

        let mut mask = 0u32;
        if wanted != 0 {
            let (cleared, cols) = match self.last_field {
                Some((grid, cleared, cols)) if grid == filled => (cleared, cols),
                _ => {
                    let cleared = if ctx.line_clear { full_rows(filled, height) } else { 0 };
                    let cols = Columns::from_grid(filled, height, cleared);
                    self.last_field = Some((filled, cleared, cols));
                    (cleared, cols)
                }
            };
            let mut map: Option<ReachMap> = None;
            let mut bits = wanted;
            while bits != 0 {
                let i = bits.trailing_zeros();
                bits &= bits - 1;
                let p = pieces[i as usize];
                if p.need & !cleared != 0 {
                    continue;
                }
                let placement = current_placement(p, cleared);
                if !Movement::on_ground(&cols, &placement) {
                    continue;
                }
                if map.is_none() && !Movement::harddrop_reachable(&cols, &placement) && !ctx.movement.hard_only(piece) {
                    map = Some(self.reach.get(ctx.movement, &cols, piece, height));
                }
                let reachable = ctx.movement.reachable(&cols, &placement, height, &mut map);
                if reachable {
                    mask |= 1 << i;
                }
                if map.is_some() && !self.mirror_differs
                    && let Some(image) = ctx.movement.mirror_for(piece)
                {
                    let mut image_map = Some(self.mirror.get_or_insert_default().reach.get(image, &cols, piece, height));
                    self.mirror_differs = image.reachable(&cols, &placement, height, &mut image_map) != reachable;
                }
            }
        }
        self.placeable.set(key, mask);
        mask
    }
}

/// Is there a piece with nothing to rest on when its turn comes, whatever the order? Most sets that
/// cannot be stacked have one, and it takes a few bit operations to see.
///
/// A piece split by rows that must be cleared first comes after every piece in those rows. The
/// pieces that come after a piece cannot hold it up, and a row they (or the piece itself) have cells
/// in is still there when it is placed. Below the other rows the search goes on, as they may be gone.
fn some_piece_floats(field: &FieldDef, pieces: &[&PackPiece]) -> bool {
    if pieces.iter().all(|p| p.need == 0) {
        return false;
    }
    let all = pieces.iter().fold(field.grid, |g, p| g | p.mask);
    pieces.iter().any(|p| {
        // Rows with cells of the piece or of pieces after it, and those pieces' cells.
        let mut rows = p.using;
        let mut later = p.mask;
        loop {
            let before = rows;
            for q in pieces.iter().filter(|q| q.need & before != 0) {
                rows |= q.using;
                later |= q.mask;
            }
            if rows == before {
                break;
            }
        }
        let may_go = (0..field.height).filter(|&y| rows & 1 << y == 0).fold(0, |m, y| m | ROW << (y * WIDTH));
        let holds = all & !later;
        let mut cells = p.mask;
        while cells != 0 {
            if cells & ROW != 0 || (cells >> WIDTH) & holds != 0 {
                return false;
            }
            cells = (cells >> WIDTH) & may_go;
        }
        true
    })
}

/// Where the piece is in the visible field once `cleared` rows are gone.
#[inline]
pub fn current_placement(p: &PackPiece, cleared: u16) -> Placement {
    let below = cleared & ((1u16 << p.axis_row) - 1);
    Placement { piece: p.piece, rotation: p.rotation, x: p.x, y: p.axis_row as i8 - below.count_ones() as i8 }
}

/// Convert a build order into the operations solution-finder prints
/// (coordinates relative to the field at the moment each piece is placed).
pub fn operations(field: &FieldDef, pieces: &[&PackPiece], order: &[u8]) -> Vec<Placement> {
    let mut filled = field.grid;
    order
        .iter()
        .map(|&i| {
            let p = pieces[i as usize];
            let placement = current_placement(p, full_rows(filled, field.height));
            filled |= p.mask;
            placement
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::Packer;
    use crate::pattern::{ALL_PIECES, CounterFilter, Element, Pattern, PieceCounter};
    use crate::reach::DropType;

    /// The quick test never rejects a set that can be stacked, and rejects most of the others.
    #[test]
    fn floating_sets_cannot_be_stacked() {
        let movement = Movement::new(crate::kicks::RotationSystem::srs(), DropType::Softdrop).unwrap();
        for rows in [["____XXXXXX"; 4], ["_____XXXXX"; 4], ["X______XXX", "X_____XXXX", "______XXXX", "___XXXXXXX"]] {
            let field = FieldDef::parse_text(&format!("4\n{}", rows.join("\n")), None).unwrap();
            let n = field.empty_cells() as usize / 4;
            let packer = Packer::new(&field);
            let any = Pattern { source: String::new(), elements: vec![Element { set: ALL_PIECES, count: 1 }; n] };
            let sequences = Sequences::new(vec![any], n);
            let ctx = BuildContext { field: &field, movement: &movement, sequences: &sequences, use_hold: false, line_clear: true };
            let all = Piece::ALL.iter().fold(PieceCounter::EMPTY, |c, &p| (0..n).fold(c, |c, _| c.add(p)));
            let counters = CounterFilter::new(vec![all]);
            let mut builder = Builder::new();
            let (mut floating, mut failed) = (0, 0);
            for task in &packer.split(&counters, 1) {
                packer.search(task, &counters, &mut |chosen| {
                    let set: Vec<&PackPiece> = chosen.iter().map(|&i| &packer.pieces[i as usize]).collect();
                    // Counting orders does not use the quick test.
                    let stackable = builder.count_orders(&ctx, &set) > 0;
                    let floats = some_piece_floats(&field, &set);
                    assert!(!(stackable && floats), "{set:?}");
                    assert_eq!(builder.find_order(&ctx, &set).is_some(), stackable);
                    failed += u32::from(!stackable);
                    floating += u32::from(floats);
                });
            }
            assert!(floating * 3 > failed && failed > 0, "{floating} of {failed}");
        }
    }
}
