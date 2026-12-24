//! Every way to fill a board and the three rows of the triple with the pieces of two bags.
//!
//! An exact cover search. A branch ends as soon as what has to come first makes the set too rare
//! ([`Bound`]), or the way into the slot of the triple is shut.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::field::{Columns, Grid, WIDTH, area_mask, bit};
use crate::piece::Piece;
use crate::reach::{Movement, ReachMap, TSpin};

use super::bound::{Bound, Needs, close, needs};
use super::{HEIGHT, ORDERS, Put, Shape, all_places, before_triple, triple_rows, triple_t};

/// What a cover must reach to be listed: `shape`, or `bag1` and `gain`.
#[derive(Clone, Copy, Debug)]
pub struct Least {
    /// Share of all orders of both bags, in either orientation, times the rate of the board.
    pub shape: f64,
    /// Share of the orders of bag 1 that end in one form.
    pub bag1: f64,
    /// That share, times the share of the orders of bag 2 after it, times how far the rate of the
    /// board is above `floor`: what the cover can add to a form at most when every order without
    /// a known way to go on counts as `floor`.
    pub gain: f64,
    pub floor: f64,
}

/// A board to be built, its piece held into bag 3, and its rate (of 5040).
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub board: Grid,
    pub held: Option<Piece>,
    pub rate: u32,
}

#[derive(Clone, Debug)]
pub struct Cover {
    pub shape: Shape,
    /// Index of the target.
    pub target: usize,
    /// It may reach `Least::shape` (otherwise only the other two).
    pub common: bool,
}

const WORDS: usize = 17;
type Set = [u64; WORDS];

/// Everything about single places and pairs of them.
struct Places {
    puts: Vec<Put>,
    /// Places that share no cell and do not shut each other off both ways.
    fits: Vec<Set>,
    /// `shuts[i]`: places no piece gets to any more once i is down.
    shuts: Vec<Set>,
    /// The cells right below (none for a piece on the floor), and all cells above in its columns.
    below: Vec<Grid>,
    above: Vec<Grid>,
    covering: Vec<Set>,
    kind: [Set; 7],
}

fn insert(set: &mut Set, i: usize) {
    set[i / 64] |= 1 << (i % 64);
}

fn contains(set: &Set, i: usize) -> bool {
    set[i / 64] >> (i % 64) & 1 != 0
}

fn arrives(map: &ReachMap, put: &Put) -> bool {
    put.at.equivalents().any(|e| e.x >= 0 && (e.x as usize) < WIDTH && e.y >= 0 && map.pos[e.rotation.index()][e.x as usize] >> e.y & 1 != 0)
}

impl Places {
    fn new(movement: &Movement) -> Places {
        let puts: Vec<Put> = all_places(HEIGHT).into_iter().flatten().collect();
        let n = puts.len();
        assert!(n <= WORDS * 64);
        let mut covering = vec![[0; WORDS]; HEIGHT * WIDTH];
        let mut kind = [[0; WORDS]; 7];
        for (i, put) in puts.iter().enumerate() {
            insert(&mut kind[put.kind()], i);
            for (cell, set) in covering.iter_mut().enumerate() {
                if put.cells >> cell & 1 != 0 {
                    insert(set, i);
                }
            }
        }
        // with j alone on the field, does the piece still get to place i (anywhere in the air)?
        let shuts: Vec<Set> = (0..n)
            .into_par_iter()
            .map(|j| {
                let columns = Columns::from_grid(puts[j].cells, HEIGHT, 0);
                let maps = Piece::ALL.map(|p| movement.loose_reach_map(&columns, p, HEIGHT));
                let mut set = [0; WORDS];
                for i in (0..n).filter(|&i| puts[i].cells & puts[j].cells == 0 && !arrives(&maps[puts[i].kind()], &puts[i])) {
                    insert(&mut set, i);
                }
                set
            })
            .collect();
        let fits = (0..n)
            .into_par_iter()
            .map(|i| {
                let mut set = [0; WORDS];
                for j in (0..n).filter(|&j| puts[i].cells & puts[j].cells == 0 && !(contains(&shuts[i], j) && contains(&shuts[j], i))) {
                    insert(&mut set, j);
                }
                set
            })
            .collect();
        let below = puts.iter().map(|p| if p.lowest_row() == 0 { 0 } else { p.cells >> WIDTH & !p.cells }).collect();
        let above = puts
            .iter()
            .map(|p| (1..HEIGHT).fold(0, |g, y| g | p.cells << (y * WIDTH)) & area_mask(HEIGHT) & !p.cells)
            .collect();
        Places { puts, fits, shuts, below, above, covering, kind }
    }
}

