//! The two rankings.
//!
//! * [`shapes`] — fourteen fixed pieces (or thirteen and one held into bag 3): share of the orders
//!   of bags 1 and 2 that build them, times the rate of the board after the triple.
//! * [`forms`] — what lies there after bag 1: share of the orders of bag 1, times the mean over
//!   the orders of bag 2 of the best rate among all ways to go on.
//!
//! A sequence that fits both the shape and its mirror image takes the one with the better rate.

use std::sync::Mutex;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::field::Grid;
use crate::piece::{Piece, Placement};
use crate::reach::Movement;

use super::cover::{self, Cover, Least, Target};
use super::forms::{Ending, Form, FormCovers, all_branches, split_covers};
use super::play::{Orders, Shares, Stack, Ways, setup_orders};
use super::rates::{Rater, Rates};
use super::table::Table;
use super::{AFTER, HEIGHT, ORDERS, Put, Shape, all_places, mirrored_grid};

/// A share for the drawing, its mirror image, and either of them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Three {
    pub drawn: f64,
    pub mirrored: f64,
    pub either: f64,
}

impl Three {
    fn of(shares: &Shares, all: f64) -> Three {
        Three { drawn: shares.drawn as f64 / all, mirrored: shares.mirrored as f64 / all, either: shares.either as f64 / all }
    }

    /// Shares times the rates of the two orientations.
    fn times(&self, drawn: f64, mirrored: f64) -> Three {
        let first = if drawn >= mirrored { (self.drawn, drawn, mirrored) } else { (self.mirrored, mirrored, drawn) };
        Three { drawn: self.drawn * drawn, mirrored: self.mirrored * mirrored, either: first.0 * first.1 + (self.either - first.0) * first.2 }
    }
}

/// Rates of boards that are not in the table, worked out once.
pub struct Boards<'a> {
    movement: &'a Movement,
    table: &'a Table,
    raters: Vec<Rater>,
    known: Vec<Mutex<FxHashMap<(Grid, Option<Piece>), Rates>>>,
    any: Vec<Mutex<FxHashMap<(Grid, Option<Piece>), u32>>>,
}

impl<'a> Boards<'a> {
    pub fn new(movement: &'a Movement, table: &'a Table) -> Result<Boards<'a>, String> {
        let raters = Piece::ALL.into_iter().map(Some).chain([None]).map(|held| Rater::new(held, AFTER)).collect::<Result<_, _>>()?;
        Ok(Boards { movement, table, raters, known: (0..256).map(|_| Default::default()).collect(), any: (0..256).map(|_| Default::default()).collect() })
    }

    pub fn rates(&self, board: Grid, held: Option<Piece>) -> Rates {
        if let Some(rates) = self.table.get(board, held) {
            return rates;
        }
        let shard = &self.known[Self::shard(board)];
        if let Some(&rates) = shard.lock().unwrap().get(&(board, held)) {
            return rates;
        }
        // a board that cannot be cleared at all is an error there
        let rates = self.raters[held.map_or(7, Piece::index)].rates(self.movement, board).unwrap_or_default();
        shard.lock().unwrap().insert((board, held), rates);
        rates
    }

    /// Only the rate without looking at the double.
    fn any(&self, board: Grid, held: Option<Piece>) -> u32 {
        if let Some(rates) = self.table.get(board, held) {
            return rates.any;
        }
        let shard = &self.any[Self::shard(board)];
        if let Some(&any) = shard.lock().unwrap().get(&(board, held)) {
            return any;
        }
        let any = self.raters[held.map_or(7, Piece::index)].any(self.movement, board).unwrap_or_default();
        shard.lock().unwrap().insert((board, held), any);
        any
    }

    fn shard(board: Grid) -> usize {
        (board as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) as usize >> 56
    }
}

/// The boards of the table and their mirror images, each with the better of the two rates: only
/// the kicks of the I piece are not symmetric, so one of a pair can lie just below the limit.
pub fn targets(table: &Table) -> Vec<Target> {
    let mut best: FxHashMap<(Grid, Option<Piece>), u32> = FxHashMap::default();
    for (board, held, rates) in table.iter() {
        for key in [(board, held), (mirrored_grid(board, AFTER), held.map(Piece::mirrored))] {
            let rate = best.entry(key).or_default();
            *rate = rates.double.max(*rate);
        }
    }
    let mut targets: Vec<Target> = best.into_iter().map(|((board, held), rate)| Target { board, held, rate }).collect();
    // the good ones first: their searches are the longest
    targets.sort_unstable_by_key(|t| (std::cmp::Reverse(t.rate), t.board, t.held));
    targets
}

