//! Which orders of the bags put fixed pieces down, with real moves, kicks and hold.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::field::{Columns, Grid};
use crate::piece::{Piece, Placement};
use crate::reach::{Movement, TSpin};

use super::{HEIGHT, ORDERS, Put, Shape, triple_rows};

const EMPTY: u8 = 7;

/// A set of the 5040 orders of a bag. Orders are counted by their first piece, then their second, ...
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Orders(Box<[u64; ORDERS.div_ceil(64) as usize]>);

impl Default for Orders {
    fn default() -> Self {
        Orders(Box::new([0; ORDERS.div_ceil(64) as usize]))
    }
}

impl Orders {
    pub fn insert(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }

    pub fn contains(&self, i: usize) -> bool {
        self.0[i / 64] >> (i % 64) & 1 != 0
    }

    pub fn len(&self) -> u32 {
        self.0.iter().map(|w| w.count_ones()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|&w| w == 0)
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(i, &word)| {
            std::iter::successors(Some(word), |w| Some(w & (w - 1))).take_while(|&w| w != 0).map(move |w| i * 64 + w.trailing_zeros() as usize)
        })
    }

    pub fn union_with(&mut self, other: &Orders) {
        self.0.iter_mut().zip(other.0.iter()).for_each(|(a, b)| *a |= b);
    }

    pub fn meets(&self, other: &Orders) -> bool {
        self.0.iter().zip(other.0.iter()).any(|(a, b)| a & b != 0)
    }
}

/// What was found out about single moves, for many stacks with pieces in common: field, triple
/// (none; its row, and whether this piece makes it or it is made), piece.
pub type Ways = FxHashMap<(Grid, u8, Placement), bool>;

/// Pieces to be put down on a field (at most sixteen, no more than two of a type).
pub struct Stack<'a> {
    movement: &'a Movement,
    base: Grid,
    pieces: &'a [Put],
    /// The first piece makes a triple in the rows from this one up.
    triple: Option<usize>,
    can: FxHashMap<(u16, u8), bool>,
    shared: Option<&'a mut Ways>,
    /// By placed pieces and hold: where in `sets` the orders of the pieces to come that finish it are.
    finishing: FxHashMap<(u16, u8), u32>,
    sets: Vec<u64>,
}

/// No order at all.
const NONE: u32 = u32::MAX;

/// Orders of n pieces, and the words for one bit each.
const fn factorial(n: usize) -> usize {
    if n < 2 { 1 } else { n * factorial(n - 1) }
}

fn words(n: usize) -> usize {
    factorial(n).div_ceil(64)
}

fn or_at(to: &mut [u64], at: usize, from: &[u64]) {
    let (word, shift) = (at / 64, at % 64);
    for (i, &w) in from.iter().enumerate().filter(|(_, w)| **w != 0) {
        to[word + i] |= w << shift;
        if shift > 0 && w >> (64 - shift) != 0 {
            to[word + i + 1] |= w >> (64 - shift);
        }
    }
}