/// Every other cell, like on a chess board.
const DARK: Grid = {
    let (mut g, mut i) = (0, 0);
    while i < HEIGHT * WIDTH {
        g |= (((i % WIDTH + i / WIDTH) & 1) as Grid) << i;
        i += 1;
    }
    g
};

/// Quick checks: every separate part has room for whole pieces, and of all pieces only the T
/// covers three cells of one colour and one of the other.
fn can_be_tiled(open: Grid, with_t: bool) -> bool {
    let dark = (open & DARK).count_ones();
    if dark.abs_diff(open.count_ones() - dark) != if with_t { 2 } else { 0 } {
        return false;
    }
    let mut left = open;
    while left != 0 {
        let mut part = left & left.wrapping_neg();
        loop {
            let more = (part | part << WIDTH | part >> WIDTH | (part & !area_column(WIDTH - 1)) << 1 | (part & !area_column(0)) >> 1) & left;
            if more == part {
                break;
            }
            part = more;
        }
        if !part.count_ones().is_multiple_of(4) {
            return false;
        }
        left &= !part;
    }
    true
}

const fn area_column(x: usize) -> Grid {
    let (mut g, mut y) = (0, 0);
    while y < HEIGHT {
        g |= 1 << (y * WIDTH + x);
        y += 1;
    }
    g
}

/// Where the last turn of a T can start: rotation, position, and for every kick tried before, the
/// cells of which one has to be filled.
type Source = (usize, i32, i32, Vec<Grid>);

/// One board with the triple in one place.
struct Job {
    target: usize,
    held: Option<usize>,
    filled: Grid,
    row: usize,
    t: Put,
    from: Vec<Source>,
    /// Least orders of both bags for the shape, and for a form.
    shape: u64,
    split: u64,
}

/// Memory of one thread.
#[derive(Default)]
struct Worker {
    bound: Bound,
    ways: FxHashMap<(u16, Grid), bool>,
    covers: Vec<Cover>,
}

/// Locks of the table of needs: 2^10.
const SHARD_SHIFT: u32 = 54;

struct Search<'a> {
    movement: &'a Movement,
    places: &'a Places,
    least: Least,
    /// The bounds of all needs seen so far.
    known: Vec<Mutex<FxHashMap<Needs, Bounds>>>,
    /// Set for targets that need no more covers, when one is enough.
    found: Vec<AtomicBool>,
}

/// Upper bounds for one set of needs, each only once it is asked for.
#[derive(Clone, Copy, Default)]
struct Bounds {
    split: Option<u32>,
    drawn: Option<u32>,
    either: Option<u32>,
}

