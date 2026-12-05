//! Colored fields (fumen colors), used for input parsing and fumen output.
//!
//! Colors follow fumen: 0 empty, 1 I, 2 L, 3 O, 4 Z, 5 T, 6 J, 7 S, 8 gray.
//! Text field files may also contain the setup marks `*` (fill), `.` (margin)
//! and `+` (free), stored as [`FILL`], [`MARGIN`] and [`FREE`].

use crate::field::{FieldDef, Grid, WIDTH, bit};
use crate::piece::{Piece, Placement};

pub const EMPTY: u8 = 0;
pub const GRAY: u8 = 8;
pub const FILL: u8 = 9;
pub const MARGIN: u8 = 10;
pub const FREE: u8 = 11;

/// Rows of the fumen field (22 visible rows + 1 above).
pub const FUMEN_HEIGHT: usize = 23;

pub const fn piece_color(piece: Piece) -> u8 {
    match piece {
        Piece::I => 1,
        Piece::L => 2,
        Piece::O => 3,
        Piece::Z => 4,
        Piece::T => 5,
        Piece::J => 6,
        Piece::S => 7,
    }
}

pub fn color_piece(color: u8) -> Option<Piece> {
    Some(match color {
        1 => Piece::I,
        2 => Piece::L,
        3 => Piece::O,
        4 => Piece::Z,
        5 => Piece::T,
        6 => Piece::J,
        7 => Piece::S,
        _ => return None,
    })
}

/// Parse a color name as used by `--fill`/`--margin`/`--free` (`I`, `cyan`, `cy`, ...).
pub fn parse_color_names(spec: &str) -> Result<Vec<u8>, String> {
    let s = spec.trim().to_ascii_lowercase();
    if s == "none" || s.is_empty() {
        return Ok(Vec::new());
    }
    let named = |name: &str| -> Option<u8> {
        Some(match name {
            "cyan" | "cy" => 1,
            "orange" | "or" => 2,
            "yellow" | "ye" => 3,
            "red" | "re" => 4,
            "purple" | "pu" => 5,
            "blue" | "bl" => 6,
            "green" | "gr" => 7,
            "gray" | "grey" | "x" => GRAY,
            _ => return None,
        })
    };
    if let Some(c) = named(&s) {
        return Ok(vec![c]);
    }
    let mut out = Vec::new();
    for ch in s.chars() {
        let c = match ch {
            'i' => 1,
            'l' => 2,
            'o' => 3,
            'z' => 4,
            't' => 5,
            'j' => 6,
            's' => 7,
            ',' | ' ' => continue,
            _ => return Err(format!("Unknown color: {spec}")),
        };
        out.push(c);
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct ColorField {
    /// `rows[y][x]`, `y = 0` is the bottom row.
    pub rows: Vec<[u8; WIDTH]>,
}

impl ColorField {
    pub fn new(height: usize) -> ColorField {
        ColorField { rows: vec![[EMPTY; WIDTH]; height] }
    }

    pub fn height(&self) -> usize {
        self.rows.len()
    }

    pub fn get(&self, x: usize, y: usize) -> u8 {
        self.rows.get(y).map_or(EMPTY, |r| r[x])
    }

    pub fn set(&mut self, x: usize, y: usize, color: u8) {
        if y >= self.rows.len() {
            self.rows.resize(y + 1, [EMPTY; WIDTH]);
        }
        self.rows[y][x] = color;
    }

    /// Height of the highest non-empty row (+1).
    pub fn used_height(&self) -> usize {
        self.rows.iter().rposition(|r| r.iter().any(|&c| c != EMPTY)).map_or(0, |y| y + 1)
    }

    pub fn put(&mut self, placement: &Placement, color: u8) {
        self.put_cells(&placement.cells(), color);
    }

    pub fn put_cells(&mut self, cells: &[(i8, i8)], color: u8) {
        for &(x, y) in cells {
            if x >= 0 && y >= 0 {
                self.set(x as usize, y as usize, color);
            }
        }
    }

    /// Remove full rows (all cells non-empty); returns how many.
    pub fn clear_lines(&mut self) -> usize {
        let before = self.rows.len();
        self.rows.retain(|r| r.contains(&EMPTY));
        let cleared = before - self.rows.len();
        self.rows.resize(before, [EMPTY; WIDTH]);
        cleared
    }

    /// Parse sfinder's text field rows (top to bottom).
    pub fn from_text_rows(rows: &[&str]) -> Result<ColorField, String> {
        let mut field = ColorField::new(rows.len());
        for (i, row) in rows.iter().rev().enumerate() {
            let chars: Vec<char> = row.chars().collect();
            if chars.len() != WIDTH {
                return Err(format!("Field row must have {WIDTH} columns: '{row}'"));
            }
            for (x, &c) in chars.iter().enumerate() {
                let color = match c.to_ascii_lowercase() {
                    '_' | ' ' => EMPTY,
                    'i' => 1,
                    'l' => 2,
                    'o' => 3,
                    'z' => 4,
                    't' => 5,
                    'j' => 6,
                    's' => 7,
                    '*' => FILL,
                    '.' => MARGIN,
                    '+' => FREE,
                    _ => GRAY,
                };
                field.rows[i][x] = color;
            }
        }
        Ok(field)
    }

    /// Cells for which `pred(color)` holds, as a grid of the bottom `height` rows.
    pub fn grid_where(&self, height: usize, pred: impl Fn(u8) -> bool) -> Grid {
        let mut grid = 0;
        for y in 0..height.min(self.rows.len()) {
            for x in 0..WIDTH {
                if pred(self.rows[y][x]) {
                    grid |= bit(x, y);
                }
            }
        }
        grid
    }

    /// Blocks (any non-empty color) of the bottom `height` rows, for perfect-clear style commands.
    pub fn to_field_def(&self, height: usize) -> Result<FieldDef, String> {
        if self.rows.iter().skip(height).any(|r| r.iter().any(|&c| c != EMPTY)) {
            return Err(format!(
                "Field has blocks above the clear line ({height}); only the bottom {height} rows can contain blocks"
            ));
        }
        FieldDef::from_grid(self.grid_where(height, |c| c != EMPTY), height)
    }

    pub fn to_text(&self, height: usize) -> String {
        let mut out = String::new();
        for y in (0..height).rev() {
            for x in 0..WIDTH {
                out.push(match self.get(x, y) {
                    EMPTY => '_',
                    FILL => '*',
                    MARGIN => '.',
                    FREE => '+',
                    c => color_piece(c).map_or('X', |p| p.name()),
                });
            }
            out.push('\n');
        }
        out
    }

    pub fn mirrored(&self) -> ColorField {
        let mut out = self.clone();
        for row in &mut out.rows {
            row.reverse();
        }
        out
    }
}