pub struct Ranked {
    pub shapes: Vec<RankedShape>,
    /// Shapes at or above this share are all counted.
    pub shapes_from: f64,
    pub forms: Vec<RankedForm>,
    /// No form that is not listed can reach more than this.
    pub other_forms: f64,
}

pub struct RankedShape {
    pub shape: Shape,
    pub held: Option<Piece>,
    pub setup: Three,
    /// Rates of the board, as drawn and mirrored.
    pub rates: [Rates; 2],
    /// Setup, double and perfect clear.
    pub double: Three,
    /// Setup and perfect clear.
    pub any: Three,
}

/// The pieces one after the other, the triple as late as possible. Empty if there is none (the kicks of the I piece can be missing in the mirror image).
pub fn build_order(movement: &Movement, shape: &Shape) -> Vec<Placement> {
    Stack::new(movement, 0, &shape.pieces, Some(shape.row)).build_order().unwrap_or_default()
}

pub struct RankedForm {
    pub form: Form,
    pub bag1: Three,
    pub double: Three,
    pub any: Three,
    /// Share of the orders of bag 2 with a branch that has a double, as drawn.
    pub bag2: f64,
    /// As drawn, by how often they are the best.
    pub branches: Vec<RankedBranch>,
}

pub struct RankedBranch {
    pub shape: Shape,
    pub held: Option<Piece>,
    /// Share of the orders of bag 2 for which it is the best, and for which it can be built.
    pub best: f64,
    pub possible: f64,
    pub rates: Rates,
}

pub struct Limits {
    /// How many of each ranking.
    pub count: usize,
    pub least: Least,
}

pub fn run(movement: &Movement, table: &Table, limits: &Limits, log: &dyn Fn(String)) -> Result<Ranked, String> {
    let boards = Boards::new(movement, table)?;
    let targets = targets(table);
    log(format!("{} boards with their mirror images", targets.len()));
    let covers = cover::search(movement, &targets, limits.least);
    log(format!("{} ways to build them, {} for the ranking of shapes", covers.len(), covers.iter().filter(|c| c.common).count()));
    let shapes = shapes(movement, &boards, &covers, &targets, limits);
    log(format!("{} shapes with at least {:.0} %", shapes.len(), limits.least.shape * 100.));
    let (forms, other_forms) = forms(movement, &boards, &covers, &targets, limits, log);
    Ok(Ranked { shapes: shapes.into_iter().take(limits.count).collect(), shapes_from: limits.least.shape, forms, other_forms })
}

fn shapes(movement: &Movement, boards: &Boards, covers: &[Cover], targets: &[Target], limits: &Limits) -> Vec<RankedShape> {
    let mut found: Vec<RankedShape> = covers
        .par_iter()
        .with_max_len(1)
        .filter(|c| c.common)
        .filter_map(|cover| {
            let setup = setup_orders(movement, &cover.shape);
            let target = &targets[cover.target];
            let all = (ORDERS as f64).powi(2);
            if setup.either as f64 / all * share(target.rate) < limits.least.shape {
                return None;
            }
            let held = target.held;
            let rates = [boards.rates(target.board, held), boards.rates(mirrored_grid(target.board, AFTER), held.map(Piece::mirrored))];
            let setup = Three::of(&setup, all);
            let of = |rate: fn(&Rates) -> u32| setup.times(share(rate(&rates[0])), share(rate(&rates[1])));
            Some(RankedShape { shape: cover.shape.clone(), held, setup, rates, double: of(|r| r.double), any: of(|r| r.any) })
        })
        .filter(|s| s.double.either >= limits.least.shape)
        .collect();
    found.sort_by(|a, b| b.double.either.total_cmp(&a.double.either).then_with(|| a.shape.pieces.cmp(&b.shape.pieces)));
    found
}

fn share(orders: u32) -> f64 {
    orders as f64 / ORDERS as f64
}