impl Search<'_> {
    fn allowed(&self, w: &mut Worker, needs: &Needs, job: &Job) -> bool {
        self.bounds(w, needs, |b, bound, prepare| {
            if *b.split.get_or_insert_with(|| {
                prepare(bound);
                bound.best_split(needs, (self.least.bag1 * ORDERS as f64).ceil() as u32)
            }) as u64 >= job.split
            {
                return true;
            }
            Self::reaches_shape(b, bound, prepare, needs, job)
        })
    }

    /// Whether the shape itself may reach its limit.
    fn common(&self, w: &mut Worker, needs: &Needs, job: &Job) -> bool {
        self.bounds(w, needs, |b, bound, prepare| Self::reaches_shape(b, bound, prepare, needs, job))
    }

    fn reaches_shape(b: &mut Bounds, bound: &mut Bound, prepare: &mut dyn FnMut(&mut Bound), needs: &Needs, job: &Job) -> bool {
        if job.shape > (ORDERS * ORDERS) as u64 {
            return false;
        }
        let drawn = *b.drawn.get_or_insert_with(|| {
            prepare(bound);
            bound.as_drawn(needs)
        });
        // either orientation is at most twice the one
        2 * drawn as u64 >= job.shape
            && *b.either.get_or_insert_with(|| {
                prepare(bound);
                bound.either(needs)
            }) as u64 >= job.shape
    }

    /// Runs `ask` with the bounds known for these needs, and keeps what it adds. The function it
    /// gets sets the tables of `Bound` on the first call.
    fn bounds(&self, w: &mut Worker, needs: &Needs, ask: impl FnOnce(&mut Bounds, &mut Bound, &mut dyn FnMut(&mut Bound)) -> bool) -> bool {
        let hash = needs.iter().fold(0usize, |h, &v| (h ^ v as usize).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let shard = &self.known[hash >> SHARD_SHIFT];
        let mut b = shard.lock().unwrap().get(needs).copied().unwrap_or_default();
        let mut set = false;
        let answer = ask(&mut b, &mut w.bound, &mut |bound| {
            if !std::mem::replace(&mut set, true) {
                bound.set(needs);
            }
        });
        if set {
            shard.lock().unwrap().insert(*needs, b);
        }
        answer
    }

    /// Whether the piece still gets in with these cells filled.
    fn open(&self, w: &mut Worker, i: u16, filled: Grid) -> bool {
        let put = &self.places.puts[i as usize];
        if filled & self.places.above[i as usize] == 0 {
            return true;
        }
        if let Some(&open) = w.ways.get(&(i, filled)) {
            return open;
        }
        let map = self.movement.loose_reach_map(&Columns::from_grid(filled, HEIGHT, 0), put.at.piece, HEIGHT);
        let open = arrives(&map, put);
        if w.ways.len() > 3_000_000 {
            w.ways.clear();
        }
        w.ways.insert((i, filled), open);
        open
    }

    /// For each of the fourteen pieces what has to be down before it; None if that is a circle.
    fn before(&self, w: &mut Worker, rows: Grid, chosen: &[u16]) -> Option<[u16; 14]> {
        let places = self.places;
        let mut copies = [0; 7];
        let mut id = [0usize; 14];
        let mut cells = [0 as Grid; 14];
        for (k, &i) in chosen.iter().enumerate() {
            let put = &places.puts[i as usize];
            id[k] = 2 * put.kind() + copies[put.kind()];
            copies[put.kind()] += 1;
            cells[id[k]] = put.cells;
        }
        let filled = cells.iter().fold(0, |g, c| g | c);
        let mut before = [0u16; 14];
        for (k, &i) in chosen.iter().enumerate() {
            // everything in the rows of the triple comes before its T
            if k > 0 && places.puts[i as usize].cells & rows != 0 {
                before[id[0]] |= 1 << id[k];
            }
            for (l, &j) in chosen.iter().enumerate() {
                if l != k && contains(&places.shuts[i as usize], j as usize) {
                    before[id[k]] |= 1 << id[l];
                }
            }
            // a piece that can only rest on one other
            let below = places.below[i as usize];
            if k > 0 && below != 0 && below & !filled == 0 {
                let mut under = (0..chosen.len()).filter(|&l| l != k && cells[id[l]] & below != 0);
                if let (Some(l), None) = (under.next(), under.next()) {
                    before[id[k]] |= 1 << id[l];
                }
            }
        }
        if !close(&mut before) {
            return None;
        }
        let sum = |set: u16| (0..14).filter(|i| set >> i & 1 != 0).fold(0, |g, i| g | cells[i]);
        // a piece above the triple may go down after it, where the rows are gone
        let sure = |k: usize| k == 0 || cells[id[k]] & rows != 0;
        for (k, &i) in chosen.iter().enumerate() {
            if sure(k) && !self.open(w, i, sum(before[id[k]])) {
                return None;
            }
        }
        // of two pieces one has to come first if it does not get in after the other
        loop {
            let mut more = false;
            for (k, &i) in chosen.iter().enumerate().filter(|&(k, _)| sure(k)) {
                for l in (0..chosen.len()).filter(|&l| sure(l)) {
                    let (a, b) = (id[k], id[l]);
                    if a == b || before[a] >> b & 1 != 0 || before[b] >> a & 1 != 0 {
                        continue;
                    }
                    if !self.open(w, i, sum(before[a] | before[b] | 1 << b)) {
                        before[b] |= 1 << a | before[a];
                        more = true;
                    }
                }
            }
            if !more {
                return Some(before);
            }
            if !close(&mut before) {
                return None;
            }
        }
    }

    fn go(&self, job: &Job, w: &mut Worker, chosen: &mut Vec<u16>, open: Grid, mut left: Set) {
        if self.found.get(job.target).is_some_and(|f| f.load(Relaxed)) {
            return;
        }
        if !can_be_tiled(open, job.held != Some(Piece::T.index()) && !chosen[1..].iter().any(|&i| self.places.puts[i as usize].at.piece == Piece::T)) {
            return;
        }
        // the open cell with the fewest pieces
        let fewest = (0..HEIGHT * WIDTH)
            .filter(|c| open >> c & 1 != 0)
            .map(|c| (left.iter().zip(&self.places.covering[c]).map(|(a, b)| (a & b).count_ones()).sum::<u32>(), c))
            .min();
        if fewest.is_some_and(|(pieces, _)| pieces == 0) {
            return;
        }
        let puts = &self.places.puts;
        let rows = triple_rows(job.row);
        let filled = chosen[1..].iter().fold(0, |g, &i| g | puts[i as usize].cells);
        let Some(before) = self.before(w, rows, chosen) else { return };
        // some last turn has to be possible: its start in reach, the kicks tried before it blocked
        // by pieces that are down or cells still open
        let beside = chosen[1..].iter().map(|&i| puts[i as usize].cells).filter(|c| c & rows != 0).fold(0, |g, c| g | c);
        let map = self.movement.loose_reach_map(&Columns::from_grid(beside, HEIGHT, 0), Piece::T, HEIGHT);
        if !job.from.iter().any(|(r, x, y, tried)| map.pos[*r][*x as usize] >> y & 1 != 0 && tried.iter().all(|e| e & (open | filled) != 0)) {
            return;
        }
        let Some((_, cell)) = fewest else {
            // the bounds hardly ever end a branch before its last piece, so they are looked at only here
            let needs = needs(&before, job.held);
            if self.is_triple(job, chosen, filled) && self.allowed(w, &needs, job) {
                if let Some(found) = self.found.get(job.target) {
                    return found.store(true, Relaxed);
                }
                let common = self.common(w, &needs, job);
                let pieces = chosen.iter().map(|&i| puts[i as usize]).collect();
                w.covers.push(Cover { shape: Shape { pieces, row: job.row }, target: job.target, common });
            }
            return;
        };
        for i in 0..puts.len() {
            if !contains(&left, i) || !contains(&self.places.covering[cell], i) {
                continue;
            }
            let kind = puts[i].kind();
            let mut next: Set = std::array::from_fn(|k| left[k] & self.places.fits[i][k]);
            chosen.push(i as u16);
            let most = if job.held == Some(kind) { 1 } else { 2 };
            if chosen.iter().filter(|&&j| puts[j as usize].kind() == kind).count() == most {
                for (a, b) in next.iter_mut().zip(&self.places.kind[kind]) {
                    *a &= !b;
                }
            }
            self.go(job, w, chosen, open & !puts[i].cells, next);
            chosen.pop();
            left[i / 64] &= !(1 << (i % 64));
        }
    }

    /// The pieces beside the rows of the triple may still be missing when it is made.
    fn is_triple(&self, job: &Job, chosen: &[u16], filled: Grid) -> bool {
        let rows = triple_rows(job.row);
        let free: Vec<Grid> = chosen[1..].iter().map(|&i| self.places.puts[i as usize].cells).filter(|c| c & rows == 0).collect();
        (0..1u32 << free.len()).any(|gone| {
            let grid = free.iter().enumerate().filter(|(k, _)| gone >> k & 1 != 0).fold(filled, |g, (_, c)| g & !c);
            self.movement.tspin(&Columns::from_grid(grid, HEIGHT, 0), &job.t.at, HEIGHT, &mut None) == TSpin::Regular
        })
    }
}

