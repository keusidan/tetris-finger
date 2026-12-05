//! The `ren` command: placements that keep a combo (REN) going as long as possible.

use crate::field::Columns;
use crate::piece::{Piece, Placement};
use crate::reach::Movement;
use rustc_hash::FxHashMap;

const NO_HOLD: u8 = 7;

pub struct RenRequest<'a> {
    pub field: Columns,
    pub pieces: Vec<Piece>,
    pub use_hold: bool,
    pub movement: &'a Movement,
    /// Stop listing after this many solutions.
    pub max_solutions: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RenSolution {
    /// Placements (coordinates of the field at that moment), each one clearing lines.
    pub operations: Vec<Placement>,
}

impl RenSolution {
    /// solution-finder counts the first clear as 0 REN.
    pub fn ren(&self) -> usize {
        self.operations.len().saturating_sub(1)
    }
}

pub struct RenResult {
    pub clears: usize,
    pub solutions: Vec<RenSolution>,
    pub truncated: bool,
}

/// A move: which piece is placed, where, and the resulting state.
struct Move {
    placement: Placement,
    next_field: Columns,
    next_index: usize,
    next_hold: u8,
}

struct Search<'a> {
    request: &'a RenRequest<'a>,
    memo: FxHashMap<(Columns, u8, u8), u8>,
}

impl Search<'_> {
    fn moves(&self, field: &Columns, index: usize, hold: u8) -> Vec<Move> {
        let pieces = &self.request.pieces;
        let mut out = Vec::new();
        let Some(&current) = pieces.get(index) else {
            // Sequence exhausted: the held piece can still be placed.
            if hold != NO_HOLD && self.request.use_hold {
                self.place(field, Piece::from_index(hold as usize), index, NO_HOLD, &mut out);
            }
            return out;
        };
        self.place(field, current, index + 1, hold, &mut out);
        if self.request.use_hold {
            if hold == NO_HOLD {
                if let Some(&next) = pieces.get(index + 1) {
                    self.place(field, next, index + 2, current as u8, &mut out);
                }
            } else if hold != current as u8 {
                self.place(field, Piece::from_index(hold as usize), index + 1, current as u8, &mut out);
            }
        }
        out
    }

    fn place(&self, field: &Columns, piece: Piece, next_index: usize, next_hold: u8, out: &mut Vec<Move>) {
        let height = field.height().max(1);
        for placement in self.request.movement.locked_placements(field, piece, height) {
            let mut next = *field;
            next.put(&placement);
            if next.clear_lines() == 0 {
                continue;
            }
            out.push(Move { placement, next_field: next, next_index, next_hold });
        }
    }

    /// Most consecutive clears from this state.
    fn best(&mut self, field: &Columns, index: usize, hold: u8) -> u8 {
        let key = (*field, index as u8, hold);
        if let Some(&v) = self.memo.get(&key) {
            return v;
        }
        let mut best = 0;
        for m in self.moves(field, index, hold) {
            best = best.max(1 + self.best(&m.next_field, m.next_index, m.next_hold));
        }
        self.memo.insert(key, best);
        best
    }

    fn collect(&mut self, field: &Columns, index: usize, hold: u8, path: &mut Vec<Placement>, out: &mut Vec<RenSolution>, truncated: &mut bool) {
        let target = self.best(field, index, hold);
        if target == 0 {
            out.push(RenSolution { operations: path.clone() });
            return;
        }
        for m in self.moves(field, index, hold) {
            if out.len() >= self.request.max_solutions {
                *truncated = true;
                return;
            }
            if 1 + self.best(&m.next_field, m.next_index, m.next_hold) != target {
                continue;
            }
            path.push(m.placement);
            self.collect(&m.next_field, m.next_index, m.next_hold, path, out, truncated);
            path.pop();
        }
    }
}

pub fn run(request: &RenRequest) -> RenResult {
    let mut search = Search { request, memo: FxHashMap::default() };
    let clears = search.best(&request.field, 0, NO_HOLD) as usize;
    let mut solutions = Vec::new();
    let mut truncated = false;
    if clears > 0 {
        search.collect(&request.field, 0, NO_HOLD, &mut Vec::new(), &mut solutions, &mut truncated);
    }
    solutions.sort();
    solutions.dedup();
    RenResult { clears, solutions, truncated }
}
