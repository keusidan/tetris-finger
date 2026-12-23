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
/// Undrawn pieces up to which an answer fits in a `u32` (4! = 24 orders). Most states are of this
/// kind, so they have a table of their own with smaller entries.
const TINY: usize = 4;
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

/// Cells the pieces that are left can fill.
fn cells_left(hold: u8, undrawn: u8) -> u32 {
    4 * ((undrawn & !1).count_ones() + (hold != NO_HOLD && hold != 0) as u32) + 4
}

/// Can two adjacent rows still be cleared by `lines` rows of a T-spin? (sound bound, see above)
pub fn feasible(cols: &Columns, hold: u8, undrawn: u8, lines: u32) -> bool {
    let lines = lines.max(1);
    let cells = cells_left(hold, undrawn);
    if 10 * lines <= cells {
        return true;
    }
    // Filled cells of rows 0-7, 8-15, .. in the bytes of one word each.
    let mut counts = [0u64; 5];
    let top = cols.height() as u32;
    for (i, count) in counts.iter_mut().enumerate().take(top.div_ceil(8) as usize) {
        *count = cols.0.iter().map(|&c| BYTES[(c >> (8 * i)) as usize & 255]).sum();
    }
    let filled = |y: u32| (counts[y as usize / 8] >> (y % 8 * 8)) as u32 & 255;
    (0..top.max(1)).any(|y| 10 * lines <= cells + (y..y + lines).map(filled).sum::<u32>())
}

/// Each bit of a byte in a byte of its own.
static BYTES: [u64; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut b = 0;
        while b < 8 {
            table[i] |= ((i >> b & 1) as u64) << (8 * b);
            b += 1;
        }
        i += 1;
    }
    table
};

/// Fields after placing a non-T piece, flat fields first.
fn children<K: Key>(movement: &Movement, cols: &Columns, piece: Piece, goal: &Goal) -> std::rc::Rc<[K]> {
    let top = cols.height();
    let mut out: Vec<(i32, K)> = Vec::new();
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
        out.push((8 * holes + bump + 2 * hs.iter().max().unwrap(), K::new(&after)));
    }
    // Equal fields have equal scores, so they end up next to each other.
    out.sort_unstable();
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

/// A field as a table key, with the held piece and the undrawn pieces added to it.
trait Key: Copy + Ord + std::hash::Hash {
    fn new(cols: &Columns) -> Self;
    fn columns(&self) -> Columns;
    fn with(self, hold: u8, undrawn: u8) -> Self;
}

/// Rows a [`Low`] key has room for.
const LOW_ROWS: usize = 11;

/// A field of at most [`LOW_ROWS`] rows: five columns in each word.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Low([u64; 2]);

impl Key for Low {
    fn new(cols: &Columns) -> Low {
        Low([0, 5].map(|from| (0..5).fold(0, |m, x| m | (cols.0[from + x] as u64) << (LOW_ROWS * x))))
    }
    fn columns(&self) -> Columns {
        Columns(std::array::from_fn(|x| (self.0[x / 5] >> (LOW_ROWS * (x % 5))) as u32 & ((1 << LOW_ROWS) - 1)))
    }
    fn with(self, hold: u8, undrawn: u8) -> Low {
        Low([self.0[0] | (hold as u64) << (5 * LOW_ROWS), self.0[1] | (undrawn as u64) << (5 * LOW_ROWS)])
    }
}

/// Fields have at most 24 rows, so the top bits of the columns are free.
impl Key for Columns {
    fn new(cols: &Columns) -> Columns {
        *cols
    }
    fn columns(&self) -> Columns {
        *self
    }
    fn with(mut self, hold: u8, undrawn: u8) -> Columns {
        self.0[0] |= (hold as u32) << 24;
        self.0[1] |= (undrawn as u32) << 24;
        self
    }
}

/// Entries after which each table starts over. They only save time, so the answers do not depend
/// on them.
#[derive(Clone, Copy, Debug)]
struct Limits {
    tiny: usize,
    small: usize,
    spin: usize,
    /// Fields in all children lists together, and lists.
    kids: usize,
}

