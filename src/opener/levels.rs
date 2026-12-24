//! Every board from which a T-spin double and a perfect clear work with one bag often enough.
//!
//! Backwards from the empty board, one piece a level. A state is a board of `k` rows (the rows
//! still to be cleared, no full one) with the mark whether the double has been made. For every
//! held piece and every set of pieces still to come it carries the *set of their orders* that
//! work, one bit each. Going back over a piece joins these sets, so an order counts once however
//! many ways it has.
//!
//! A state is dropped when the best of its sets is below a share of the orders (`Cuts`). Several
//! weak states together can make a good one, so nothing is proven to be complete: the sets of the
//! boards found are lower bounds, and lower cuts show how many more there are. Exact rates come
//! from [`super::rates`].

use std::time::Instant;

use rayon::prelude::*;

use crate::field::{Grid, WIDTH};
use crate::kicks::{Direction, RotationSystem};
use crate::piece::{Piece, Placement, Rotation, shape};

use super::{AFTER, all_places};

const ROW: u64 = (1 << WIDTH) - 1;
const CELLS: usize = AFTER * WIDTH;
/// In a state: the double is behind it.
const DONE: u64 = 1 << 60;

fn state(grid: u64, rows: usize, done: bool) -> u64 {
    grid | (rows as u64) << CELLS | if done { DONE } else { 0 }
}

fn grid_of(state: u64) -> u64 {
    state & ((1 << CELLS) - 1)
}

fn rows_of(state: u64) -> usize {
    (state >> CELLS & 7) as usize
}

/// Least share of the orders of the pieces to come, for the best held piece and set, that keeps a
/// state with 4, 5 or 6 pieces to come; and least share of the bag for a board in the result.
#[derive(Clone, Copy, Debug)]
pub struct Cuts {
    pub four: f64,
    pub five: f64,
    /// Only with a held piece, where the board itself has seven to come.
    pub six: f64,
    pub result: f64,
}

/// Orders of n pieces, one bit each; the orders with the same first piece lie together.
trait Orders: Copy + Send + Sync + 'static {
    const NONE: Self;
    fn count(self) -> u32;
    fn is_empty(&self) -> bool;
    fn or(self, other: Self) -> Self;
    /// At most 120 bits.
    fn bits(self) -> u128;
    fn put(&mut self, bits: u128, at: usize);
}

macro_rules! orders {
    ($($t:ty),*) => { $(impl Orders for $t {
        const NONE: $t = 0;
        #[inline(always)]
        fn count(self) -> u32 { self.count_ones() }
        #[inline(always)]
        fn is_empty(&self) -> bool { *self == 0 }
        #[inline(always)]
        fn or(self, other: $t) -> $t { self | other }
        #[inline(always)]
        fn bits(self) -> u128 { self as u128 }
        #[inline(always)]
        fn put(&mut self, bits: u128, at: usize) { *self |= (bits << at) as $t }
    })* };
}
orders!(u8, u32, u128);

/// The 720 orders of six pieces.
#[derive(Clone, Copy)]
struct Six([u64; 12]);

impl Orders for Six {
    const NONE: Six = Six([0; 12]);
    fn count(self) -> u32 {
        self.0.iter().map(|w| w.count_ones()).sum()
    }
    #[inline(always)]
    fn is_empty(&self) -> bool {
        self.0.iter().all(|&w| w == 0)
    }
    #[inline(always)]
    fn or(mut self, other: Six) -> Six {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a |= b;
        }
        self
    }
    fn bits(self) -> u128 {
        unreachable!("only for up to five pieces")
    }
    fn put(&mut self, bits: u128, at: usize) {
        let (word, shift) = (at / 64, at % 64);
        for (i, w) in [bits as u64, (bits >> 64) as u64].into_iter().enumerate().filter(|(_, w)| *w != 0) {
            self.0[word + i] |= w << shift;
            if shift > 0 && w >> (64 - shift) != 0 {
                self.0[word + i + 1] |= w >> (64 - shift);
            }
        }
    }
}

