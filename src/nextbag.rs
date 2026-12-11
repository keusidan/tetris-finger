//! The `nextbag` command: in how many orders of one 7-piece bag can a T-spin be made from a
//! given field?
//!
//! The bag is one of the 5040 orders of the seven pieces, known in full; hold is available and
//! starts empty. Success means placing that bag's T as a T-spin that clears exactly `lines` rows
//! (regular, or also mini when allowed), with every other piece kept below `height` rows. Rows may
//! be cleared before the T when `clears_before` is set.
//!
//! States are (field, held piece, pieces not drawn yet). For each state the answer is a bitset
//! over the orders of the undrawn pieces (lexicographic by piece index, T first), so the answer
//! of the start state covers the 5040 bag orders. The CPU search is depth first and memoised;
//! it only works out the orders a parent still needs and tries flat fields first, so a good
//! field is settled after a few placements. A sound bound prunes states that cannot clear the
//! rows any more: two adjacent rows whose empty cells exceed 4 per remaining non-T piece plus
//! the T's own 4. The GPU version (feature `gpu`) expands every state level by level instead.

use crate::field::Columns;
use crate::piece::{Piece, Placement};
use crate::reach::{Movement, TSpin};
use rustc_hash::FxHashMap;

#[cfg(any(feature = "gpu", feature = "gpu-emu"))]
pub mod gpu;

/// Orders of one bag: 7!.
pub const ORDERS: usize = 5040;
/// `u64` words of a bitset over [`ORDERS`].
pub const WORDS: usize = ORDERS.div_ceil(64);
/// No piece in hold.
pub const NO_HOLD: u8 = 7;
const FACT: [usize; 8] = [1, 1, 2, 6, 24, 120, 720, 5040];

/// What counts as success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Goal {
    /// Rows the T-spin must clear (1 = single, 2 = double, 3 = triple).
    pub lines: u32,
    /// Accept T-spin minis too.
    pub mini: bool,
    /// The stack (non-T pieces) must stay below this many rows.
    pub height: usize,
    /// Rows may be cleared before the T.
    pub clears_before: bool,
}

/// The order at `index` (lexicographic by piece index), as pieces.
pub fn order(mut index: usize) -> [Piece; 7] {
    let mut left: Vec<usize> = (0..7).collect();
    let mut out = [Piece::T; 7];
    for (i, n) in (1..=7).rev().enumerate() {
        let f = FACT[n - 1];
        out[i] = Piece::from_index(left.remove(index / f));
        index %= f;
    }
    out
}

/// Does the field allow the T-spin right now?
pub fn tspin_now(movement: &Movement, cols: &Columns, goal: &Goal) -> bool {
    let top = cols.height();
    let mut map = None;
    for t in movement.locked_placements(cols, Piece::T, top) {
        let mut after = *cols;
        after.put(&t);
        if after.full_rows().count_ones() != goal.lines {
            continue;
        }
        match movement.tspin(cols, &t, top, &mut map) {
            TSpin::Regular => return true,
            TSpin::Mini if goal.mini => return true,
            _ => {}
        }
    }
    false
}

/// Can two adjacent rows still be cleared by `lines` rows of a T-spin? (sound bound, see above)
pub fn feasible(cols: &Columns, hold: u8, undrawn: u8, lines: u32) -> bool {
    let rest = (undrawn & !1).count_ones() + (hold != NO_HOLD && hold != 0) as u32;
    let lines = lines.max(1);
    // Enough pieces to fill `lines` empty rows.
    if 10 * lines <= 4 * rest + 4 {
        return true;
    }
    let empty = |y: u32| 10 - cols.0.iter().filter(|&&c| c >> y & 1 != 0).count() as u32;
    let top = cols.height() as u32;
    (0..top.max(1)).any(|y| (y..y + lines).map(empty).sum::<u32>() <= 4 * rest + 4)
}