impl<'a> Stack<'a> {
    pub fn new(movement: &'a Movement, base: Grid, pieces: &'a [Put], triple: Option<usize>) -> Stack<'a> {
        Stack { movement, base, pieces, triple, can: FxHashMap::default(), shared: None, finishing: FxHashMap::default(), sets: Vec::new() }
    }

    /// Keeps what it finds out about moves for others.
    pub fn sharing(mut self, ways: &'a mut Ways) -> Stack<'a> {
        self.shared = Some(ways);
        self
    }

    fn all(&self) -> u16 {
        ((1u32 << self.pieces.len()) - 1) as u16
    }

    /// Whether piece `next` can go down once those of `placed` lie there.
    fn can(&mut self, placed: u16, next: usize) -> bool {
        if let Some(&can) = self.can.get(&(placed, next as u8)) {
            return can;
        }
        let grid = self.pieces.iter().enumerate().filter(|(i, _)| placed >> i & 1 != 0).fold(self.base, |g, (_, p)| g | p.cells);
        let turn = self.triple.map_or(0, |row| 1 + row as u8 * 3 + if placed & 1 != 0 { 2 } else { (next == 0) as u8 });
        let key = (grid, turn, self.pieces[next].at);
        let can = match self.shared.as_ref().and_then(|s| s.get(&key)) {
            Some(&can) => can,
            None => {
                let can = self.fits(grid, placed, next);
                if let Some(shared) = &mut self.shared {
                    shared.insert(key, can);
                }
                can
            }
        };
        self.can.insert((placed, next as u8), can);
        can
    }

    /// Where the piece lies on the field of that moment: after the triple everything above is lower.
    fn place(&self, placed: u16, next: usize) -> Placement {
        let put = &self.pieces[next];
        let fallen = self.triple.is_some_and(|row| placed & 1 != 0 && put.lowest_row() > row);
        Placement { y: put.at.y - if fallen { 3 } else { 0 }, ..put.at }
    }

    fn fits(&self, grid: Grid, placed: u16, next: usize) -> bool {
        let put = &self.pieces[next];
        let mut cleared = 0;
        if let Some(row) = self.triple.filter(|_| placed & 1 != 0) {
            if put.cells & triple_rows(row) != 0 {
                return false;
            }
            cleared = 7 << row;
        }
        let at = self.place(placed, next);
        let columns = Columns::from_grid(grid, HEIGHT, cleared);
        let mut map = None;
        if !Movement::on_ground(&columns, &at) || !self.movement.reachable(&columns, &at, HEIGHT, &mut map) {
            return false;
        }
        let Some(row) = self.triple.filter(|_| next == 0) else { return true };
        (grid | put.cells) & triple_rows(row) == triple_rows(row) && self.movement.tspin(&columns, &at, HEIGHT, &mut map) == TSpin::Regular
    }

    /// One order in which everything goes down whatever comes when, the triple as late as possible.
    pub fn build_order(&mut self) -> Option<Vec<Placement>> {
        let mut order = Vec::new();
        self.build_from(0, &mut Default::default(), &mut order).then_some(order)
    }

    fn build_from(&mut self, placed: u16, failed: &mut FxHashSet<u16>, order: &mut Vec<Placement>) -> bool {
        if placed == self.all() {
            return true;
        }
        for next in (0..self.pieces.len()).rev() {
            if placed >> next & 1 == 0 && !failed.contains(&(placed | 1 << next)) && self.can(placed, next) {
                order.push(self.place(placed, next));
                if self.build_from(placed | 1 << next, failed, order) {
                    return true;
                }
                order.pop();
            }
        }
        failed.insert(placed);
        false
    }

    /// What may lie there after `piece` is drawn: placed pieces and the one in hold.
    fn draw(&mut self, (placed, hold): (u16, u8), piece: u8, out: &mut Vec<(u16, u8)>) {
        if hold == EMPTY {
            out.push((placed, piece));
        }
        for (down, stays) in [(piece, hold), (hold, piece)] {
            for i in 0..self.pieces.len() {
                if self.pieces[i].kind() == down as usize && placed >> i & 1 == 0 && self.can(placed, i) {
                    out.push((placed | 1 << i, stays));
                }
            }
        }
    }

    /// After the last piece of the last bag: all is down, or the held one is what is missing and fits.
    fn done(&mut self, (placed, hold): (u16, u8)) -> bool {
        let left = self.all() & !placed;
        let last = left.trailing_zeros() as usize;
        left == 0 || left.count_ones() == 1 && self.pieces[last].kind() == hold as usize && self.can(placed, last)
    }

    /// The orders of one bag that put everything down, `hold` being held before. A piece more than
    /// there are places stays in hold.
    pub fn orders(&mut self, hold: Option<Piece>) -> Orders {
        // most stacks that are asked for cannot be built whatever comes when
        if !self.build_from(0, &mut Default::default(), &mut Vec::new()) {
            return Orders::default();
        }
        let at = self.finish((0, hold.map_or(EMPTY, |p| p as u8)), 127);
        self.set(at)
    }

    fn set(&self, at: u32) -> Orders {
        let mut out = Orders::default();
        if at != NONE {
            out.0.copy_from_slice(&self.sets[at as usize..][..words(7)]);
        }
        out
    }

    /// The orders of the pieces to come (all of them are the last ones) that finish it from this
    /// state. Worked out once for each state: the ways to come here do not matter.
    fn finish(&mut self, state: (u16, u8), to_come: u8) -> u32 {
        if let Some(&at) = self.finishing.get(&state) {
            return at;
        }
        let n = to_come.count_ones() as usize;
        let mut set = [0u64; ORDERS.div_ceil(64) as usize];
        if n == 0 {
            set[0] = self.done(state) as u64;
        } else {
            let mut next = Vec::new();
            for (i, piece) in (0..7u8).filter(|p| to_come >> p & 1 != 0).enumerate() {
                next.clear();
                self.draw(state, piece, &mut next);
                for &after in &next {
                    let at = self.finish(after, to_come & !(1 << piece));
                    if at != NONE {
                        or_at(&mut set, i * factorial(n - 1), &self.sets[at as usize..][..words(n - 1)]);
                    }
                }
            }
        }
        let set = &set[..words(n)];
        let at = if set.iter().all(|&w| w == 0) {
            NONE
        } else {
            self.sets.extend_from_slice(set);
            (self.sets.len() - set.len()) as u32
        };
        self.finishing.insert(state, at);
        at
    }
}

/// How many orders work as drawn, as the mirror image, and either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shares {
    pub drawn: u64,
    pub mirrored: u64,
    pub either: u64,
}

