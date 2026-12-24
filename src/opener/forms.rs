//! Forms: what lies there after bag 1 (six pieces and the one in hold), and the ways to go on.

use std::sync::Mutex;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::field::{Columns, Grid, WIDTH, full_rows};
use crate::piece::Piece;
use crate::reach::Movement;

use super::bound::MIRROR;
use super::cover::Cover;
use super::play::{Orders, Shares, Stack, Ways};
use super::{AFTER, HEIGHT, Put, Shape, after_triple, mirrored_grid, triple_rows, triple_t};

/// Six pieces of bag 1 in a fixed order, and the seventh, which is held.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Form {
    pub pieces: Vec<Put>,
    pub held: Piece,
}

impl Form {
    pub fn new(mut pieces: Vec<Put>, held: Piece) -> Form {
        pieces.sort_unstable();
        Form { pieces, held }
    }

    pub fn mirrored(&self) -> Form {
        Form::new(self.pieces.iter().map(Put::mirrored).collect(), self.held.mirrored())
    }

    pub fn filled(&self) -> Grid {
        self.pieces.iter().fold(0, |g, p| g | p.cells)
    }

    /// Orders of bag 1 that end in it.
    pub fn shares(&self, movement: &Movement) -> Shares {
        let mirror = self.mirrored();
        let [mut drawn, mirrored] = [self, &mirror].map(|f| Stack::new(movement, 0, &f.pieces, None).orders(None));
        let (a, b) = (drawn.len(), mirrored.len());
        drawn.union_with(&mirrored);
        Shares { drawn: a as u64, mirrored: b as u64, either: drawn.len() as u64 }
    }

    /// The same as `shares().either`, or less than `least` if that is so. All six are of different
    /// types, so what is placed follows from the drawn set and the held piece.
    fn quick_share(&self, movement: &Movement, least: u32) -> u32 {
        let rough = self.share_by_sets(None);
        if rough < least { rough } else { self.share_by_sets(Some(movement)) }
    }

    /// Without `movement` only what a piece rests on counts.
    fn share_by_sets(&self, movement: Option<&Movement>) -> u32 {
        let mirror = self.mirrored();
        let mut can = vec![[[false; 7]; 128]; 2];
        for (form, can) in [self, &mirror].iter().zip(&mut can) {
            for placed in 0..64usize {
                let down = |i: &usize| placed >> i & 1 != 0;
                let set = (0..6).filter(down).fold(0, |s, i| s | 1usize << form.pieces[i].kind());
                let grid = (0..6).filter(down).fold(0, |g, i| g | form.pieces[i].cells);
                for put in (0..6).filter(|i| !down(i)).map(|i| &form.pieces[i]) {
                    can[set][put.kind()] = (put.lowest_row() == 0 || put.cells >> WIDTH & grid != 0)
                        && movement.is_none_or(|m| {
                            let above = (1..HEIGHT).fold(0, |g, y| g | put.cells << (y * WIDTH));
                            above & grid & !put.cells == 0 || m.reachable(&Columns::from_grid(grid, HEIGHT, 0), &put.at, HEIGHT, &mut None)
                        });
                }
            }
        }
        // the held pieces that are possible, bit 7: none
        let step = |o: usize, set: usize, holds: u32, piece: usize| {
            let mut next = 0;
            if holds >> 7 & 1 != 0 {
                next |= 1 << piece | (can[o][set][piece] as u32) << 7;
            }
            for held in (0..7).filter(|h| holds >> h & 1 != 0) {
                let placed = set & !(1 << held);
                next |= (can[o][placed][piece] as u32) << held | (can[o][placed][held] as u32) << piece;
            }
            next
        };
        let mut states: Vec<Vec<((u32, u32), u32)>> = vec![Vec::new(); 128];
        states[0].push(((128, 128), 1));
        for set in 0..127usize {
            for ((drawn, mirrored), n) in std::mem::take(&mut states[set]) {
                for piece in (0..7).filter(|p| set >> p & 1 == 0) {
                    let next = (step(0, set, drawn, piece), step(1, set, mirrored, piece));
                    if next != (0, 0) {
                        let list = &mut states[set | 1 << piece];
                        match list.iter_mut().find(|s| s.0 == next) {
                            Some(s) => s.1 += n,
                            None => list.push((next, n)),
                        }
                    }
                }
            }
        }
        let held = self.held.index();
        states[127].iter().filter(|((a, b), _)| a >> held & 1 != 0 || b >> MIRROR[held] & 1 != 0).map(|(_, n)| n).sum()
    }
}

/// A way to go on after a form: the pieces of bag 2 with the T of the triple first.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Branch {
    pub row: usize,
    pub pieces: Vec<Put>,
}

/// A form with the branches known from covers: (index of the cover's target, branch).
pub struct FormCovers {
    pub form: Form,
    /// Orders of bag 1, either orientation.
    pub share: u32,
    pub branches: Vec<(usize, bool, Branch)>,
}