fn jobs(movement: &Movement, targets: &[Target], least: &Least) -> Vec<Job> {
    // the other direction is the mirror image, which is built from the mirrored board
    let tees: Vec<(usize, Put, Vec<Source>)> = (0..HEIGHT - 2)
        .flat_map(|row| (0..WIDTH as i8 - 1).map(move |x| (row, triple_t(x, row, true).expect("inside the field"))))
        .map(|(row, tee)| {
            let (low, high) = (row as i32, row as i32 + 3);
            let known = |x: i32, y: i32| !(0..WIDTH as i32).contains(&x) || y < 0 || y >= low && y < high && tee.cells >> (y as usize * WIDTH + x as usize) & 1 == 0;
            let cells = |c: &[(i32, i32)]| c.iter().filter(|c| c.1 < HEIGHT as i32).fold(0, |g, &(x, y)| g | bit(x as usize, y as usize));
            let from = movement.tspin_sources(&tee.at, known);
            (row, tee, from.iter().map(|s| (s.rotation.index(), s.x, s.y, s.earlier.iter().map(|e| cells(e)).collect())).collect())
        })
        .collect();
    let total = (ORDERS * ORDERS) as f64;
    targets
        .par_iter()
        .enumerate()
        .flat_map_iter(|(target, t)| {
            let rate = t.rate as f64 / ORDERS as f64;
            let orders = |share: f64| (share * total).ceil() as u64;
            let shape = orders(least.shape / rate);
            let split = if rate > least.floor { orders(least.gain / (rate - least.floor)) } else { u64::MAX };
            let wanted = shape.min(split) <= total as u64;
            tees.iter().filter(move |_| wanted).filter_map(move |(row, tee, sources)| {
                let filled = before_triple(t.board, *row);
                let end = filled | triple_rows(*row);
                if !can_be_tiled(end & !tee.cells, t.held != Some(Piece::T)) {
                    return None;
                }
                let from: Vec<Source> = sources.iter().filter(|s| s.3.iter().all(|e| e & end != 0)).cloned().collect();
                (!from.is_empty()).then(|| Job { target, held: t.held.map(Piece::index), filled, row: *row, t: *tee, from, shape, split })
            })
        })
        .collect()
}