struct Level<T> {
    pieces: usize,
    states: Vec<u64>,
    /// Per state one set for each entry (held piece, pieces to come) of the level, without the
    /// empty ones.
    sets: Vec<T>,
    /// Per state where its sets begin, and which entries have one.
    starts: Vec<u32>,
    entries: Vec<Mask>,
    width: usize,
}

/// One bit for each entry of a level; there are up to 175.
type Mask = [u64; 3];

impl Level<u8> {
    /// Nothing left, whatever is held.
    fn cleared() -> Level<u8> {
        let mut level = Level::new(0, 7);
        level.push(state(0, 0, true), &[1; 7]);
        level
    }
}

impl<T> Level<T> {
    fn new(pieces: usize, width: usize) -> Level<T> {
        Level { pieces, states: vec![], sets: vec![], starts: vec![], entries: vec![], width }
    }

    /// The sets of a state that are not empty, with the number of the entry.
    #[inline(always)]
    fn sets_of(&self, state: usize) -> impl Iterator<Item = (usize, &T)> {
        let entries = self.entries[state];
        let bits = (0..3).flat_map(move |word| {
            let mut rest = entries[word];
            std::iter::from_fn(move || {
                let bit = rest.trailing_zeros() as usize;
                (rest != 0).then(|| {
                    rest &= rest - 1;
                    word * 64 + bit
                })
            })
        });
        bits.zip(&self.sets[self.starts[state] as usize..])
    }

    fn push(&mut self, state: u64, sets: &[T])
    where
        T: Orders,
    {
        self.states.push(state);
        self.starts.push(self.sets.len() as u32);
        let mut entries = Mask::default();
        for (i, set) in sets.iter().enumerate().filter(|(_, set)| !set.is_empty()) {
            entries[i / 64] |= 1 << (i % 64);
            self.sets.push(*set);
        }
        self.entries.push(entries);
    }

    /// Adds the states of other parts.
    fn append(&mut self, parts: Vec<Level<T>>) {
        self.states.reserve_exact(parts.iter().map(|p| p.states.len()).sum());
        self.starts.reserve_exact(parts.iter().map(|p| p.starts.len()).sum());
        self.entries.reserve_exact(parts.iter().map(|p| p.entries.len()).sum());
        self.sets.reserve_exact(parts.iter().map(|p| p.sets.len()).sum());
        for part in parts {
            let before = self.sets.len();
            assert!(before + part.sets.len() <= u32::MAX as usize, "too many sets of orders");
            self.states.extend(part.states);
            self.starts.extend(part.starts.iter().map(|s| s + before as u32));
            self.entries.extend(part.entries);
            self.sets.extend(part.sets);
        }
    }
}

struct Place {
    at: Placement,
    /// The same cells with other rotations.
    same: Vec<(usize, i32, i32)>,
    kind: u8,
    cells: u64,
}

/// Rows as 16-bit words with walls and floor filled in. In `sky` a cell is filled when it or
/// anything above it is.
struct Walls {
    rows: [u16; 20],
    sky: [u16; 20],
}

const SIDE: i32 = 3;
const FLOOR: i32 = 4;

impl Walls {
    fn new(grid: u64) -> Walls {
        let mut rows = [!((ROW as u16) << SIDE); 20];
        rows[..FLOOR as usize].fill(!0);
        for y in 0..AFTER {
            rows[FLOOR as usize + y] |= ((grid >> (y * WIDTH) & ROW) as u16) << SIDE;
        }
        let mut sky = rows;
        for y in (0..19).rev() {
            sky[y] |= sky[y + 1];
        }
        Walls { rows, sky }
    }
}

/// Backward reach search, made for boards of a few rows: from the place up to the open sky.
struct Moves {
    /// By piece and rotation: the cells in a box of four rows, and its corner.
    boxes: [[(u64, i8, i8); 4]; 7],
    /// By piece and the rotation a turn ends in: the rotation before and the kicks.
    turns: Vec<[Vec<(usize, Vec<(i32, i32)>)>; 4]>,
}

