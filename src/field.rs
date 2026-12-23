//! Fields.
//!
//! Two representations are used:
//! * [`Grid`]: row-major `u128` bitboard of the solving area (`bit = y * 10 + x`),
//!   always in *original* coordinates (rows are never removed).
//! * [`Columns`]: column-major bitboard (`col[x]` bit `y`) of the field as the player
//!   sees it, i.e. after full lines have been cleared. Used for movement search.

pub const WIDTH: usize = 10;
/// solution-finder's `path` accepts clear lines 1..=10; the grid can hold 12.
pub const MAX_HEIGHT: usize = 12;
pub const ROW: u128 = 0x3ff;

pub type Grid = u128;

#[inline]
pub const fn bit(x: usize, y: usize) -> Grid {
    1u128 << (y * WIDTH + x)
}

#[inline]
pub const fn area_mask(height: usize) -> Grid {
    if height * WIDTH >= 128 { u128::MAX } else { (1u128 << (height * WIDTH)) - 1 }
}

/// Rows (bit `y`) that are completely filled.
#[inline]
pub fn full_rows(grid: Grid, height: usize) -> u16 {
    let mut rows = 0u16;
    for y in 0..height {
        if (grid >> (y * WIDTH)) & ROW == ROW {
            rows |= 1 << y;
        }
    }
    rows
}

/// Column bitboard of the visible field after clearing `cleared` rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Columns(pub [u32; WIDTH]);

impl Columns {
    pub fn from_grid(grid: Grid, height: usize, cleared: u16) -> Columns {
        let mut cols = [0u32; WIDTH];
        let mut out_y = 0;
        for y in 0..height {
            if cleared & (1 << y) != 0 {
                continue;
            }
            let row = ((grid >> (y * WIDTH)) & ROW) as u32;
            if row != 0 {
                for (x, col) in cols.iter_mut().enumerate() {
                    *col |= ((row >> x) & 1) << out_y;
                }
            }
            out_y += 1;
        }
        Columns(cols)
    }

    /// Rows (bit `y`) that are full.
    #[inline]
    pub fn full_rows(&self) -> u32 {
        self.0.iter().fold(u32::MAX, |acc, &c| acc & c)
    }

    /// Remove full rows; returns the number removed.
    pub fn clear_lines(&mut self) -> u32 {
        let full = self.full_rows();
        if full == 0 {
            return 0;
        }
        for col in &mut self.0 {
            let mut out = 0u32;
            let mut k = 0;
            for y in 0..32 {
                if full & (1 << y) == 0 {
                    out |= ((*col >> y) & 1) << k;
                    k += 1;
                }
            }
            *col = out;
        }
        full.count_ones()
    }

    /// Highest filled row + 1.
    pub fn height(&self) -> usize {
        self.0.iter().map(|&c| 32 - c.leading_zeros() as usize).max().unwrap_or(0)
    }

    pub fn put(&mut self, placement: &crate::piece::Placement) {
        for (x, y) in placement.cells() {
            self.0[x as usize] |= 1 << y;
        }
    }

    pub fn fits(&self, placement: &crate::piece::Placement) -> bool {
        placement.cells().iter().all(|&(x, y)| (0..WIDTH as i8).contains(&x) && (0..32).contains(&y) && !self.is_filled(x as i32, y as i32))
    }

    pub fn from_color_field(field: &crate::colorfield::ColorField, height: usize) -> Columns {
        let mut cols = [0u32; WIDTH];
        for y in 0..height.min(field.height()).min(32) {
            for (x, col) in cols.iter_mut().enumerate() {
                if field.get(x, y) != crate::colorfield::EMPTY {
                    *col |= 1 << y;
                }
            }
        }
        Columns(cols)
    }

    #[inline]
    pub fn is_filled(&self, x: i32, y: i32) -> bool {
        if !(0..WIDTH as i32).contains(&x) || y < 0 {
            return true;
        }
        y < 32 && self.0[x as usize] & (1 << y) != 0
    }
}