/// Every form that the covers can start from with at least `least` orders of bag 1, one of each
/// mirrored pair. The flag of a branch tells that it is the mirror image of the cover.
pub fn split_covers(movement: &Movement, covers: &[Cover], least: u32) -> Vec<FormCovers> {
    let shard_of = |f: &Form| f.pieces.iter().fold(0usize, |h, p| (h ^ p.cells as usize ^ (p.cells >> 40) as usize).wrapping_mul(0x9E37_79B9_7F4A_7C15)) >> 56;
    let shares: Vec<Mutex<FxHashMap<Form, u32>>> = (0..256).map(|_| Default::default()).collect();
    let forms: Vec<Mutex<FxHashMap<Form, Vec<(usize, bool, Branch)>>>> = (0..256).map(|_| Default::default()).collect();
    covers.par_iter().for_each(|cover| {
        let pieces = &cover.shape.pieces;
        for held in Piece::ALL {
            // the held one goes down in bag 2, or is the T of the triple itself
            if held != Piece::T && !pieces.iter().any(|p| p.at.piece == held) {
                continue;
            }
            let mut picks: Vec<Vec<usize>> = vec![vec![]];
            for piece in Piece::ALL.into_iter().filter(|&p| p != held) {
                let of_type: Vec<usize> = (1..pieces.len()).filter(|&i| pieces[i].at.piece == piece).collect();
                picks = picks.iter().flat_map(|pick| of_type.iter().map(move |&i| [pick.as_slice(), &[i]].concat())).collect();
            }
            for pick in picks {
                let form = Form::new(pick.iter().map(|&i| pieces[i]).collect(), held);
                if form.pieces.iter().all(|p| p.lowest_row() > 0) {
                    continue;
                }
                let mirror = form.mirrored();
                let flipped = mirror < form;
                let form = if flipped { mirror } else { form };
                let shard = shard_of(&form);
                let known = shares[shard].lock().unwrap().get(&form).copied();
                let share = known.unwrap_or_else(|| {
                    let share = form.quick_share(movement, least);
                    shares[shard].lock().unwrap().insert(form.clone(), share);
                    share
                });
                if share < least {
                    continue;
                }
                let mut rest: Vec<Put> = (0..pieces.len()).filter(|i| !pick.contains(i)).map(|i| if flipped { pieces[i].mirrored() } else { pieces[i] }).collect();
                rest[1..].sort_unstable();
                let branch = Branch { row: cover.shape.row, pieces: rest };
                forms[shard].lock().unwrap().entry(form).or_default().push((cover.target, flipped, branch));
            }
        }
    });
    forms
        .into_iter()
        .zip(shares)
        .flat_map(|(forms, shares)| {
            let shares = shares.into_inner().unwrap();
            forms.into_inner().unwrap().into_iter().map(move |(form, branches)| FormCovers { share: shares[&form], form, branches })
        })
        .collect()
}

/// A branch with what it leaves for bag 3.
pub struct Ending {
    pub branch: Branch,
    /// After the triple.
    pub board: Grid,
    /// What is held into bag 3.
    pub held: Option<Piece>,
}

impl Ending {
    pub fn mirrored(&self) -> Ending {
        let mut pieces: Vec<Put> = self.branch.pieces.iter().map(Put::mirrored).collect();
        pieces[1..].sort_unstable();
        Ending { branch: Branch { row: self.branch.row, pieces }, board: mirrored_grid(self.board, AFTER), held: self.held.map(Piece::mirrored) }
    }

    /// The orders of bag 2 that can take it.
    pub fn orders(&self, movement: &Movement, form: &Form, ways: &mut Ways) -> Orders {
        Stack::new(movement, form.filled(), &self.branch.pieces, Some(self.branch.row)).sharing(ways).orders(Some(form.held))
    }
}

/// Every branch of a form: all of bag 2 and the held piece go down, or all but one, with the
/// triple. Many of them cannot be built in any order. Those of the mirrored form are the mirror
/// images of these.
pub fn all_branches(movement: &Movement, places: &[Vec<Put>; 7], form: &Form) -> Vec<Ending> {
    let base = form.filled();
    // two of the held type, one of the others; one T makes the triple
    let mut counts = [1usize; 7];
    counts[form.held.index()] += 1;
    counts[Piece::T.index()] -= 1;
    let mut jobs = Vec::new();
    for row in 0..HEIGHT - 2 {
        for tee in (0..WIDTH as i8).flat_map(|x| [true, false].into_iter().filter_map(move |right| triple_t(x, row, right))) {
            if tee.cells & base == 0 {
                jobs.extend([0, 1].map(|spare| Fill { movement, places, base, row, tee, spare }));
            }
        }
    }
    jobs.par_iter()
        .with_max_len(1)
        .flat_map_iter(|fill| {
            let mut out = Vec::new();
            fill.slot_rows(&mut counts.clone(), &mut vec![fill.tee], &mut out);
            out
        })
        .collect()
}

/// Search for the pieces around one place of the triple; `spare` pieces are left over.
struct Fill<'a> {
    movement: &'a Movement,
    places: &'a [Vec<Put>; 7],
    base: Grid,
    row: usize,
    tee: Put,
    spare: usize,
}