impl Moves {
    fn new(system: &RotationSystem) -> Moves {
        let boxes = Piece::ALL.map(|piece| {
            Rotation::ALL.map(|rotation| {
                let s = shape(piece, rotation);
                (s.cells.iter().fold(0, |b, c| b | 1 << ((c.1 - s.min_y) as u32 * 16 + (c.0 - s.min_x) as u32)), s.min_x, s.min_y)
            })
        });
        let turns = Piece::ALL.map(|piece| {
            let mut into: [Vec<_>; 4] = Default::default();
            for from in Rotation::ALL {
                for direction in [Direction::Cw, Direction::Ccw] {
                    let kicks = system.kicks(piece, from, direction).iter().map(|&(x, y)| (x as i32, y as i32)).collect();
                    into[direction.apply(from).index()].push((from.index(), kicks));
                }
            }
            into
        });
        Moves { boxes, turns: turns.into() }
    }

    #[inline(always)]
    fn hits(&self, rows: &[u16; 20], kind: usize, (r, x, y): (usize, i32, i32)) -> bool {
        let (cells, left, low) = self.boxes[kind][r];
        let (x, y) = (x + left as i32 + SIDE, y + low as i32 + FLOOR);
        if !(0..=12).contains(&x) || !(0..=16).contains(&y) {
            return true;
        }
        let y = y as usize;
        let four = rows[y] as u64 | (rows[y + 1] as u64) << 16 | (rows[y + 2] as u64) << 32 | (rows[y + 3] as u64) << 48;
        four & cells << x != 0
    }

    /// Whether a turn from `(from, x, y)` ends with its kick `i`: those before are blocked.
    #[inline(always)]
    fn kicks_so(&self, walls: &Walls, kind: usize, to: usize, kicks: &[(i32, i32)], i: usize, (x, y): (i32, i32)) -> bool {
        !kicks[..i].iter().any(|k| !self.hits(&walls.rows, kind, (to, x + k.0, y + k.1)))
    }

