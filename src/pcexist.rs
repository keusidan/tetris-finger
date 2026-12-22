//! Does a perfect clear exist, whatever the piece order, for many piece supplies on one field?
//!
//! The supplies (leftover pieces plus some different pieces of the next bag) of one field mostly
//! ask about the same covers, so they are searched together: a node of the cover search is
//! followed while some open supply allows its pieces, and a cover that can be stacked settles
//! every supply that allows it. The supplies are bits of a set, so one step tests all of them.

use crate::buildup::{BuildContext, Builder};
use crate::field::{FieldDef, Grid};
use crate::pack::{PackPiece, Packer, fits, parity_feasible_within};
use crate::pattern::{ALL_PIECES, Element, Pattern, PieceCounter, Sequences};
use crate::piece::Piece;
use crate::reach::Movement;

/// Does a perfect clear exist?
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exists {
    pub field: bool,
    /// On the field's mirror image with mirrored pieces. Only judged when the movement was made
    /// [`Movement::with_mirror_check`]; otherwise the same as `field`.
    pub mirror: bool,
}

impl Exists {
    const BOTH: Exists = Exists { field: true, mirror: true };
}

/// Supplies searched together (one bit each); more are split into several searches.
const LANES: usize = 192;
const WORDS: usize = LANES / 64;

/// A set of supplies.
#[derive(Clone, Copy, Default)]
struct Set([u64; WORDS]);

impl Set {
    #[inline]
    fn with(self, other: Set, f: impl Fn(u64, u64) -> u64) -> Set {
        Set(std::array::from_fn(|w| f(self.0[w], other.0[w])))
    }
    #[inline]
    fn and(self, other: Set) -> Set {
        self.with(other, |a, b| a & b)
    }
    #[inline]
    fn or(self, other: Set) -> Set {
        self.with(other, |a, b| a | b)
    }
    #[inline]
    fn xor(self, other: Set) -> Set {
        self.with(other, |a, b| a ^ b)
    }
    #[inline]
    fn without(self, other: Set) -> Set {
        self.with(other, |a, b| a & !b)
    }
    #[inline]
    fn any(self) -> bool {
        self.0.iter().any(|&w| w != 0)
    }
    fn insert(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }
    fn remove(&mut self, i: usize) {
        self.0[i / 64] &= !(1 << (i % 64));
    }
    fn contains(self, i: usize) -> bool {
        self.0[i / 64] >> (i % 64) & 1 != 0
    }
}

/// The supplies against the pieces chosen so far.
#[derive(Clone, Copy)]
struct Fit {
    /// Supplies that allow them.
    ok: Set,
    /// Pieces each supply has taken from the next bag (bit `i` of the count in `taken[i]`).
    taken: [Set; 3],
    chosen: PieceCounter,
}

struct Search<'a> {
    ctx: BuildContext<'a>,
    packer: &'a Packer,
    builder: &'a mut Builder,
    /// Pieces a supply takes from the next bag at most (all different).
    next_bag: u32,
    /// `[piece][n]`: supplies with exactly `n` of the piece left over.
    left: [Vec<Set>; 7],
    /// Most of each piece that some supply has.
    max: [u8; 7],
    open: Set,
    out: &'a mut [Exists],
}