/// Fields after placing a non-T piece, flat fields first.
fn children(movement: &Movement, cols: &Columns, piece: Piece, goal: &Goal) -> Vec<Columns> {
    let top = cols.height();
    let mut out: Vec<Columns> = Vec::new();
    for p in movement.locked_placements(cols, piece, top) {
        if p.cells().iter().any(|&(_, y)| y as usize >= goal.height) {
            continue;
        }
        let mut after = *cols;
        after.put(&p);
        if after.full_rows() != 0 {
            if !goal.clears_before {
                continue;
            }
            after.clear_lines();
        }
        out.push(after);
    }
    out.sort_unstable_by_key(|c| c.0);
    out.dedup();
    out.sort_by_cached_key(|c| {
        let hs: [i32; 10] = std::array::from_fn(|x| 32 - c.0[x].leading_zeros() as i32);
        let holes: i32 = (0..10).map(|x| hs[x] - c.0[x].count_ones() as i32).sum();
        let bump: i32 = (0..9).map(|x| (hs[x] - hs[x + 1]).abs()).sum();
        8 * holes + bump + 2 * hs.iter().max().unwrap()
    });
    out
}

/// OR the first `n` bits of `src` into `dst` at bit `at`.
fn or_at(dst: &mut [u64], src: &[u64], n: usize, at: usize) {
    for i in 0..n {
        if src[i / 64] >> (i % 64) & 1 != 0 {
            let j = at + i;
            dst[j / 64] |= 1 << (j % 64);
        }
    }
}

struct Search<'a> {
    movement: &'a Movement,
    goal: Goal,
    memo: FxHashMap<(Columns, u8, u8), (Vec<u64>, Vec<u64>)>,
    spin: FxHashMap<Columns, bool>,
    kids: FxHashMap<(Columns, u8), std::rc::Rc<Vec<Columns>>>,
}

impl Search<'_> {
    fn spin(&mut self, cols: &Columns) -> bool {
        if let Some(&b) = self.spin.get(cols) {
            return b;
        }
        let b = tspin_now(self.movement, cols, &self.goal);
        self.spin.insert(*cols, b);
        b
    }

    fn kids(&mut self, cols: &Columns, piece: u8) -> std::rc::Rc<Vec<Columns>> {
        if let Some(v) = self.kids.get(&(*cols, piece)) {
            return v.clone();
        }
        let v = std::rc::Rc::new(children(
            self.movement,
            cols,
            Piece::from_index(piece as usize),
            &self.goal,
        ));
        self.kids.insert((*cols, piece), v.clone());
        v
    }

    /// Orders of `undrawn` that succeed with `hold` held and nothing current; works out at
    /// least the orders in `demand` (others may be reported too).
    fn solve(&mut self, cols: &Columns, hold: u8, undrawn: u8, demand: &[u64]) -> Vec<u64> {
        let n = undrawn.count_ones() as usize;
        let words = FACT[n].div_ceil(64);
        if !feasible(cols, hold, undrawn, self.goal.lines) {
            return vec![0; words];
        }
        let key = (*cols, hold, undrawn);
        let (mut done, mut out) = match self.memo.get(&key) {
            Some(e) => e.clone(),
            None => (vec![0u64; words], vec![0u64; words]),
        };
        let need: Vec<u64> = (0..words).map(|i| demand[i] & !done[i]).collect();
        if need.iter().all(|&w| w == 0) {
            return out;
        }
        if n == 0 {
            if hold == 0 && self.spin(cols) {
                out[0] = 1;
            }
        } else {
            let sub = FACT[n - 1];
            let mut j = 0;
            for c in 0..7u8 {
                if undrawn & (1 << c) == 0 {
                    continue;
                }
                let at = j * sub;
                j += 1;
                let rest = undrawn & !(1 << c);
                // Orders starting with `c` still open.
                let open = |out: &[u64]| -> Vec<u64> {
                    let mut d = vec![0u64; sub.div_ceil(64)];
                    for i in 0..sub {
                        let k = at + i;
                        if (need[k / 64] & !out[k / 64]) >> (k % 64) & 1 != 0 {
                            d[i / 64] |= 1 << (i % 64);
                        }
                    }
                    d
                };
                let mut d = open(&out);
                if d.iter().all(|&w| w == 0) {
                    continue;
                }
                let take = |s: &mut Self,
                            out: &mut Vec<u64>,
                            d: &mut Vec<u64>,
                            a: &Columns,
                            h: u8|
                 -> bool {
                    let r = s.solve(a, h, rest, d);
                    let r: Vec<u64> = r.iter().zip(d.iter()).map(|(x, y)| x & y).collect();
                    or_at(out, &r, sub, at);
                    *d = open(out);
                    d.iter().all(|&w| w == 0)
                };
                // Place the drawn piece (the T only as the T-spin).
                if c == 0 {
                    if self.spin(cols) {
                        or_at(&mut out, &d, sub, at);
                        continue;
                    }
                } else {
                    let mut closed = false;
                    for a in self.kids(cols, c).iter() {
                        if take(self, &mut out, &mut d, a, hold) {
                            closed = true;
                            break;
                        }
                    }
                    if closed {
                        continue;
                    }
                }
                // Hold it (empty hold), or swap and place the held piece.
                if hold == NO_HOLD {
                    take(self, &mut out, &mut d, cols, c);
                } else if hold == 0 {
                    if self.spin(cols) {
                        or_at(&mut out, &d, sub, at);
                    }
                } else {
                    for a in self.kids(cols, hold).iter() {
                        if take(self, &mut out, &mut d, a, c) {
                            break;
                        }
                    }
                }
            }
        }
        for i in 0..words {
            done[i] |= need[i];
        }
        self.memo.insert(key, (done, out.clone()));
        out
    }
}