/// Forms in the order of their upper limits are counted in full until no other can come in.
fn forms(movement: &Movement, boards: &Boards, covers: &[Cover], targets: &[Target], limits: &Limits, log: &dyn Fn(String)) -> (Vec<RankedForm>, f64) {
    let floor = boards.table.least;
    let known = split_covers(movement, covers, (limits.least.bag1 * ORDERS as f64).ceil() as u32);
    log(format!("{} forms after bag 1", known.len()));
    let mut order: Vec<(f64, &FormCovers)> = known.par_iter().map(|f| (upper_limit(movement, f, targets, floor), f)).collect();
    order.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.form.cmp(&b.1.form)));
    let places = all_places(HEIGHT);
    let mut found: Vec<Counted> = Vec::new();
    // forms with too few orders of bag 1, and those whose branches are all below the floor
    let mut others = limits.least.bag1.max(share(floor));
    let mut looked_at = 0;
    for (limit, known) in &order {
        let last = found.get(limits.count - 1).map_or(0., |f| f.double.either);
        if *limit <= last.max(others) {
            others = others.max(*limit);
            break;
        }
        looked_at += 1;
        log(format!("form {looked_at}: at most {:.2} %, last place {:.2} %", limit * 100., last * 100.));
        match count(movement, boards, &places, &known.form, last.max(others), floor) {
            Ok(counted) => {
                found.push(counted);
                found.sort_by(|a, b| b.double.either.total_cmp(&a.double.either));
                if found.len() > limits.count {
                    others = others.max(found.pop().unwrap().double.either);
                }
            }
            Err(limit) => others = others.max(limit),
        }
    }
    log(format!("{looked_at} forms counted with every branch"));
    // the other rates of those that are left need far more boards
    let found = found.into_iter().map(|f| f.finish(movement, boards)).collect();
    (found, others)
}

/// Every order of bag 2 without a branch from the covers counts as the floor.
fn upper_limit(movement: &Movement, known: &FormCovers, targets: &[Target], floor: u32) -> f64 {
    let mut best = vec![floor; ORDERS as usize];
    let base = known.form.filled();
    let mut branches: Vec<_> = known.branches.iter().map(|(target, _, branch)| (targets[*target].rate, branch)).collect();
    branches.sort_unstable_by(|a, b| b.cmp(a));
    branches.dedup();
    let mut ways = Ways::default();
    for (rate, branch) in branches {
        for i in Stack::new(movement, base, &branch.pieces, Some(branch.row)).sharing(&mut ways).orders(Some(known.form.held)).iter() {
            best[i] = best[i].max(rate);
        }
    }
    share(known.share) * mean(&best)
}

fn mean(orders: &[u32]) -> f64 {
    orders.iter().map(|&n| n as u64).sum::<u64>() as f64 / (ORDERS as f64).powi(2)
}

/// One orientation of a form with all its branches.
struct Side {
    form: Form,
    branches: Vec<Ending>,
    /// Per branch the orders of bag 2 that can take it, once they are needed.
    orders: Vec<Option<Orders>>,
    /// Per order of bag 2 the best rate with a double, and the branch.
    best: Vec<(u32, u32)>,
}

const NONE: u32 = u32::MAX;

impl Side {
    fn new(movement: &Movement, boards: &Boards, form: Form, mut branches: Vec<Ending>) -> Side {
        branches.par_sort_unstable_by(|a, b| a.branch.cmp(&b.branch));
        let mut side = Side { orders: vec![None; branches.len()], form, branches, best: vec![(0, NONE); ORDERS as usize] };
        let known: Vec<(usize, u32)> = side.branches.iter().enumerate().filter_map(|(i, b)| Some((i, boards.table.get(b.board, b.held)?.double))).collect();
        side.play(movement, known.iter().map(|k| k.0).collect());
        known.into_iter().for_each(|(i, rate)| side.take(i, rate));
        side
    }

    /// Works out the orders of these branches.
    fn play(&mut self, movement: &Movement, wanted: Vec<usize>) {
        let done: Vec<(usize, Orders)> = wanted
            .into_par_iter()
            .with_min_len(512)
            .filter(|&i| self.orders[i].is_none())
            .map_init(Ways::default, |ways, i| (i, self.branches[i].orders(movement, &self.form, ways)))
            .collect();
        done.into_iter().for_each(|(i, orders)| self.orders[i] = Some(orders));
    }