impl Search<'_> {
    /// One more `piece`: a supply that has used up its leftover ones takes it from the next bag,
    /// where there is one of each.
    #[inline]
    fn add(&self, f: &Fit, piece: Piece) -> Fit {
        let left = &self.left[piece.index()];
        let n = f.chosen.get(piece) as usize;
        let at = |n: usize| left.get(n).copied().unwrap_or_default();
        let from_bag = at(n);
        let twice = if n > 0 { at(n - 1) } else { Set::default() };
        let carry = f.taken[0].and(from_bag);
        let taken = [f.taken[0].xor(from_bag), f.taken[1].xor(carry), f.taken[2].or(f.taken[1].and(carry))];
        // A count only reaches `next_bag + 1` with its last step, so equality finds every excess
        // (a full bag of 7 is never exceeded: all its pieces are different).
        let over = if self.next_bag >= 7 {
            Set::default()
        } else {
            (0..3).fold(from_bag, |s, b| if (self.next_bag + 1) >> b & 1 != 0 { s.and(taken[b]) } else { s.without(taken[b]) })
        };
        Fit { ok: f.ok.without(twice).without(over), taken, chosen: f.chosen.add(piece) }
    }

    fn run(&mut self, filled: Grid, f: &Fit, chosen: &mut Vec<u32>, separated: &mut Vec<(u16, u16)>) {
        let empty = self.packer.area & !filled;
        if empty == 0 {
            return self.settle(f, chosen);
        }
        if !parity_feasible_within(empty, f.chosen, &self.max) {
            return;
        }
        let next: [Fit; 7] = std::array::from_fn(|t| self.add(f, Piece::from_index(t)));
        let types = (0..7).filter(|&t| next[t].ok.and(self.open).any()).fold(0u8, |m, t| m | 1 << t);
        let packer = self.packer;
        let Some(cell) = packer.fewest_fits(filled, types) else {
            return;
        };
        for &index in &packer.by_cell[cell] {
            let p = &packer.pieces[index as usize];
            // The supplies that allow this type may have been settled since `types` was made.
            let after = &next[p.piece.index()];
            if !fits(p, filled, types) || !after.ok.and(self.open).any() {
                continue;
            }
            if p.need != 0 {
                separated.push((p.need, p.using));
            }
            if p.need == 0 || packer.rows_clearable(separated) {
                chosen.push(index);
                self.run(filled | p.mask, after, chosen, separated);
                chosen.pop();
            }
            if p.need != 0 {
                separated.pop();
            }
        }
    }

    /// A cover was found: when it can be stacked, it answers every open supply that allows it.
    fn settle(&mut self, f: &Fit, chosen: &[u32]) {
        let pieces: Vec<&PackPiece> = chosen.iter().map(|&i| &self.packer.pieces[i as usize]).collect();
        let (field, mirror) = self.builder.find_order_mirrored(&self.ctx, &pieces);
        let found = Exists { field: field.is_some(), mirror: mirror.is_some() };
        if found == Exists::default() {
            return;
        }
        let allowed = f.ok.and(self.open);
        for (i, out) in self.out.iter_mut().enumerate().filter(|&(i, _)| allowed.contains(i)) {
            out.field |= found.field;
            out.mirror |= found.mirror;
            if *out == Exists::BOTH {
                self.open.remove(i);
            }
        }
    }
}