/// Bag orders (bitset over [`ORDERS`], see [`order`]) in which the goal is reached from `field`.
pub fn orders(movement: &Movement, field: &Columns, goal: &Goal) -> Vec<u64> {
    let mut search = Search {
        movement,
        goal: *goal,
        memo: FxHashMap::default(),
        spin: FxHashMap::default(),
        kids: FxHashMap::default(),
    };
    let mut bits = search.solve(field, NO_HOLD, 0x7f, &[u64::MAX; WORDS]);
    bits[WORDS - 1] &= (1u64 << (ORDERS % 64)) - 1;
    bits
}

/// The field a fumen page leaves: its piece placed and full rows cleared.
pub fn field_after(field: &crate::colorfield::ColorField, piece: Option<Placement>) -> Columns {
    let mut cols = Columns::from_color_field(field, field.height());
    if let Some(p) = piece {
        cols.put(&p);
    }
    cols.clear_lines();
    cols
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kicks::RotationSystem;
    use crate::reach::DropType;

    fn rows(r: &[&str]) -> Columns {
        let mut c = Columns::default();
        for (i, row) in r.iter().rev().enumerate() {
            for (x, ch) in row.chars().enumerate() {
                if ch != '_' {
                    c.0[x] |= 1 << i;
                }
            }
        }
        c
    }

    #[test]
    fn order_indexing() {
        assert_eq!(
            order(0),
            [
                Piece::T,
                Piece::I,
                Piece::L,
                Piece::J,
                Piece::S,
                Piece::Z,
                Piece::O
            ]
        );
        assert_eq!(
            order(ORDERS - 1),
            [
                Piece::O,
                Piece::Z,
                Piece::S,
                Piece::J,
                Piece::L,
                Piece::I,
                Piece::T
            ]
        );
    }

    /// An open TSD slot: every order with the T first or second succeeds (hold the first
    /// piece), whatever else fits below the height limit.
    #[test]
    fn ready_slot() {
        let m = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let goal = Goal {
            lines: 2,
            mini: false,
            height: 3,
            clears_before: false,
        };
        let f = rows(&["X_________", "___XXXXXXX", "X_XXXXXXXX"]);
        assert!(tspin_now(&m, &f, &goal));
        let bits = orders(&m, &f, &goal);
        let has = |k: usize| bits[k / 64] >> (k % 64) & 1 != 0;
        for k in 0..ORDERS {
            let o = order(k);
            if o[0] == Piece::T || o[1] == Piece::T {
                assert!(has(k), "{o:?}");
            }
        }
    }

    /// A field too tall to build anything: nothing succeeds.
    #[test]
    fn no_room() {
        let m = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let goal = Goal {
            lines: 2,
            mini: false,
            height: 3,
            clears_before: false,
        };
        let f = rows(&["XXXXX_XXXX", "XXXX_XXXXX", "XXXXX_XXXX"]);
        let bits = orders(&m, &f, &goal);
        assert_eq!(bits.iter().map(|w| w.count_ones()).sum::<u32>(), 0);
    }
}