    fn orders(&self, i: usize) -> &Orders {
        self.orders[i].as_ref().expect("worked out before")
    }

    fn mean(&self) -> f64 {
        mean(&self.best.iter().map(|b| b.0).collect::<Vec<_>>())
    }

    fn take(&mut self, index: usize, rate: u32) {
        let orders = self.orders[index].as_ref().expect("worked out before");
        for i in orders.iter() {
            if rate > self.best[i].0 {
                self.best[i] = (rate, index as u32);
            }
        }
    }
}

struct Counted {
    sides: [Side; 2],
    bag1: Three,
    double: Three,
}

/// The rate of a form, or an upper limit if that is not above `least`.
fn count(movement: &Movement, boards: &Boards, places: &[Vec<Put>; 7], form: &Form, least: f64, floor: u32) -> Result<Counted, f64> {
    let bag1 = Three::of(&form.shares(movement), ORDERS as f64);
    let branches = all_branches(movement, places, form);
    let mirrored = branches.par_iter().map(Ending::mirrored).collect();
    let mut sides = [Side::new(movement, boards, form.clone(), branches), Side::new(movement, boards, form.mirrored(), mirrored)];
    // the boards that are not in the table are below its limit
    let limits = [0, 1].map(|s: usize| mean(&sides[s].best.iter().map(|b| b.0.max(floor)).collect::<Vec<_>>()));
    let limit = bag1.times(limits[0], limits[1]).either;
    if limit <= least {
        return Err(limit);
    }
    for side in &mut sides {
        let mut open = Orders::default();
        (0..ORDERS as usize).filter(|&i| side.best[i].1 == NONE).for_each(|i| open.insert(i));
        if open.is_empty() {
            continue;
        }
        side.play(movement, (0..side.branches.len()).collect());
        let rates: Vec<(usize, u32)> = (0..side.branches.len())
            .into_par_iter()
            .with_max_len(4)
            .filter(|&i| side.orders(i).meets(&open))
            .map(|i| (i, boards.rates(side.branches[i].board, side.branches[i].held).double))
            .collect();
        for (i, rate) in rates {
            side.take(i, rate);
        }
    }
    let double = bag1.times(sides[0].mean(), sides[1].mean());
    Ok(Counted { sides, bag1, double })
}

impl Counted {
    fn finish(mut self, movement: &Movement, boards: &Boards) -> RankedForm {
        let mut any = [0.; 2];
        for (any, side) in any.iter_mut().zip(&mut self.sides) {
            side.play(movement, (0..side.branches.len()).collect());
            let rates: Vec<u32> = (0..side.branches.len())
                .into_par_iter()
                .with_max_len(4)
                .map(|i| if side.orders(i).is_empty() { 0 } else { boards.any(side.branches[i].board, side.branches[i].held) })
                .collect();
            let mut best = vec![0; ORDERS as usize];
            for (i, rate) in rates.into_iter().enumerate() {
                side.orders(i).iter().for_each(|k| best[k] = rate.max(best[k]));
            }
            *any = mean(&best);
        }
        let side = &self.sides[0];
        let mut used: FxHashMap<u32, u32> = FxHashMap::default();
        side.best.iter().filter(|b| b.0 > 0).for_each(|b| *used.entry(b.1).or_default() += 1);
        let mut used: Vec<(u32, u32)> = used.into_iter().map(|(branch, n)| (n, branch)).collect();
        used.sort_unstable_by_key(|&(n, branch)| (std::cmp::Reverse(n), branch));
        let branches = used
            .iter()
            .map(|&(n, i)| {
                let (b, possible) = (&side.branches[i as usize], side.orders(i as usize).len());
                RankedBranch { shape: super::forms::joined(&side.form, &b.branch), held: b.held, best: share(n), possible: share(possible), rates: boards.rates(b.board, b.held) }
            })
            .collect();
        let bag2 = side.best.iter().filter(|b| b.0 > 0).count() as u32;
        RankedForm { form: side.form.clone(), bag1: self.bag1, double: self.double, any: self.bag1.times(any[0], any[1]), bag2: share(bag2), branches }
    }
}
