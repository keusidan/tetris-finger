//! Openers of two bags that end in a T-spin triple, then a T-spin double and a perfect clear with
//! the third bag: `path -p '*p7*p7*p7' --tst --tsd`.
//!
//! The field is empty and eight rows high. Fourteen pieces go down in bags 1 and 2, the last of
//! them the T of the triple (or thirteen, and one more is held into bag 3). What lies there after
//! the triple is a board of five rows; the double and the perfect clear are played on it with bag 3.
//!
//! * [`levels`] — every board of five rows whose rate (double and perfect clear) is high enough,
//!   worked out backwards from the empty board
//! * [`rates`] — the exact rates of one board
//! * [`table`] — both together, and the copy stored in the program
//! * [`bound`] — quick upper bounds of how often a set of pieces can be stacked
//! * [`cover`] — every way to stack the boards together with the rows of the triple
//! * [`play`] — which orders of the bags really work, with moves, kicks and hold
//! * [`forms`] — what lies there after bag 1, with every way to go on in bag 2
//! * [`search`] — the two rankings

pub mod bound;
pub mod cover;
pub mod forms;
pub mod levels;
pub mod play;
pub mod rates;
pub mod search;
pub mod table;

use crate::field::{Grid, WIDTH, bit};
use crate::piece::{Piece, Placement};

/// Rows of the perfect clear.
pub const HEIGHT: usize = 8;
/// Rows left after the triple.
pub const AFTER: usize = HEIGHT - 3;
/// Orders of a bag.
pub const ORDERS: u32 = 5040;

/// A piece in its place on the field without line clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Put {
    pub at: Placement,
    pub cells: Grid,
}

impl Put {
    pub fn new(at: Placement) -> Put {
        Put { at, cells: at.cells().iter().fold(0, |g, &(x, y)| g | bit(x as usize, y as usize)) }
    }

    /// The piece on these cells, with its canonical rotation.
    pub fn from_cells(piece: Piece, cells: &[(i8, i8)]) -> Option<Put> {
        let mut cells = cells.to_vec();
        cells.sort_unstable();
        let (left, low) = (cells.iter().map(|c| c.0).min()?, cells.iter().map(|c| c.1).min()?);
        piece.canonical_rotations().iter().find_map(|&rotation| {
            let shape = crate::piece::shape(piece, rotation);
            let at = Placement { piece, rotation, x: left - shape.min_x, y: low - shape.min_y };
            let mut own = at.cells();
            own.sort_unstable();
            (own[..] == cells[..]).then(|| Put::new(at))
        })
    }

    pub fn mirrored(&self) -> Put {
        let cells = self.at.cells().map(|(x, y)| (WIDTH as i8 - 1 - x, y));
        Put::from_cells(self.at.piece.mirrored(), &cells).expect("a mirrored piece is a piece")
    }

    pub fn kind(&self) -> usize {
        self.at.piece.index()
    }

    pub fn lowest_row(&self) -> usize {
        self.cells.trailing_zeros() as usize / WIDTH
    }
}

/// Every place inside the lowest `height` rows, by piece.
pub fn all_places(height: usize) -> [Vec<Put>; 7] {
    let inside = |p: &Placement| p.cells().iter().all(|&(x, y)| (0..WIDTH as i8).contains(&x) && (0..height as i8).contains(&y));
    Piece::ALL.map(|piece| {
        let mut places = Vec::new();
        for &rotation in piece.canonical_rotations() {
            for x in 0..WIDTH as i8 {
                places.extend((0..height as i8).map(|y| Placement { piece, rotation, x, y }).filter(inside).map(Put::new));
            }
        }
        places
    })
}

/// The three rows of a triple whose lowest one is `row`.
pub fn triple_rows(row: usize) -> Grid {
    crate::field::area_mask(3) << (row * WIDTH)
}

