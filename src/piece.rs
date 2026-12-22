//! Pieces, rotations and their block shapes.
//!
//! Coordinates follow solution-finder: `x` grows to the right, `y` grows upwards,
//! and every shape contains its rotation axis `(0, 0)`.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Piece {
    T = 0,
    I = 1,
    L = 2,
    J = 3,
    S = 4,
    Z = 5,
    O = 6,
}

impl Piece {
    pub const ALL: [Piece; 7] = [Piece::T, Piece::I, Piece::L, Piece::J, Piece::S, Piece::Z, Piece::O];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_index(index: usize) -> Piece {
        Piece::ALL[index]
    }

    /// The piece seen in a mirror (left and right swapped).
    pub const fn mirrored(self) -> Piece {
        match self {
            Piece::L => Piece::J,
            Piece::J => Piece::L,
            Piece::S => Piece::Z,
            Piece::Z => Piece::S,
            other => other,
        }
    }

    pub const fn name(self) -> char {
        match self {
            Piece::T => 'T',
            Piece::I => 'I',
            Piece::L => 'L',
            Piece::J => 'J',
            Piece::S => 'S',
            Piece::Z => 'Z',
            Piece::O => 'O',
        }
    }

    pub fn from_char(c: char) -> Option<Piece> {
        match c.to_ascii_uppercase() {
            'T' => Some(Piece::T),
            'I' => Some(Piece::I),
            'L' => Some(Piece::L),
            'J' => Some(Piece::J),
            'S' => Some(Piece::S),
            'Z' => Some(Piece::Z),
            'O' => Some(Piece::O),
            _ => None,
        }
    }

    /// Rotations that solution-finder uses as the representative of each distinct cell set.
    pub const fn canonical_rotations(self) -> &'static [Rotation] {
        match self {
            Piece::I | Piece::S => &[Rotation::Spawn, Rotation::Left],
            Piece::Z => &[Rotation::Spawn, Rotation::Right],
            Piece::O => &[Rotation::Spawn],
            Piece::T | Piece::L | Piece::J => &Rotation::ALL,
        }
    }
}

impl fmt::Display for Piece {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Rotation {
    Spawn = 0,
    Right = 1,
    Reverse = 2,
    Left = 3,
}

impl Rotation {
    pub const ALL: [Rotation; 4] = [Rotation::Spawn, Rotation::Right, Rotation::Reverse, Rotation::Left];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_index(index: usize) -> Rotation {
        Rotation::ALL[index & 3]
    }

    #[inline]
    pub const fn cw(self) -> Rotation {
        Rotation::from_index(self.index() + 1)
    }

    #[inline]
    pub const fn ccw(self) -> Rotation {
        Rotation::from_index(self.index() + 3)
    }

    /// The rotation seen in a mirror (left and right swapped).
    pub const fn mirrored(self) -> Rotation {
        match self {
            Rotation::Right => Rotation::Left,
            Rotation::Left => Rotation::Right,
            other => other,
        }
    }

    #[inline]
    pub const fn flip(self) -> Rotation {
        Rotation::from_index(self.index() + 2)
    }

    /// Name used in solution-finder's CSV output.
    pub const fn name(self) -> char {
        match self {
            Rotation::Spawn => '0',
            Rotation::Right => 'R',
            Rotation::Reverse => '2',
            Rotation::Left => 'L',
        }
    }

    /// Compass letter used in kick definition files (N, E, S, W).
    pub const fn long_name(self) -> &'static str {
        match self {
            Rotation::Spawn => "Spawn",
            Rotation::Right => "Right",
            Rotation::Reverse => "Reverse",
            Rotation::Left => "Left",
        }
    }

    pub fn from_long_name(s: &str) -> Option<Rotation> {
        Some(match s.to_ascii_lowercase().as_str() {
            "spawn" | "0" => Rotation::Spawn,
            "right" | "r" => Rotation::Right,
            "reverse" | "2" => Rotation::Reverse,
            "left" | "l" => Rotation::Left,
            _ => return None,
        })
    }

    pub const fn compass(self) -> char {
        match self {
            Rotation::Spawn => 'N',
            Rotation::Right => 'E',
            Rotation::Reverse => 'S',
            Rotation::Left => 'W',
        }
    }

    pub fn from_compass(c: char) -> Option<Rotation> {
        match c.to_ascii_uppercase() {
            'N' => Some(Rotation::Spawn),
            'E' => Some(Rotation::Right),
            'S' => Some(Rotation::Reverse),
            'W' => Some(Rotation::Left),
            _ => None,
        }
    }
}

impl fmt::Display for Rotation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name())
    }
}

/// The four blocks of a piece in one rotation, relative to the axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub cells: [(i8, i8); 4],
    pub min_x: i8,
    pub max_x: i8,
    pub min_y: i8,
    pub max_y: i8,
}

impl Shape {
    const fn new(cells: [(i8, i8); 4]) -> Shape {
        let mut min_x = i8::MAX;
        let mut max_x = i8::MIN;
        let mut min_y = i8::MAX;
        let mut max_y = i8::MIN;
        let mut i = 0;
        while i < 4 {
            let (x, y) = cells[i];
            if x < min_x {
                min_x = x;
            }
            if x > max_x {
                max_x = x;
            }
            if y < min_y {
                min_y = y;
            }
            if y > max_y {
                max_y = y;
            }
            i += 1;
        }
        Shape { cells, min_x, max_x, min_y, max_y }
    }

