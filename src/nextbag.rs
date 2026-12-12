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
//! the T's own 4.

use crate::field::Columns;
use crate::piece::{Piece, Placement};
use crate::reach::{Movement, TSpin};
use rustc_hash::FxHashMap;

/// Orders of one bag: 7!.
pub const ORDERS: usize = 5040;
/// `u64` words of a bitset over [`ORDERS`].
pub const WORDS: usize = ORDERS.div_ceil(64);
/// No piece in hold.
pub const NO_HOLD: u8 = 7;
/// Undrawn pieces up to which an answer fits in a `u128` (5! = 120 orders).
const SMALL: usize = 5;
/// Memo size up to which states with one piece left are kept too; beyond it they are redone
/// (they would be most of a large table, and are cheap from the caches).
const LEAF_MEMO: usize = 6_000_000;
/// Entries after which the T-spin and children caches start over (they only save time; the
/// children lists dominate memory: about 40 bytes per field).
const SPIN_CAP: usize = 8_000_000;
const KIDS_CAP: usize = 2_000_000;
/// Entries of the small-state memo (80 bytes each) after which it starts over, so that one
/// search stays within a few GB; a search that needs more only gets slower.
const SMALL_CAP: usize = 32_000_000;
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
///
/// Candidates are found from the shape alone (the T rests, clears exactly `lines` rows, three
/// corners filled); the reach map of the T is only worked out when one is left.
pub fn tspin_now(movement: &Movement, cols: &Columns, goal: &Goal) -> bool {
    let corner = |t: &Placement, dx: i32, dy: i32| cols.is_filled(t.x as i32 + dx, t.y as i32 + dy);
    let candidates: Vec<Placement> = Movement::resting_raw(cols, Piece::T)
        .into_iter()
        .filter(|t| {
            [(-1, 1), (1, 1), (1, -1), (-1, -1)]
                .iter()
                .filter(|&&(dx, dy)| corner(t, dx, dy))
                .count()
                >= 3
        })
        .filter(|t| {
            let mut after = *cols;
            after.put(t);
            after.full_rows().count_ones() == goal.lines
        })
        .collect();
    if candidates.is_empty() {
        return false;
    }
    let top = cols.height();
    let mut map = Some(movement.reach_map(cols, Piece::T, top));
    let reach = map.unwrap();
    for t in candidates {
        if reach.pos[t.rotation.index()][t.x as usize] >> t.y & 1 == 0 {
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
    let mut out: Vec<(i32, Columns)> = Vec::new();
    for p in movement.locked_raw(cols, piece, top) {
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
        let hs: [i32; 10] = std::array::from_fn(|x| 32 - after.0[x].leading_zeros() as i32);
        let holes: i32 = (0..10)
            .map(|x| hs[x] - after.0[x].count_ones() as i32)
            .sum();
        let bump: i32 = (0..9).map(|x| (hs[x] - hs[x + 1]).abs()).sum();
        out.push((8 * holes + bump + 2 * hs.iter().max().unwrap(), after));
    }
    // Equal fields have equal scores, so they end up next to each other.
    out.sort_unstable_by_key(|e| (e.0, e.1 .0));
    out.dedup();
    out.into_iter().map(|(_, c)| c).collect()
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
    small: FxHashMap<(Columns, u8, u8), (u128, u128)>,
}

impl Search<'_> {
    fn spin(&mut self, cols: &Columns) -> bool {
        if let Some(&b) = self.spin.get(cols) {
            return b;
        }
        let b = tspin_now(self.movement, cols, &self.goal);
        if self.spin.len() >= SPIN_CAP {
            self.spin.clear();
        }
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
        if self.kids.len() >= KIDS_CAP {
            self.kids.clear();
        }
        self.kids.insert((*cols, piece), v.clone());
        v
    }

    /// [`Search::solve`] for at most [`SMALL`] undrawn pieces: the answer fits in a `u128`, so
    /// nothing is allocated.
    fn solve_small(&mut self, cols: &Columns, hold: u8, undrawn: u8, demand: u128) -> u128 {
        let n = undrawn.count_ones() as usize;
        if !feasible(cols, hold, undrawn, self.goal.lines) {
            return 0;
        }
        let key = (*cols, hold, undrawn);
        let (done, mut out) = self.small.get(&key).copied().unwrap_or((0, 0));
        let need = demand & !done;
        if need == 0 {
            return out;
        }
        if n == 0 {
            if hold == 0 && self.spin(cols) {
                out = 1;
            }
        } else {
            let sub = FACT[n - 1];
            let mask = (1u128 << sub) - 1;
            let mut j = 0;
            for c in 0..7u8 {
                if undrawn & (1 << c) == 0 {
                    continue;
                }
                let at = j * sub;
                j += 1;
                let rest = undrawn & !(1 << c);
                // Orders starting with `c` still open.
                let open = |out: u128| (need & !out) >> at & mask;
                let mut d = open(out);
                if d == 0 {
                    continue;
                }
                let take =
                    |s: &mut Self, out: &mut u128, d: &mut u128, a: &Columns, h: u8| -> bool {
                        let r = s.solve_small(a, h, rest, *d) & *d;
                        *out |= r << at;
                        *d = open(*out);
                        *d == 0
                    };
                if c == 0 {
                    if self.spin(cols) {
                        out |= d << at;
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
                if hold == NO_HOLD {
                    take(self, &mut out, &mut d, cols, c);
                } else if hold == 0 {
                    if self.spin(cols) {
                        out |= d << at;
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
        if n >= 2 || self.small.len() < LEAF_MEMO {
            if self.small.len() >= SMALL_CAP {
                self.small.clear();
            }
            self.small.insert(key, (done | need, out));
        }
        out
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
                    let r: Vec<u64> = if (rest.count_ones() as usize) <= SMALL {
                        let q = d[0] as u128 | (d.get(1).copied().unwrap_or(0) as u128) << 64;
                        let r = s.solve_small(a, h, rest, q);
                        vec![
                            r as u64 & d[0],
                            (r >> 64) as u64 & d.get(1).copied().unwrap_or(0),
                        ][..d.len()]
                            .to_vec()
                    } else {
                        let r = s.solve(a, h, rest, d);
                        r.iter().zip(d.iter()).map(|(x, y)| x & y).collect()
                    };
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
        small: FxHashMap::default(),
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

    /// The shape-first T-spin check agrees with trying every reachable locking T.
    #[test]
    fn tspin_now_matches_full_search() {
        let reference = |m: &Movement, cols: &Columns, goal: &Goal| {
            let top = cols.height();
            let mut map = None;
            m.locked_placements(cols, Piece::T, top).iter().any(|t| {
                let mut after = *cols;
                after.put(t);
                if after.full_rows().count_ones() != goal.lines {
                    return false;
                }
                match m.tspin(cols, t, top, &mut map) {
                    TSpin::Regular => true,
                    TSpin::Mini => goal.mini,
                    _ => false,
                }
            })
        };
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for system in [RotationSystem::srs(), RotationSystem::tetrio_srs()] {
            let m = Movement::new(system, DropType::Softdrop).unwrap();
            let mut hits = 0;
            for _ in 0..4000 {
                // Four dense rows with a few random gaps, over a ragged top.
                let mut cols = Columns::default();
                for x in 0..10 {
                    let dense = (next() as u32 | next() as u32) & 0b1111;
                    let top = (next() as u32 & next() as u32) & 0b110000;
                    cols.0[x] = dense | top;
                }
                for (lines, mini) in [(1, false), (2, false), (2, true), (3, false)] {
                    let goal = Goal {
                        lines,
                        mini,
                        height: 6,
                        clears_before: true,
                    };
                    let got = tspin_now(&m, &cols, &goal);
                    assert_eq!(got, reference(&m, &cols, &goal), "{cols:?} {goal:?}");
                    hits += got as u32;
                }
            }
            assert!(hits > 30, "too few T-spins in the sample: {hits}");
        }
    }
}