/// The covers of all targets with the nose of the triple's T to the right. For the others give the
/// mirrored targets too and mirror the covers. No piece is split by the triple, and no row is full before it.
pub fn search(movement: &Movement, targets: &[Target], least: Least) -> Vec<Cover> {
    run(movement, targets, least, vec![]).0
}

/// For each target whether [`search`] finds anything that some order may build.
pub fn any(movement: &Movement, targets: &[Target]) -> Vec<bool> {
    let least = Least { shape: f64::INFINITY, bag1: 0., gain: 1e-12, floor: 0. };
    let found = run(movement, targets, least, targets.iter().map(|_| AtomicBool::new(false)).collect()).1;
    found.into_iter().map(AtomicBool::into_inner).collect()
}

fn run(movement: &Movement, targets: &[Target], least: Least, found: Vec<AtomicBool>) -> (Vec<Cover>, Vec<AtomicBool>) {
    let places = Places::new(movement);
    let jobs = jobs(movement, targets, &least);
    let search = Search { movement, places: &places, least, known: (0..1 << (64 - SHARD_SHIFT)).map(|_| Default::default()).collect(), found };
    let next = AtomicUsize::new(0);
    let covers = (0..rayon::current_num_threads())
        .into_par_iter()
        .with_max_len(1)
        .flat_map_iter(|_| {
            let mut w = Worker::default();
            while let Some(job) = jobs.get(next.fetch_add(1, Relaxed)) {
                let tee = places.puts.iter().position(|p| p.cells == job.t.cells && p.kind() == Piece::T.index()).expect("a place of the T");
                let open = (job.filled | triple_rows(job.row)) & !job.t.cells;
                let mut left = [0; WORDS];
                for (i, put) in places.puts.iter().enumerate() {
                    // with T held the T of the triple is the only one that goes down
                    if put.cells & !open == 0 && !(job.held == Some(put.kind()) && put.kind() == Piece::T.index()) {
                        insert(&mut left, i);
                    }
                }
                search.go(job, &mut w, &mut vec![tee as u16], open, left);
            }
            w.covers
        })
        .collect();
    (covers, search.found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opener::play::setup_orders;
    use crate::opener::samples::*;

    /// From the board alone the shape comes back, and no bound is below the real number of orders.
    #[test]
    fn finds_the_shapes_of_a_board() {
        let movement = srs();
        for fumen in [BEST_SHAPE, STACKING_C] {
            let known = shape(fumen);
            let known = if known.pieces[0].at.rotation == crate::piece::Rotation::Right { known } else { known.mirrored() };
            let target = Target { board: known.board(), held: None, rate: 3560 };
            let least = Least { shape: 0.3, bag1: 0.5, gain: 0.002, floor: 0.48 };
            let covers = search(&movement, &[target], least);
            let sorted = |s: &Shape| {
                let mut v = s.pieces.clone();
                v.sort_unstable();
                v
            };
            assert!(covers.iter().any(|c| c.common && c.shape.row == known.row && sorted(&c.shape) == sorted(&known)));
            assert!(covers.iter().all(|c| c.shape.board() == target.board && c.shape.pieces.len() == 14));
            // not the number of cells that fourteen pieces leave
            let wrong = Target { board: known.board() ^ 1, ..target };
            assert_eq!(any(&movement, &[target, wrong]), [true, false]);
            // the limit is above the bound of every cover that is not `common`
            for cover in covers.iter().filter(|c| !c.common) {
                assert!((setup_orders(&movement, &cover.shape).either as f64) < 0.3 / (3560. / 5040.) * (ORDERS as f64).powi(2));
            }
        }
    }

    #[test]
    fn parts_that_cannot_be_tiled() {
        // two cells apart from six, and eight in one row
        assert!(!can_be_tiled(0b11_0011_1111, false));
        assert!(can_be_tiled(0b1111_1111, false) && !can_be_tiled(0b1111_1111, true));
        // a T: three in a row and one above the middle
        assert!(can_be_tiled(0b111 | 0b10 << WIDTH, true) && !can_be_tiled(0b111 | 0b10 << WIDTH, false));
        // the last cell of a row does not touch the first of the next
        assert!(!can_be_tiled(0b11 << 8 | 0b11 << WIDTH, false));
    }
}