impl Fill<'_> {
    fn filled(&self, chosen: &[Put]) -> Grid {
        chosen.iter().fold(self.base, |g, p| g | p.cells)
    }

    /// Pieces for the open cells of the triple's rows, the lowest cell first.
    fn slot_rows(&self, left: &mut [usize; 7], chosen: &mut Vec<Put>, out: &mut Vec<Ending>) {
        let filled = self.filled(chosen);
        let open = triple_rows(self.row) & !filled;
        if open == 0 {
            if full_rows(filled & !triple_rows(self.row), HEIGHT) == 0 && self.triple_possible(chosen) {
                self.others((0, 0), left, chosen, out);
            }
            return;
        }
        if open.count_ones() as usize > 4 * (left.iter().sum::<usize>() - self.spare) {
            return;
        }
        let cell = open & open.wrapping_neg();
        for kind in 0..7 {
            if left[kind] == 0 {
                continue;
            }
            left[kind] -= 1;
            for put in self.places[kind].iter().filter(|p| p.cells & cell != 0 && p.cells & filled == 0) {
                chosen.push(*put);
                self.slot_rows(left, chosen, out);
                chosen.pop();
            }
            left[kind] += 1;
        }
    }

    /// The other pieces anywhere, from `(type, place)` on. No further row may be full.
    fn others(&self, from: (usize, usize), left: &mut [usize; 7], chosen: &mut Vec<Put>, out: &mut Vec<Ending>) {
        let filled = self.filled(chosen);
        if left.iter().sum::<usize>() == self.spare {
            // every piece needs something to lie on
            if chosen.iter().all(|p| p.lowest_row() == 0 || p.cells >> WIDTH & !p.cells & filled != 0) {
                let held = (0..7).find(|&k| left[k] > 0).map(|k| Piece::ALL[k]);
                let board = after_triple(filled, self.row);
                if board >> (AFTER * WIDTH) == 0 {
                    let mut pieces = chosen.clone();
                    pieces[1..].sort_unstable();
                    out.push(Ending { branch: Branch { row: self.row, pieces }, board, held });
                }
            }
            return;
        }
        let slot = triple_rows(self.row);
        for kind in from.0..7 {
            if left[kind] == 0 {
                continue;
            }
            left[kind] -= 1;
            let first = if kind == from.0 { from.1 } else { 0 };
            for (i, put) in self.places[kind].iter().enumerate().skip(first) {
                if put.cells & (filled | slot) == 0 && full_rows((filled | put.cells) & !slot, HEIGHT) == 0 {
                    chosen.push(*put);
                    self.others((kind, i + 1), left, chosen, out);
                    chosen.pop();
                }
            }
            left[kind] += 1;
        }
    }

    /// Whether the pieces chosen for the rows of the triple can go down in some order until it is
    /// made (what lies above may come later or be held up by pieces still to choose), as drawn or
    /// mirrored. Only the kicks of the I piece are not symmetric.
    fn triple_possible(&self, chosen: &[Put]) -> bool {
        let mirror = || {
            let chosen: Vec<Put> = chosen.iter().map(Put::mirrored).collect();
            self.goes_down(mirrored_grid(self.base, HEIGHT), &chosen)
        };
        self.goes_down(self.base, chosen) || chosen.iter().any(|p| p.at.piece == Piece::I) && mirror()
    }

    fn goes_down(&self, base: Grid, chosen: &[Put]) -> bool {
        let n = chosen.len();
        let under = ((1 as Grid) << (self.row * WIDTH)) - 1;
        let (all, tee) = ((1usize << n) - 2, &chosen[0]);
        let mut seen = vec![false; 1 << n];
        let mut open = vec![0usize];
        while let Some(placed) = open.pop() {
            let grid = (1..n).filter(|i| placed >> i & 1 != 0).fold(base, |g, i| g | chosen[i].cells);
            let columns = Columns::from_grid(grid, HEIGHT, 0);
            if placed == all {
                let map = self.movement.loose_reach_map(&columns, Piece::T, HEIGHT);
                if tee.at.equivalents().any(|e| map.pos[e.rotation.index()][e.x as usize] >> e.y & 1 != 0) {
                    return true;
                }
            }
            for i in (1..n).filter(|i| placed >> i & 1 == 0) {
                let next = placed | 1 << i;
                if seen[next] {
                    continue;
                }
                let ground = Movement::on_ground(&columns, &chosen[i].at) || chosen[i].cells >> WIDTH & !grid & !tee.cells & under != 0;
                if ground && self.movement.reachable(&columns, &chosen[i].at, HEIGHT, &mut None) {
                    seen[next] = true;
                    open.push(next);
                }
            }
        }
        false
    }
}

/// The shape a form and one of its branches make together.
pub fn joined(form: &Form, branch: &Branch) -> Shape {
    Shape { pieces: [&branch.pieces[..], &form.pieces].concat(), row: branch.row }
}