/// A parsed field definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldDef {
    pub height: usize,
    pub grid: Grid,
}

impl FieldDef {
    pub fn empty_cells(&self) -> u32 {
        (area_mask(self.height) & !self.grid).count_ones()
    }

    /// Parse solution-finder's text field format: the first line is the clear line,
    /// the following lines are rows from top to bottom (`_` = empty, anything else = block).
    /// `#` starts a comment. A clear line given on the command line overrides the file.
    pub fn parse_text(text: &str, clear_line_override: Option<usize>) -> Result<FieldDef, String> {
        let mut lines = text
            .lines()
            .map(|l| l.split('#').next().unwrap_or("").trim())
            .filter(|l| !l.is_empty());
        let first = lines
            .next()
            .ok_or("Should specify clear-line & field-definition in field file")?;
        if first.starts_with("v115@") || first.contains("/v115@") || first.contains("?v115@") {
            return Err("Fumen (v115@...) field input is not supported yet; use a text field file".to_owned());
        }
        let file_height: usize = first
            .parse()
            .map_err(|_| "Cannot read clear-line from field file".to_owned())?;
        let rows: Vec<&str> = lines.collect();
        FieldDef::from_rows(&rows, clear_line_override.unwrap_or(file_height))
    }

    /// Build from rows given top to bottom.
    pub fn from_rows(rows: &[&str], height: usize) -> Result<FieldDef, String> {
        if !(1..=10).contains(&height) {
            return Err(format!("Clear-Line should be 1 <= line <= 10: line={height}"));
        }
        let mut grid: Grid = 0;
        for (i, row) in rows.iter().rev().enumerate() {
            let chars: Vec<char> = row.chars().collect();
            if chars.len() != WIDTH {
                return Err(format!("Field row must have {WIDTH} columns: '{row}'"));
            }
            for (x, &c) in chars.iter().enumerate() {
                if c == '_' {
                    continue;
                }
                if i >= height {
                    return Err(format!(
                        "Field has blocks above the clear line ({height}); only the bottom {height} rows can contain blocks"
                    ));
                }
                grid |= bit(x, i);
            }
        }
        FieldDef::from_grid(grid, height)
    }

    pub fn from_grid(grid: Grid, height: usize) -> Result<FieldDef, String> {
        if !(1..=10).contains(&height) {
            return Err(format!("Clear-Line should be 1 <= line <= 10: line={height}"));
        }
        let field = FieldDef { height, grid: grid & area_mask(height) };
        if !field.empty_cells().is_multiple_of(4) {
            return Err(format!(
                "Empty block in field should be multiples of 4: EmptyCount={}",
                field.empty_cells()
            ));
        }
        Ok(field)
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for y in (0..self.height).rev() {
            for x in 0..WIDTH {
                out.push(if self.grid & bit(x, y) != 0 { 'X' } else { '_' });
            }
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_compress() {
        let f = FieldDef::parse_text("4\n__________\n__________\nXX________\nXX________\n", None).unwrap();
        assert_eq!(f.height, 4);
        assert_eq!(f.empty_cells(), 36);
        let cols = Columns::from_grid(f.grid, f.height, 0);
        assert_eq!(cols.0[0], 0b11);
        assert_eq!(cols.0[2], 0);

        let full = FieldDef::from_rows(&["X_________", "XXXXXXXXXX", "XXX_______"], 3).unwrap();
        let cleared = full_rows(full.grid, 3);
        assert_eq!(cleared, 0b10);
        let cols = Columns::from_grid(full.grid, 3, cleared);
        assert_eq!(cols.0[0], 0b11);
        assert_eq!(cols.0[1], 0b01);
    }

    #[test]
    fn rejects_bad_fields() {
        assert!(FieldDef::from_rows(&["X_________"], 1).is_err()); // 9 empty cells
        assert!(FieldDef::from_rows(&["XX________", "__________"], 1).is_err()); // above clear line
    }
}
