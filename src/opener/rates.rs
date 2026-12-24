//! Exact rates of a board over the orders of the bag to come.

use crate::field::{Columns, FieldDef, Grid, WIDTH, full_rows};
use crate::pattern::{CounterFilter, SeqDfa, Sequences, parse_patterns};
use crate::percent::{StackGraph, evaluate_serial};
use crate::piece::Piece;
use crate::reach::{Movement, TSpin};

use super::Put;

/// Orders of the bag (of 5040) with a perfect clear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Rates {
    /// With a regular T-spin double on the way.
    pub double: u32,
    /// With or without it.
    pub any: u32,
}

/// Rates for boards of one height with the same piece in hold when the bag begins.
pub struct Rater {
    height: usize,
    sequences: SeqDfa,
    counters: CounterFilter,
}

impl Rater {
    pub fn new(held: Option<Piece>, height: usize) -> Result<Rater, String> {
        let pattern = held.map_or("*p7".to_owned(), |h| format!("{},*p7", h.name()));
        let sequences = Sequences::new(parse_patterns([pattern.as_str()])?, 8);
        Ok(Rater { height, sequences: SeqDfa::new(&sequences), counters: CounterFilter::new(sequences.maximal_counters()) })
    }

    fn graph(&self, movement: &Movement, board: Grid) -> Result<StackGraph, String> {
        StackGraph::build(&FieldDef { height: self.height, grid: board }, movement, &self.counters, None)
    }

    fn count(&self, graph: &StackGraph) -> u32 {
        evaluate_serial(graph, &self.sequences, true).count_range(0, self.sequences.count[0]) as u32
    }

    /// Without looking at the double.
    pub fn any(&self, movement: &Movement, board: Grid) -> Result<u32, String> {
        Ok(self.count(&self.graph(movement, board)?))
    }

    pub fn rates(&self, movement: &Movement, board: Grid) -> Result<Rates, String> {
        let graph = self.graph(movement, board)?;
        let any = self.count(&graph);
        if any == 0 {
            return Ok(Rates::default());
        }
        // The same graph twice, before and after a double: only a double leads from one to the other.
        let nodes = graph.grids.len() as u32;
        let mut edges = Vec::new();
        for from in 0..nodes {
            for piece in 0..7u8 {
                for &to in graph.moves(from, piece) {
                    let double = piece == Piece::T as u8 && is_double(movement, graph.grids[from as usize], graph.grids[to as usize], self.height);
                    edges.push((from, piece, if double { to + nodes } else { to }));
                    edges.push((from + nodes, piece, to + nodes));
                }
            }
        }
        let twice = StackGraph::from_edges(2 * nodes as usize, graph.start, graph.full + nodes, edges);
        Ok(Rates { double: self.count(&twice), any })
    }
}

/// Whether the T that leads from one field to the other (cleared rows stay filled) is a regular T-spin double.
fn is_double(movement: &Movement, before: Grid, after: Grid, height: usize) -> bool {
    let (gone, full) = (full_rows(before, height), full_rows(after, height));
    if (full & !gone).count_ones() != 2 {
        return false;
    }
    let cells: Vec<(i8, i8)> = (0..height * WIDTH)
        .filter(|&i| (after & !before) >> i & 1 != 0)
        .map(|i| ((i % WIDTH) as i8, (i / WIDTH) as i8 - (gone & ((1 << (i / WIDTH)) - 1)).count_ones() as i8))
        .collect();
    let columns = Columns::from_grid(before, height, gone);
    Put::from_cells(Piece::T, &cells).is_some_and(|t| movement.tspin(&columns, &t.at, height, &mut None) == TSpin::Regular)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opener::samples::*;

    /// Counted before by playing all 5040 orders with real moves.
    #[test]
    fn known_boards() {
        let rater = Rater::new(None, 5).unwrap();
        for (fumen, double, any) in [(BEST_SHAPE, 3692, 4974), (STACKING_C, 3560, 4936)] {
            assert_eq!(rater.rates(&srs(), shape(fumen).board()).unwrap(), Rates { double, any });
        }
    }
}