impl Limits {
    /// Limits for tables of `bytes` in total.
    fn new<K: Key>(bytes: u64) -> Limits {
        // Tables double their size: the largest one whose old and new copy fit in the share.
        let entries = |share: f64, entry: usize| -> usize {
            let slots = (bytes as f64 * share / 1.5 / (entry + 1) as f64) as usize;
            let slots = if slots.is_power_of_two() { slots } else { slots.next_power_of_two() / 2 };
            slots.max(1 << 12) / 8 * 7
        };
        let key = size_of::<K>();
        Limits {
            tiny: entries(0.4, key + size_of::<(u32, u32)>()),
            small: entries(0.05, key + size_of::<(u128, u128)>()),
            spin: entries(0.15, key + 1),
            kids: (bytes as f64 * 0.4 / (key + 4) as f64) as usize,
        }
    }
}

struct Search<'a, K: Key> {
    movement: &'a Movement,
    goal: Goal,
    limits: Limits,
    memo: FxHashMap<K, (Vec<u64>, Vec<u64>)>,
    spin: FxHashMap<K, bool>,
    kids: FxHashMap<K, std::rc::Rc<[K]>>,
    kids_fields: usize,
    small: FxHashMap<K, (u128, u128)>,
    tiny: FxHashMap<K, (u32, u32)>,
}