/// For each supply, does a perfect clear of `field` exist in some piece order? A supply is its
/// `leftovers` plus up to `next_bag` pieces of one more bag, all different; not every piece has to
/// be used. `builder` only carries caches over (one per thread).
pub fn exists(builder: &mut Builder, movement: &Movement, field: &FieldDef, leftovers: &[PieceCounter], next_bag: u32) -> Vec<Exists> {
    let mut out = vec![Exists::default(); leftovers.len()];
    let packer = Packer::new(field);
    let empty = (packer.area & !field.grid).count_ones();
    if !empty.is_multiple_of(4) {
        return out;
    }
    let count = empty as usize / 4;
    // Any order: one element that takes every piece per piece placed.
    let any = Pattern { source: String::new(), elements: vec![Element { set: ALL_PIECES, count: 1 }; count] };
    let sequences = Sequences::new(vec![any], count);
    for (leftovers, out) in leftovers.chunks(LANES).zip(out.chunks_mut(LANES)) {
        let mut open = Set::default();
        let mut left: [Vec<Set>; 7] = std::array::from_fn(|_| Vec::new());
        let mut max = [0u8; 7];
        for (i, supply) in leftovers.iter().enumerate() {
            if supply.total() + next_bag.min(7) >= count as u32 {
                open.insert(i);
            }
            for piece in Piece::ALL {
                let n = supply.get(piece);
                let sets = &mut left[piece.index()];
                if sets.len() <= n as usize {
                    sets.resize(n as usize + 1, Set::default());
                }
                sets[n as usize].insert(i);
                max[piece.index()] = max[piece.index()].max(n + (next_bag > 0) as u8);
            }
        }
        if !open.any() {
            continue;
        }
        let ctx = BuildContext { field, movement, sequences: &sequences, use_hold: false, line_clear: true };
        let root = Fit { ok: open, taken: [Set::default(); 3], chosen: PieceCounter::EMPTY };
        let mut search = Search { ctx, packer: &packer, builder: &mut *builder, next_bag, left, max, open, out };
        search.run(field.grid, &root, &mut Vec::new(), &mut Vec::new());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kicks::RotationSystem;
    use crate::pattern::CounterFilter;
    use crate::reach::DropType;

    fn counter(s: &str) -> PieceCounter {
        s.chars().fold(PieceCounter::EMPTY, |c, p| c.add(Piece::from_char(p).unwrap()))
    }

    /// One supply on its own: every cover its pieces allow, checked one by one.
    fn alone(movement: &Movement, field: &FieldDef, supply: PieceCounter, next_bag: u32) -> bool {
        let counters = (0u32..128).filter(|m| m.count_ones() == next_bag);
        let filter = CounterFilter::new(counters.map(|m| Piece::ALL.iter().enumerate().filter(|(i, _)| m >> i & 1 != 0).fold(supply, |c, (_, &p)| c.add(p))).collect());
        let packer = Packer::new(field);
        let sequences = Sequences::new(Vec::new(), 0);
        let ctx = BuildContext { field, movement, sequences: &sequences, use_hold: false, line_clear: true };
        let mut builder = Builder::new();
        let mut found = false;
        for task in packer.split(&filter, 1) {
            packer.search(&task, &filter, &mut |chosen| {
                let pieces: Vec<&PackPiece> = chosen.iter().map(|&i| &packer.pieces[i as usize]).collect();
                found |= crate::setup::stack_order(&mut builder, &ctx, &pieces).is_some();
            });
        }
        found
    }

    /// Searching all supplies at once gives each the answer it gets alone, on the field and on its
    /// mirror image, for every size of the next bag.
    #[test]
    fn together_as_alone() {
        let plain = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let checked = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap().with_mirror_check();
        let mut builder = Builder::new();
        // Every multiset of up to 4 leftover pieces of 6 types: more than one search takes.
        let mut supplies = vec![String::new()];
        let mut from = 0;
        for _ in 0..4 {
            let end = supplies.len();
            for i in from..end {
                for p in "IJOSTZ".chars().filter(|&p| supplies[i].chars().last().is_none_or(|q| q <= p)).collect::<Vec<_>>() {
                    supplies.push(format!("{}{p}", supplies[i]));
                }
            }
            from = end;
        }
        supplies.extend(["LL", "LZ", "JLZ", "LLJJ", "IILZ"].map(str::to_owned));
        let mut kinds = [0; 2];
        for (rows, bags) in [
            (["XXX____XXX", "XX_____XXX", "XXX___XXXX"], &[0, 1, 2, 7][..]),
            (["__XXXXXX__", "X_XXXXXX__", "X__XXXX___"], &[0, 2]),
            (["XX______XX", "XXX_____XX", "XXXX_____X"], &[1, 3, 4]),
        ] {
            let field = FieldDef::from_rows(&rows, 3).unwrap();
            let flipped = rows.map(|r| r.chars().rev().collect::<String>());
            let image = FieldDef::from_rows(&[&flipped[0], &flipped[1], &flipped[2]], 3).unwrap();
            for &next_bag in bags {
                let left: Vec<PieceCounter> = supplies.iter().map(|s| counter(s)).collect();
                let once = exists(&mut builder, &checked, &field, &left, next_bag);
                let unchecked = exists(&mut builder, &plain, &field, &left, next_bag);
                for (i, s) in supplies.iter().enumerate() {
                    let mirrored: String = s.chars().map(|c| Piece::from_char(c).unwrap().mirrored().name()).collect();
                    assert_eq!(once[i].field, alone(&plain, &field, left[i], next_bag), "{rows:?} {s} +{next_bag}");
                    assert_eq!(once[i].mirror, alone(&plain, &image, counter(&mirrored), next_bag), "mirror of {rows:?} {s} +{next_bag}");
                    assert_eq!(unchecked[i], Exists { field: once[i].field, mirror: once[i].field });
                    kinds[once[i].field as usize] += 1;
                }
            }
        }
        assert!(supplies.len() > LANES && kinds.iter().all(|&n| n > 100), "{} supplies, answers {kinds:?}", supplies.len());
    }
}
