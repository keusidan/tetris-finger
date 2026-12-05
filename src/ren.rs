//! The `ren` command: placements that keep a combo (REN) going as long as possible.

use crate::field::Columns;
use crate::piece::{Piece, Placement};
use crate::reach::Movement;
use rustc_hash::FxHashSet;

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
    /// Most line clears in a row.
    pub clears: usize,
    /// Every sequence that cannot go on (or reaches the last piece), most REN first.
    pub solutions: Vec<RenSolution>,
    pub truncated: bool,
}

/// A state after some clears: the field, the held piece and how it was reached.
struct Node {
    field: Columns,
    hold: u8,
    history: Vec<Placement>,
}

/// Places `piece` everywhere it clears a line. Returns `true` when it clears nowhere.
/// Like solution-finder, a state reached by several routes is kept once per depth (the first
/// route), except on the last piece, where every clearing placement is a result.
#[allow(clippy::too_many_arguments)]
fn step(
    request: &RenRequest,
    node: &Node,
    piece: Piece,
    next_hold: u8,
    is_last: bool,
    seen: &mut FxHashSet<(u8, Columns)>,
    next: &mut Vec<Node>,
    results: &mut Vec<Node>,
) -> bool {
    let mut terminated = true;
    let height = node.field.height().max(1);
    for placement in request.movement.locked_placements(&node.field, piece, height) {
        let mut field = node.field;
        field.put(&placement);
        if field.clear_lines() == 0 {
            continue;
        }
        terminated = false;
        let mut history = node.history.clone();
        history.push(placement);
        let child = Node { field, hold: next_hold, history };
        if is_last {
            results.push(child);
        } else if seen.insert((next_hold, field)) {
            next.push(child);
        }
    }
    terminated
}

pub fn run(request: &RenRequest) -> RenResult {
    let n = request.pieces.len();
    if n == 0 {
        return RenResult { clears: 0, solutions: Vec::new(), truncated: false };
    }
    let mut field = request.field;
    field.clear_lines();
    let first_hold = if request.use_hold { request.pieces[0] as u8 } else { NO_HOLD };
    let mut level = vec![Node { field, hold: first_hold, history: Vec::new() }];
    let mut results: Vec<Node> = Vec::new();
    let depths = if request.use_hold { 1..=n } else { 0..=n - 1 };
    for depth in depths {
        let is_last = depth == n - 1 + usize::from(request.use_hold);
        let mut next = Vec::new();
        let mut seen = FxHashSet::default();
        for node in &level {
            let terminated = if !request.use_hold {
                step(request, node, request.pieces[depth], NO_HOLD, is_last, &mut seen, &mut next, &mut results)
            } else if depth < n {
                let drawn = request.pieces[depth];
                let hold = Piece::from_index(node.hold as usize);
                let mut t = step(request, node, drawn, node.hold, is_last, &mut seen, &mut next, &mut results);
                if drawn != hold {
                    t &= step(request, node, hold, drawn as u8, is_last, &mut seen, &mut next, &mut results);
                }
                t
            } else {
                step(request, node, Piece::from_index(node.hold as usize), NO_HOLD, is_last, &mut seen, &mut next, &mut results)
            };
            if terminated {
                results.push(Node { field: node.field, hold: node.hold, history: node.history.clone() });
            }
        }
        level = next;
    }
    let mut solutions: Vec<RenSolution> = results
        .into_iter()
        .filter(|node| !node.history.is_empty())
        .map(|node| RenSolution { operations: node.history })
        .collect();
    solutions.sort_by_key(|s| std::cmp::Reverse(s.operations.len()));
    let clears = solutions.first().map_or(0, |s| s.operations.len());
    let truncated = solutions.len() > request.max_solutions;
    solutions.truncate(request.max_solutions);
    RenResult { clears, solutions, truncated }
}