impl<K: Key> Search<'_, K> {
    fn spin(&mut self, field: K, cols: &Columns) -> bool {
        if let Some(&b) = self.spin.get(&field) {
            return b;
        }
        let b = tspin_now(self.movement, cols, &self.goal);
        if self.spin.len() >= self.limits.spin {
            self.spin.clear();
        }
        self.spin.insert(field, b);
        b
    }

    fn kids(&mut self, field: K, cols: &Columns, piece: u8) -> std::rc::Rc<[K]> {
        let key = field.with(piece, 0);
        if let Some(v) = self.kids.get(&key) {
            return v.clone();
        }
        let v = children(self.movement, cols, Piece::from_index(piece as usize), &self.goal);
        // A list and its place in the table cost about as much as four fields.
        self.kids_fields += v.len() + 4;
        if self.kids_fields >= self.limits.kids {
            self.kids.clear();
            self.kids_fields = v.len() + 4;
        }
        self.kids.insert(key, v.clone());
        v
    }

    fn known(&self, key: &K, n: usize) -> (u128, u128) {
        if n <= TINY {
            self.tiny.get(key).map_or((0, 0), |&(a, b)| (a as u128, b as u128))
        } else {
            self.small.get(key).copied().unwrap_or((0, 0))
        }
    }

    fn keep(&mut self, key: K, n: usize, done: u128, out: u128) {
        if n > TINY {
            if self.small.len() >= self.limits.small {
                self.small.clear();
            }
            self.small.insert(key, (done, out));
        } else if n >= 2 || self.tiny.len() < LEAF_MEMO.min(self.limits.tiny / 2) {
            if self.tiny.len() >= self.limits.tiny {
                self.tiny.clear();
            }
            self.tiny.insert(key, (done as u32, out as u32));
        }
    }

    /// [`Search::solve`] for at most [`SMALL`] undrawn pieces: the answer fits in a `u128`, so
    /// nothing is allocated.
    fn solve_small(&mut self, field: K, hold: u8, undrawn: u8, demand: u128) -> u128 {
        let n = undrawn.count_ones() as usize;
        // With enough pieces for `lines` empty rows the field does not matter, and most states are
        // known already: unpack the field as late as possible.
        let unpacked = if 10 * self.goal.lines <= cells_left(hold, undrawn) {
            None
        } else {
            let cols = field.columns();
            if !feasible(&cols, hold, undrawn, self.goal.lines) {
                return 0;
            }
            Some(cols)
        };
        let key = field.with(hold, undrawn);
        let (done, mut out) = self.known(&key, n);
        let need = demand & !done;
        if need == 0 {
            return out;
        }
        let cols = &unpacked.unwrap_or_else(|| field.columns());
        if n == 0 {
            if hold == 0 && self.spin(field, cols) {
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
                    |s: &mut Self, out: &mut u128, d: &mut u128, a: K, h: u8| -> bool {
                        let r = s.solve_small(a, h, rest, *d) & *d;
                        *out |= r << at;
                        *d = open(*out);
                        *d == 0
                    };
                if c == 0 {
                    if self.spin(field, cols) {
                        out |= d << at;
                        continue;
                    }
                } else {
                    let mut closed = false;
                    for &a in self.kids(field, cols, c).iter() {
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
                    take(self, &mut out, &mut d, field, c);
                } else if hold == 0 {
                    if self.spin(field, cols) {
                        out |= d << at;
                    }
                } else {
                    for &a in self.kids(field, cols, hold).iter() {
                        if take(self, &mut out, &mut d, a, c) {
                            break;
                        }
                    }
                }
            }
        }
        self.keep(key, n, done | need, out);
        out
    }

    /// Orders of `undrawn` that succeed with `hold` held and nothing current; works out at
    /// least the orders in `demand` (others may be reported too).
    fn solve(&mut self, field: K, hold: u8, undrawn: u8, demand: &[u64]) -> Vec<u64> {
        let n = undrawn.count_ones() as usize;
        let cols = &field.columns();
        let words = FACT[n].div_ceil(64);
        if !feasible(cols, hold, undrawn, self.goal.lines) {
            return vec![0; words];
        }
        let key = field.with(hold, undrawn);
        let (mut done, mut out) = match self.memo.get(&key) {
            Some(e) => e.clone(),
            None => (vec![0u64; words], vec![0u64; words]),
        };
        let need: Vec<u64> = (0..words).map(|i| demand[i] & !done[i]).collect();
        if need.iter().all(|&w| w == 0) {
            return out;
        }
        if n == 0 {
            if hold == 0 && self.spin(field, cols) {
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
                            a: K,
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
                    if self.spin(field, cols) {
                        or_at(&mut out, &d, sub, at);
                        continue;
                    }
                } else {
                    let mut closed = false;
                    for &a in self.kids(field, cols, c).iter() {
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
                    take(self, &mut out, &mut d, field, c);
                } else if hold == 0 {
                    if self.spin(field, cols) {
                        or_at(&mut out, &d, sub, at);
                    }
                } else {
                    for &a in self.kids(field, cols, hold).iter() {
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

/// Bytes one search may use for its tables when `searches` of them run at the same time: a share of
/// the memory that is free now, where the system tells, otherwise of 8 GB.
pub fn table_bytes(searches: usize) -> u64 {
    let free = std::fs::read_to_string("/proc/meminfo").ok().and_then(|text| {
        let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
        line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()
    });
    (free.map_or(8 << 30, |kb| kb * 1024) / 10 * 7 / searches.max(1) as u64).max(1 << 26)
}

/// Bag orders (bitset over [`ORDERS`], see [`order`]) in which the goal is reached from `field`.
pub fn orders(movement: &Movement, field: &Columns, goal: &Goal) -> Vec<u64> {
    orders_within(movement, field, goal, table_bytes(1))
}

/// [`orders`] with tables of at most about `bytes`.
pub fn orders_within(movement: &Movement, field: &Columns, goal: &Goal, bytes: u64) -> Vec<u64> {
    if field.height().max(goal.height) <= LOW_ROWS {
        orders_with::<Low>(movement, field, goal, Limits::new::<Low>(bytes))
    } else {
        orders_with::<Columns>(movement, field, goal, Limits::new::<Columns>(bytes))
    }
}

fn orders_with<K: Key>(movement: &Movement, field: &Columns, goal: &Goal, limits: Limits) -> Vec<u64> {
    let mut search = Search::<K> {
        movement,
        goal: *goal,
        limits,
        memo: FxHashMap::default(),
        spin: FxHashMap::default(),
        kids: FxHashMap::default(),
        kids_fields: 0,
        small: FxHashMap::default(),
        tiny: FxHashMap::default(),
    };
    let mut bits = search.solve(K::new(field), NO_HOLD, 0x7f, &[u64::MAX; WORDS]);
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

    /// The answers do not depend on the table sizes or on how fields are packed.
    #[test]
    fn small_tables_change_nothing() {
        let m = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let goal = Goal { lines: 2, mini: false, height: 3, clears_before: true };
        for f in [rows(&["X_________", "___XXXXXXX", "X_XXXXXXXX"]), rows(&["_________X", "XXXXXXX___", "XXXXXXXX_X"])] {
            let want = orders(&m, &f, &goal);
            assert!(want.iter().any(|&w| w != 0));
            let small = Limits { tiny: 2000, small: 50, spin: 2000, kids: 40000 };
            assert_eq!(orders_with::<Low>(&m, &f, &goal, small), want);
            assert_eq!(orders_with::<Columns>(&m, &f, &goal, Limits::new::<Columns>(1 << 26)), want);
        }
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