/// The T of a triple in the rows from `row` up: upright in column `x`, its nose to the right or left.
pub fn triple_t(x: i8, row: usize, nose_right: bool) -> Option<Put> {
    let (y, nose) = (row as i8, if nose_right { x + 1 } else { x - 1 });
    let cells = [(x, y), (x, y + 1), (x, y + 2), (nose, y + 1)];
    cells.iter().all(|c| (0..WIDTH as i8).contains(&c.0)).then(|| Put::from_cells(Piece::T, &cells)).flatten()
}

/// A board once the triple has cleared the rows from `row` up, and the way back.
pub fn after_triple(field: Grid, row: usize) -> Grid {
    let low = row * WIDTH;
    field & ((1 << low) - 1) | (field >> (low + 3 * WIDTH)) << low
}

pub fn before_triple(board: Grid, row: usize) -> Grid {
    let low = row * WIDTH;
    board & ((1 << low) - 1) | (board >> low) << (low + 3 * WIDTH)
}

pub fn mirrored_grid(grid: Grid, height: usize) -> Grid {
    (0..height * WIDTH).filter(|i| grid >> i & 1 != 0).fold(0, |g, i| g | bit(WIDTH - 1 - i % WIDTH, i / WIDTH))
}

/// Pieces and the row of the triple; the T of the triple comes first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub pieces: Vec<Put>,
    pub row: usize,
}

impl Shape {
    pub fn mirrored(&self) -> Shape {
        Shape { pieces: self.pieces.iter().map(Put::mirrored).collect(), row: self.row }
    }

    pub fn filled(&self) -> Grid {
        self.pieces.iter().fold(0, |g, p| g | p.cells)
    }

    /// What is left after the triple.
    pub fn board(&self) -> Grid {
        after_triple(self.filled(), self.row)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::*;
    use crate::kicks::RotationSystem;
    use crate::reach::{DropType, Movement};

    pub fn srs() -> Movement {
        Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap()
    }

    fn puts(fumen: &str) -> Vec<Put> {
        crate::fumen::decode(fumen).unwrap().iter().map(|page| Put::from_cells(page.op.unwrap().piece, &page.op.unwrap().placement().cells()).unwrap()).collect()
    }

    /// A shape from a fumen that ends with the triple.
    pub fn shape(fumen: &str) -> Shape {
        let mut pieces = puts(fumen);
        let t = pieces.pop().unwrap();
        pieces.insert(0, t);
        Shape { row: t.lowest_row(), pieces }
    }

    pub fn form(fumen: &str, held: Piece) -> forms::Form {
        forms::Form::new(puts(fumen), held)
    }

    /// Setup C of Mountainous Stacking 2, its bag 1, and the best shape by the setup of both bags.
    pub const STACKING_C: &str = "v115@vhNWPJZkB0rBTtB9sBflB5eBajBfbBKdB0hBOVBTRB?tlB";
    pub const STACKING_BAG1: &str = "v115@vhFZEJWvB0rBTtB9sBflB";
    pub const BEST_SHAPE: &str = "v115@vhNqKJ2uBUsBdtB5oBZgB/kBUiBubB/aBqdBTZBTPB?NmB";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_mirror_images() {
        let places = all_places(AFTER);
        assert_eq!(places.iter().map(Vec::len).sum::<usize>(), 563);
        for put in places.iter().flatten() {
            let mirror = put.mirrored();
            assert_eq!(mirror.cells, mirrored_grid(put.cells, AFTER));
            assert_eq!(mirror.mirrored(), *put);
        }
    }

    #[test]
    fn triple_and_back() {
        let t = triple_t(3, 1, true).unwrap();
        assert_eq!(t.cells & triple_rows(1), t.cells);
        assert!(triple_t(9, 1, true).is_none() && triple_t(0, 1, false).is_none());
        let board = 0b1100_0000_0110_0000_0111 | 1 << 45;
        assert_eq!(after_triple(before_triple(board, 1) | triple_rows(1), 1), board);
    }
}