    fn open_to_sky(&self, walls: &Walls, kind: usize, ends: &[(usize, i32, i32)]) -> bool {
        let mut seen = [0u128; 4];
        let mut stack = [(0u8, 0i8, 0i8); 384];
        let mut n = 0;
        let mut visit = |at: (usize, i32, i32), stack: &mut [(u8, i8, i8); 384], n: &mut usize| -> bool {
            let bit = 1u128 << ((at.2 + 1) as u32 * 12 + (at.1 + 1) as u32);
            if self.hits(&walls.rows, kind, at) || seen[at.0] & bit != 0 {
                return false;
            }
            seen[at.0] |= bit;
            stack[*n] = (at.0 as u8, at.1 as i8, at.2 as i8);
            *n += 1;
            !self.hits(&walls.sky, kind, at)
        };
        if ends.iter().any(|&end| visit(end, &mut stack, &mut n)) {
            return true;
        }
        while n > 0 {
            n -= 1;
            let (r, x, y) = (stack[n].0 as usize, stack[n].1 as i32, stack[n].2 as i32);
            if [(r, x, y + 1), (r, x - 1, y), (r, x + 1, y)].into_iter().any(|at| visit(at, &mut stack, &mut n)) {
                return true;
            }
            for (from, kicks) in &self.turns[kind][r] {
                for (i, k) in kicks.iter().enumerate() {
                    let at = (x - k.0, y - k.1);
                    if self.hits(&walls.rows, kind, (*from, at.0, at.1)) || !self.kicks_so(walls, kind, r, kicks, i, at) {
                        continue;
                    }
                    if visit((*from, at.0, at.1), &mut stack, &mut n) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn on_ground(grid: u64, cells: u64) -> bool {
    cells & ROW != 0 || cells >> WIDTH & grid != 0
}

struct Context {
    moves: Moves,
    places: Vec<Place>,
    /// By number of rows and set of cleared rows: places inside that touch each cleared row.
    by_rows: Vec<Vec<Vec<u16>>>,
    /// By level: (held, pieces to come).
    entries: Vec<Vec<(u8, u8)>>,
    /// By level, for every entry and every piece that may come next: where to find the orders
    /// after that piece goes down, and after the held one does (piece placed * width + entry).
    sources: Vec<Vec<(u16, u16)>>,
}

impl Context {
    fn new(system: &RotationSystem, held: Option<Piece>) -> Context {
        let places: Vec<Place> = all_places(AFTER)
            .into_iter()
            .flatten()
            .map(|p| Place { at: p.at, same: p.at.equivalents().map(|e| (e.rotation.index(), e.x as i32, e.y as i32)).collect(), kind: p.at.piece as u8, cells: p.cells as u64 })
            .collect();
        let touches = |p: &Place, y: usize| p.cells >> (y * WIDTH) & ROW != 0;
        let by_rows = (0..=AFTER)
            .map(|k| {
                let fits = |mask: u32, p: &Place| p.cells >> (k * WIDTH) == 0 && (0..k).all(|y| mask >> y & 1 == 0 || touches(p, y));
                (0..1u32 << k).map(|mask| (0..places.len()).filter(|&i| fits(mask, &places[i])).map(|i| i as u16).collect()).collect()
            })
            .collect();
        // a type is in hold and still to come only if it was held before the bag began
        let held = held.map(|p| p as u8);
        let entries: Vec<Vec<(u8, u8)>> = (0..8)
            .map(|n| {
                let sets = || (0..128u8).filter(move |s| s.count_ones() == n);
                let of = |h: u8| sets().filter(move |s| if n == 7 { Some(h) == held } else { s >> h & 1 == 0 || Some(h) == held }).map(move |s| (h, s));
                (0..7).flat_map(of).collect()
            })
            .collect();
        let sources = (0..8)
            .map(|n| {
                let at = |placed: u8, hold: u8, left: u8| {
                    let below: &[(u8, u8)] = &entries[n - 1];
                    (placed as usize * below.len() + below.iter().position(|&e| e == (hold, left)).unwrap()) as u16
                };
                let of = |&(h, set): &(u8, u8)| (0..7u8).filter(move |p| set >> p & 1 != 0).map(move |p| (at(p, h, set & !(1 << p)), at(h, p, set & !(1 << p))));
                if n == 0 { vec![] } else { entries[n].iter().flat_map(of).collect() }
            })
            .collect();
        Context { moves: Moves::new(system), places, by_rows, entries, sources }
    }

    fn reaches(&self, grid: u64, place: &Place, walls: &mut Option<Walls>) -> bool {
        let above = (1..AFTER).fold(0, |g, y| g | place.cells << (y * WIDTH));
        above & grid == 0 || self.moves.open_to_sky(walls.get_or_insert_with(|| Walls::new(grid)), place.kind as usize, &place.same)
    }

    /// A regular T-spin into this place: the last move is a turn, three corners are filled, and
    /// both in front of the T unless it took the long kick.
    fn is_spin(&self, grid: u64, place: &Place, walls: &mut Option<Walls>) -> bool {
        let walls = walls.get_or_insert_with(|| Walls::new(grid));
        let (x, y, r) = (place.at.x as i32, place.at.y as i32, place.at.rotation.index());
        let filled = |dx: i32, dy: i32| walls.rows[(y + dy + FLOOR) as usize] >> (x + dx + SIDE) & 1 != 0;
        // clockwise from the top left
        let corners = [filled(-1, 1), filled(1, 1), filled(1, -1), filled(-1, -1)];
        if corners.iter().filter(|c| **c).count() < 3 {
            return false;
        }
        let front = corners[r] && corners[(r + 1) % 4];
        let kind = place.kind as usize;
        self.moves.turns[kind][r].iter().any(|(from, kicks)| {
            kicks.iter().enumerate().any(|(i, k)| {
                let at = (x - k.0, y - k.1);
                (front || k.0.abs() == 1 && k.1.abs() == 2)
                    && !self.moves.hits(&walls.rows, kind, (*from, at.0, at.1))
                    && self.moves.kicks_so(walls, kind, r, kicks, i, at)
                    && self.moves.open_to_sky(walls, kind, &[(*from, at.0, at.1)])
            })
        })
    }

    /// The states one piece before: (state, piece). `boards`: only those that can be the result.
    fn before(&self, after: u64, boards: bool, out: &mut Vec<(u64, u8)>) {
        let (grid, rows, done) = (grid_of(after), rows_of(after), after & DONE != 0);
        for k in if boards { AFTER } else { rows.max(1) }..=AFTER {
            let cleared = k - rows;
            if cleared > 4 {
                continue;
            }
            for mask in (0u32..1 << k).filter(|m| m.count_ones() as usize == cleared) {
                let (mut full, mut from) = (0, 0);
                for y in 0..k {
                    if mask >> y & 1 != 0 {
                        full |= ROW << (y * WIDTH);
                    } else {
                        full |= (grid >> (from * WIDTH) & ROW) << (y * WIDTH);
                        from += 1;
                    }
                }
                for &i in &self.by_rows[k][mask as usize] {
                    let place = &self.places[i as usize];
                    if place.cells & !full != 0 {
                        continue;
                    }
                    let grid = full & !place.cells;
                    if !on_ground(grid, place.cells) {
                        continue;
                    }
                    let two = place.kind == Piece::T as u8 && cleared == 2;
                    let mut walls = None;
                    if done {
                        // the double itself comes before all rows below three are left
                        if !boards && k <= AFTER - 2 && self.reaches(grid, place, &mut walls) {
                            out.push((state(grid, k, true), place.kind));
                        }
                        if two && self.is_spin(grid, place, &mut walls) {
                            out.push((state(grid, k, false), place.kind));
                        }
                    } else if self.reaches(grid, place, &mut walls) && !(two && self.is_spin(grid, place, &mut walls)) {
                        out.push((state(grid, k, false), place.kind));
                    }
                }
            }
        }
    }

    /// The states one piece before a level that reach the cut, with their sets of orders.
    fn next<A: Orders, B: Orders>(&self, low: &Level<A>, cut: f64, log: &dyn Fn(String)) -> Level<B> {
        let n = low.pieces + 1;
        let start = Instant::now();
        let least = cut * (1..=n).product::<usize>() as f64;
        let block: usize = (1..n).product();
        let width = self.entries[n].len();
        let mut level = Level::new(n, width);
        let (mut edges, mut all) = (0, 0);
        self.by_parent(low, false, |part| {
            edges += part.edges.len();
            all += part.starts.len() - 1;
            let found = part
                .fold(low, || (Level::new(n, width), vec![B::NONE; width]), |(level, own), state, below| {
                    let mut best = 0;
                    for (set, sources) in own.iter_mut().zip(self.sources[n].chunks_exact(n)) {
                        *set = B::NONE;
                        for (i, &(a, b)) in sources.iter().enumerate() {
                            set.put(below[a as usize].or(below[b as usize]).bits(), i * block);
                        }
                        best = best.max(set.count());
                    }
                    if best > 0 && best as f64 >= least {
                        level.push(state, own);
                    }
                })
                .into_iter()
                .map(|f| f.0)
                .collect();
            level.append(found);
        });
        log(format!("{n} pieces to come: {edges} moves back, {all} states, {} kept, {:.1} s", level.states.len(), start.elapsed().as_secs_f64()));
        level
    }

    /// The boards before a level, with the number of orders of the whole bag.
    fn last<A: Orders>(&self, low: &Level<A>, cut: f64, log: &dyn Fn(String)) -> Vec<(u64, u32)> {
        let n = low.pieces + 1;
        let start = Instant::now();
        let least = cut * super::ORDERS as f64;
        let mut boards = Vec::new();
        let mut all = 0;
        self.by_parent(low, true, |part| {
            all += part.starts.len() - 1;
            let found = part.fold(low, Vec::new, |boards, state, below| {
                // with six to come the first piece of the bag goes to hold: an entry for each
                let count: u32 = self.sources[n].iter().map(|&(a, b)| below[a as usize].or(below[b as usize]).count()).sum();
                if count > 0 && count as f64 >= least {
                    boards.push((grid_of(state), count));
                }
            });
            boards.extend(found.into_iter().flatten());
        });
        log(format!("{n} pieces to come: {all} states, {} boards, {:.1} s", boards.len(), start.elapsed().as_secs_f64()));
        boards
    }

    /// Hands over all moves back from a level in parts, each sorted by the state they lead to.
    fn by_parent<A: Orders>(&self, low: &Level<A>, boards: bool, mut each: impl FnMut(Moved)) {
        const BUCKETS: usize = 64;
        // up to 56 moves a state and 16 bytes a move: more passes keep the lists below 5 GB, but
        // each goes over all states again
        let passes = (low.states.len() * 40).div_ceil(320_000_000);
        let bucket = |state: u64| (state.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as usize % (passes * BUCKETS);
        for pass in 0..passes {
            let mut lists: Vec<Vec<Vec<(u64, u32)>>> = low
                .states
                .par_iter()
                .enumerate()
                .with_min_len(4096)
                .fold(
                    || (vec![Vec::new(); BUCKETS], Vec::new()),
                    |(mut lists, mut out), (i, &after)| {
                        out.clear();
                        self.before(after, boards, &mut out);
                        for &(state, kind) in &out {
                            let b = bucket(state);
                            if b / BUCKETS == pass {
                                lists[b % BUCKETS].push((state | (kind as u64) << 61, i as u32));
                            }
                        }
                        (lists, out)
                    },
                )
                .map(|f| f.0)
                .collect();
            for b in 0..BUCKETS {
                let mut edges: Vec<(u64, u32)> = Vec::with_capacity(lists.iter().map(|l| l[b].len()).sum());
                for list in &mut lists {
                    edges.append(&mut std::mem::take(&mut list[b]));
                }
                edges.par_sort_unstable_by_key(|e| (e.0 & STATE, e.0 >> 61));
                let mut starts: Vec<usize> = (0..edges.len()).into_par_iter().filter(|&i| i == 0 || edges[i].0 & STATE != edges[i - 1].0 & STATE).collect();
                starts.push(edges.len());
                each(Moved { edges, starts });
            }
        }
    }
}

/// The part of a move that is the state; above it is the piece.
const STATE: u64 = (1 << 61) - 1;

/// Moves back, (state before | piece, index of the state after), and where each state begins.
struct Moved {
    edges: Vec<(u64, u32)>,
    starts: Vec<usize>,
}

impl Moved {
    /// Calls `each` for every state with the sets below it, joined by the piece placed.
    fn fold<A: Orders, T: Send>(&self, low: &Level<A>, init: impl Fn() -> T + Sync, each: impl Fn(&mut T, u64, &[A]) + Sync) -> Vec<T> {
        self.starts
            .par_windows(2)
            .with_min_len(64)
            .fold(
                || (init(), vec![A::NONE; 7 * low.width]),
                |(mut acc, mut below), range| {
                    let mut kinds = 0u8;
                    let edges = &self.edges[range[0]..range[1]];
                    for &(state, after) in edges {
                        let kind = (state >> 61) as usize;
                        kinds |= 1 << kind;
                        let into = &mut below[kind * low.width..][..low.width];
                        for (entry, set) in low.sets_of(after as usize) {
                            into[entry] = into[entry].or(*set);
                        }
                    }
                    each(&mut acc, edges[0].0 & STATE, &below);
                    for kind in (0..7).filter(|k| kinds >> k & 1 != 0) {
                        below[kind * low.width..][..low.width].fill(A::NONE);
                    }
                    (acc, below)
                },
            )
            .map(|f| f.0)
            .collect()
    }
}

/// Boards of five rows, each with a lower bound of the orders (of 5040) that work.
pub fn boards(system: &RotationSystem, held: Option<Piece>, cuts: &Cuts, log: &dyn Fn(String)) -> Vec<(Grid, u32)> {
    let context = Context::new(system, held);
    let empty = Level::cleared();
    let one: Level<u8> = context.next(&empty, 0., log);
    let two: Level<u8> = context.next(&one, 0., log);
    let three: Level<u8> = context.next(&two, 0., log);
    let four: Level<u32> = context.next(&three, cuts.four, log);
    let five: Level<u128> = context.next(&four, cuts.five, log);
    drop(four);
    let boards = if held.is_none() {
        context.last(&five, cuts.result, log)
    } else {
        let six: Level<Six> = context.next(&five, cuts.six, log);
        drop(five);
        context.last(&six, cuts.result, log)
    };
    boards.into_iter().map(|(grid, count)| (grid as Grid, count)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::Columns;
    use crate::opener::samples::srs;
    use crate::reach::{Movement, TSpin};

    /// The backward search for low boards against the general one.
    #[test]
    fn reach_and_spins_agree() {
        let movement = srs();
        let context = Context::new(&RotationSystem::srs(), None);
        let mut seed = 1u64;
        let mut next = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            seed >> 14
        };
        let (mut reached, mut spins) = (0, 0);
        for i in 0..400 {
            // boards with more and more cells, denser at the bottom
            let grid = (next() & next() | if i % 2 == 0 { next() & 0xf_ffff } else { 0 }) & ((1 << CELLS) - 1);
            let columns = Columns::from_grid(grid as Grid, AFTER, 0);
            for place in context.places.iter().filter(|p| p.cells & grid == 0) {
                let ground = Movement::on_ground(&columns, &place.at);
                assert_eq!(on_ground(grid, place.cells), ground);
                if !ground {
                    continue;
                }
                let known = movement.reachable(&columns, &place.at, AFTER, &mut None);
                assert_eq!(context.reaches(grid, place, &mut None), known, "{grid} {:?}", place.at);
                reached += known as u32;
                if place.kind == Piece::T as u8 {
                    let spin = movement.tspin(&columns, &place.at, AFTER, &mut None) == TSpin::Regular;
                    assert_eq!(context.is_spin(grid, place, &mut None), spin, "{grid} {:?}", place.at);
                    spins += spin as u32;
                }
            }
        }
        assert!(reached > 1000 && spins > 20, "{reached} {spins}");
    }

    /// Few pieces to come: the sets of orders against playing forward.
    #[test]
    fn orders_of_two_pieces() {
        let context = Context::new(&RotationSystem::srs(), None);
        let quiet = |_: String| {};
        let orders_of = |level: &Level<u8>, state: usize, entry: usize| level.sets_of(state).find(|s| s.0 == entry).map_or(0, |s| *s.1);
        let empty = Level::cleared();
        let one: Level<u8> = context.next(&empty, 0., &quiet);
        assert_eq!(one.states.len(), 90);
        // O held, I to come: a gap for the I alone works, whichever of the two is placed
        let i = one.states.iter().position(|&s| grid_of(s) == 0b11_1111 && rows_of(s) == 1).unwrap();
        let entry = |held: Piece, next: Piece| context.entries[1].iter().position(|&e| e == (held as u8, 1 << next as u8)).unwrap();
        assert_eq!(orders_of(&one, i, entry(Piece::O, Piece::I)), 1);
        assert_eq!(orders_of(&one, i, entry(Piece::I, Piece::O)), 1);
        assert_eq!(orders_of(&one, i, entry(Piece::O, Piece::S)), 0);
        let two: Level<u8> = context.next(&one, 0., &quiet);
        // room for O on the right over both rows, and for I on the left in the upper one
        let grid = 0b1111_1111 | 0b1111 << 4 << WIDTH;
        let i = two.states.iter().position(|&s| grid_of(s) == grid && rows_of(s) == 2 && s & DONE != 0).unwrap();
        let orders = |held: Piece, next: [Piece; 2]| {
            let set = next.iter().fold(0, |s, &p| s | 1u8 << p as u8);
            orders_of(&two, i, context.entries[2].iter().position(|&e| e == (held as u8, set)).unwrap()).count_ones()
        };
        assert_eq!(orders(Piece::S, [Piece::O, Piece::I]), 2);
        assert_eq!(orders(Piece::O, [Piece::S, Piece::I]), 2);
        assert_eq!(orders(Piece::S, [Piece::O, Piece::T]), 0);
    }
}