    /// Cells sorted and translated so that the minimum corner is `(0, 0)`.
    /// Two rotations with equal normalized cells cover the same blocks.
    pub fn normalized(&self) -> [(i8, i8); 4] {
        let mut cells = self.cells.map(|(x, y)| (x - self.min_x, y - self.min_y));
        cells.sort_unstable();
        cells
    }
}

const SPAWN_CELLS: [[(i8, i8); 4]; 7] = [
    [(0, 0), (-1, 0), (1, 0), (0, 1)],  // T
    [(0, 0), (-1, 0), (1, 0), (2, 0)],  // I
    [(0, 0), (-1, 0), (1, 0), (1, 1)],  // L
    [(0, 0), (-1, 0), (1, 0), (-1, 1)], // J
    [(0, 0), (-1, 0), (0, 1), (1, 1)],  // S
    [(0, 0), (1, 0), (0, 1), (-1, 1)],  // Z
    [(0, 0), (1, 0), (0, 1), (1, 1)],   // O
];

const fn rotate_cells(cells: [(i8, i8); 4], rotation: Rotation) -> [(i8, i8); 4] {
    let mut out = [(0, 0); 4];
    let mut i = 0;
    while i < 4 {
        let (x, y) = cells[i];
        out[i] = match rotation {
            Rotation::Spawn => (x, y),
            Rotation::Right => (y, -x),
            Rotation::Reverse => (-x, -y),
            Rotation::Left => (-y, x),
        };
        i += 1;
    }
    out
}

const fn build_shapes() -> [[Shape; 4]; 7] {
    let empty = Shape { cells: [(0, 0); 4], min_x: 0, max_x: 0, min_y: 0, max_y: 0 };
    let mut shapes = [[empty; 4]; 7];
    let mut p = 0;
    while p < 7 {
        let mut r = 0;
        while r < 4 {
            shapes[p][r] = Shape::new(rotate_cells(SPAWN_CELLS[p], Rotation::from_index(r)));
            r += 1;
        }
        p += 1;
    }
    shapes
}

static SHAPES: [[Shape; 4]; 7] = build_shapes();

#[inline]
pub fn shape(piece: Piece, rotation: Rotation) -> &'static Shape {
    &SHAPES[piece.index()][rotation.index()]
}

/// A piece position: piece, rotation and axis coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Placement {
    pub piece: Piece,
    pub rotation: Rotation,
    pub x: i8,
    pub y: i8,
}

impl Placement {
    pub fn shape(&self) -> &'static Shape {
        shape(self.piece, self.rotation)
    }

    /// Absolute coordinates of the four blocks.
    pub fn cells(&self) -> [(i8, i8); 4] {
        self.shape().cells.map(|(dx, dy)| (self.x + dx, self.y + dy))
    }

    /// All placements that occupy exactly the same blocks (including itself).
    pub fn equivalents(&self) -> impl Iterator<Item = Placement> + '_ {
        let base = self.shape();
        let norm = base.normalized();
        Rotation::ALL.into_iter().filter_map(move |rotation| {
            let other = shape(self.piece, rotation);
            if other.normalized() != norm {
                return None;
            }
            Some(Placement {
                piece: self.piece,
                rotation,
                x: self.x + base.min_x - other.min_x,
                y: self.y + base.min_y - other.min_y,
            })
        })
    }

    /// The representative placement solution-finder prints for these blocks.
    pub fn canonical(&self) -> Placement {
        let canon = self.piece.canonical_rotations();
        self.equivalents()
            .find(|p| canon.contains(&p.rotation))
            .expect("every rotation has a canonical equivalent")
    }
}

impl fmt::Display for Placement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{},{},{}", self.piece, self.rotation, self.x, self.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_contain_axis() {
        for piece in Piece::ALL {
            for rotation in Rotation::ALL {
                assert!(shape(piece, rotation).cells.contains(&(0, 0)));
            }
        }
    }

    #[test]
    fn canonical_matches_solution_finder_shifter() {
        // I Right at (x, y) == I Left at (x, y - 1)
        let p = Placement { piece: Piece::I, rotation: Rotation::Right, x: 4, y: 2 };
        assert_eq!(p.canonical(), Placement { piece: Piece::I, rotation: Rotation::Left, x: 4, y: 1 });
        // I Reverse at (x, y) == I Spawn at (x - 1, y)
        let p = Placement { piece: Piece::I, rotation: Rotation::Reverse, x: 4, y: 2 };
        assert_eq!(p.canonical(), Placement { piece: Piece::I, rotation: Rotation::Spawn, x: 3, y: 2 });
        // O Reverse at (x, y) == O Spawn at (x - 1, y - 1)
        let p = Placement { piece: Piece::O, rotation: Rotation::Reverse, x: 4, y: 2 };
        assert_eq!(p.canonical(), Placement { piece: Piece::O, rotation: Rotation::Spawn, x: 3, y: 1 });
        // S Right at (x, y) == S Left at (x + 1, y)
        let p = Placement { piece: Piece::S, rotation: Rotation::Right, x: 4, y: 2 };
        assert_eq!(p.canonical(), Placement { piece: Piece::S, rotation: Rotation::Left, x: 5, y: 2 });
        // Z Left at (x, y) == Z Right at (x - 1, y)
        let p = Placement { piece: Piece::Z, rotation: Rotation::Left, x: 4, y: 2 };
        assert_eq!(p.canonical(), Placement { piece: Piece::Z, rotation: Rotation::Right, x: 3, y: 2 });
    }

    #[test]
    fn t_has_four_distinct_rotations() {
        let p = Placement { piece: Piece::T, rotation: Rotation::Left, x: 4, y: 2 };
        assert_eq!(p.equivalents().count(), 1);
    }
}