/// Of the 5040 x 5040 orders of two bags, those that build the shape with its triple. With thirteen
/// pieces the fourteenth stays in hold.
pub fn setup_orders(movement: &Movement, shape: &Shape) -> Shares {
    let mirror = shape.mirrored();
    let mut stacks = [shape, &mirror].map(|s| Stack::new(movement, 0, &s.pieces, Some(s.row)));
    let mut known: FxHashMap<State, bool> = FxHashMap::default();
    let start: Vec<State> = (0..2).map(|o| (o, 0, EMPTY)).filter(|&s| alive(&mut stacks, &mut known, s, 127)).collect();
    if start.is_empty() {
        return Shares::default();
    }
    // bag 1: sets of states, by the pieces drawn, each with the number of orders that lead there
    let mut sets: Vec<FxHashMap<Vec<State>, u64>> = vec![Default::default(); 128];
    sets[0].insert(start, 1);
    for drawn in 0..127u8 {
        for (states, n) in std::mem::take(&mut sets[drawn as usize]) {
            for piece in (0..7u8).filter(|p| drawn >> p & 1 == 0) {
                let after = drawn | 1 << piece;
                let mut next = Vec::new();
                for &(o, placed, hold) in &states {
                    let mut out = Vec::new();
                    stacks[o as usize].draw((placed, hold), piece, &mut out);
                    next.extend(out.into_iter().map(|(placed, hold)| (o, placed, hold)));
                }
                next.sort_unstable();
                next.dedup();
                next.retain(|&s| alive(&mut stacks, &mut known, s, !after & 127));
                if !next.is_empty() {
                    *sets[after as usize].entry(next).or_default() += n;
                }
            }
        }
    }
    // bag 2: the orders that finish any of them
    let mut shares = Shares::default();
    for (states, n) in &sets[127] {
        let mut orders = [Orders::default(), Orders::default()];
        for &(o, placed, hold) in states {
            let stack = &mut stacks[o as usize];
            let at = stack.finish((placed, hold), 127);
            orders[o as usize].union_with(&stack.set(at));
        }
        let [mut drawn, mirrored] = orders;
        shares.drawn += n * drawn.len() as u64;
        shares.mirrored += n * mirrored.len() as u64;
        drawn.union_with(&mirrored);
        shares.either += n * drawn.len() as u64;
    }
    shares
}

/// Orientation, placed pieces, hold.
type State = (u8, u16, u8);

/// Whether a state in bag 1 can still end well.
fn alive(stacks: &mut [Stack; 2], known: &mut FxHashMap<State, bool>, state: State, to_come: u8) -> bool {
    if let Some(&alive) = known.get(&state) {
        return alive;
    }
    let (o, placed, hold) = state;
    let found = if to_come == 0 {
        stacks[o as usize].finish((placed, hold), 127) != NONE
    } else {
        (0..7u8).filter(|p| to_come >> p & 1 != 0).any(|piece| {
            let mut next = Vec::new();
            stacks[o as usize].draw((placed, hold), piece, &mut next);
            next.into_iter().any(|(placed, hold)| alive(stacks, known, (o, placed, hold), to_come & !(1 << piece)))
        })
    };
    known.insert(state, found);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opener::forms::Form;
    use crate::opener::samples::*;

    #[test]
    fn setups_of_two_bags() {
        let movement = srs();
        let share = |n: u64| (n as f64 / (ORDERS as f64).powi(2) * 1e4).round() / 100.;
        for (fumen, one, either) in [(BEST_SHAPE, 60.83, 85.87), (STACKING_C, 58.44, 79.56)] {
            let shares = setup_orders(&movement, &shape(fumen));
            assert_eq!([shares.drawn, shares.mirrored, shares.either].map(share), [one, one, either]);
        }
    }

    #[test]
    fn bag_one_always_works() {
        let form = form(STACKING_BAG1, Piece::L);
        assert_eq!(form.shares(&srs()), Shares { drawn: 3360, mirrored: 3360, either: 5040 });
        // the same pieces from the mirror image of the mirror image
        assert_eq!(form.mirrored().mirrored(), form);
    }

    #[test]
    fn bag_two_after_the_form() {
        let movement = srs();
        let (all, form): (_, Form) = (shape(STACKING_C), form(STACKING_BAG1, Piece::L));
        let rest: Vec<Put> = all.pieces.iter().filter(|p| !form.pieces.contains(p)).copied().collect();
        assert_eq!((rest.len(), rest[0]), (8, all.pieces[0]));
        assert_eq!(Stack::new(&movement, form.filled(), &rest, Some(all.row)).orders(Some(Piece::L)).len(), 3360);
    }

    #[test]
    fn build_order_ends_with_the_triple() {
        let all = shape(STACKING_C);
        let order = Stack::new(&srs(), 0, &all.pieces, Some(all.row)).build_order().unwrap();
        assert_eq!((order.len(), order[13]), (14, all.pieces[0].at));
    }

    #[test]
    fn sets_of_orders() {
        let (mut a, mut b) = (Orders::default(), Orders::default());
        [0, 63, 64, 5039].iter().for_each(|&i| a.insert(i));
        b.insert(1);
        assert!(!a.meets(&b) && b.contains(1) && !b.contains(0));
        assert_eq!(a.iter().collect::<Vec<_>>(), [0, 63, 64, 5039]);
        b.union_with(&a);
        assert_eq!((b.len(), b.meets(&a)), (5, true));
    }
}
