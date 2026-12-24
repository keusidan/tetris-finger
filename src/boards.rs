//! `.tfb`: a compact file of boards with numbers attached to each.
//!
//! ```text
//! magic     8 bytes   "TFBOARD" and the format version (1)
//! info      u32 length (little endian), then `key=value` lines in UTF-8
//! payload   one gzip member (its CRC-32 and length catch a damaged file):
//!   u8  height            rows of every board
//!   u8  columns           numbers per board; then their names (u8 length, UTF-8)
//!   u16 groups            then for each group:
//!     name                u8 length, UTF-8
//!     u32 boards
//!     shared              one byte a board: how many rows, from the bottom, equal those of the board before
//!     rows, low / high    the other rows, bottom first: all low bytes, then all high bits
//!     numbers             column by column: width in bytes (u8), then all lowest bytes, all next bytes, ...
//! ```
//!
//! The boards of a group are sorted by their rows from the bottom up, so the shared rows form a
//! tree: a row that many boards have in common is stored once. Equal kinds of bytes lie next to
//! each other, which is what gzip needs to shorten them further.

use std::io::{Read, Write};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

use crate::field::{Grid, MAX_HEIGHT, WIDTH, area_mask};

const MAGIC: &[u8; 8] = b"TFBOARD\x01";
const ROW: Grid = (1 << WIDTH) - 1;

/// Boards that belong together, sorted from the bottom row up and free of repeats.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub boards: Vec<Grid>,
    /// One list per column of the file, each as long as `boards`.
    pub values: Vec<Vec<u32>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardFile {
    /// Free text about the content (rules, pattern, limits), in this order.
    pub info: Vec<(String, String)>,
    pub height: usize,
    pub columns: Vec<String>,
    pub groups: Vec<Group>,
}

fn row(board: Grid, y: usize) -> u16 {
    (board >> (y * WIDTH) & ROW) as u16
}

/// The order of the file: by the bottom row, then the next one, ...
fn order(board: Grid, height: usize) -> Grid {
    (0..height).fold(0, |key, y| key << WIDTH | row(board, y) as Grid)
}

impl Group {
    /// Sorts the boards; of equal boards the first is kept.
    pub fn new(name: &str, height: usize, columns: usize, mut entries: Vec<(Grid, Vec<u32>)>) -> Group {
        entries.sort_by_key(|(board, _)| order(*board, height));
        entries.dedup_by_key(|(board, _)| *board);
        let boards = entries.iter().map(|(board, _)| *board).collect();
        let values = (0..columns).map(|c| entries.iter().map(|(_, v)| v[c]).collect()).collect();
        Group { name: name.to_owned(), boards, values }
    }
}

impl BoardFile {
    pub fn get_info(&self, key: &str) -> Option<&str> {
        self.info.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.name == name)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        if self.height == 0 || self.height > MAX_HEIGHT {
            return Err(format!("Boards of {} rows cannot be stored (1 to {MAX_HEIGHT})", self.height));
        }
        let mut body = vec![self.height as u8, small(self.columns.len(), "columns")?];
        for name in &self.columns {
            put_name(&mut body, name)?;
        }
        body.extend(u16::try_from(self.groups.len()).map_err(|_| "Too many groups")?.to_le_bytes());
        for group in &self.groups {
            put_name(&mut body, &group.name)?;
            body.extend(u32::try_from(group.boards.len()).map_err(|_| "Too many boards")?.to_le_bytes());
            self.put_boards(&mut body, group)?;
            if group.values.len() != self.columns.len() || group.values.iter().any(|v| v.len() != group.boards.len()) {
                return Err(format!("Group {}: the numbers do not match the boards", group.name));
            }
            for values in &group.values {
                let width = values.iter().max().map_or(1, |&m| (32 - m.leading_zeros()).div_ceil(8).max(1)) as usize;
                body.push(width as u8);
                for i in 0..width {
                    body.extend(values.iter().map(|v| (v >> (8 * i)) as u8));
                }
            }
        }
        let mut text = String::new();
        for (key, value) in &self.info {
            if key.contains(['=', '\n']) || value.contains('\n') {
                return Err(format!("Info '{key}' has a line break or '=' in it"));
            }
            text += &format!("{key}={value}\n");
        }
        let mut out = MAGIC.to_vec();
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(text.as_bytes());
        let mut gz = GzEncoder::new(out, flate2::Compression::best());
        gz.write_all(&body).and_then(|_| gz.finish()).map_err(|e| e.to_string())
    }

    fn put_boards(&self, body: &mut Vec<u8>, group: &Group) -> Result<(), String> {
        let (mut shared, mut low, mut high) = (Vec::with_capacity(group.boards.len()), Vec::new(), Vec::new());
        let mut last: Option<Grid> = None;
        for &board in &group.boards {
            if board & !area_mask(self.height) != 0 {
                return Err(format!("Group {}: a board is higher than {} rows", group.name, self.height));
            }
            if last.is_some_and(|l| order(l, self.height) >= order(board, self.height)) {
                return Err(format!("Group {}: boards out of order", group.name));
            }
            let same = last.map_or(0, |l| (0..self.height).take_while(|&y| row(l, y) == row(board, y)).count());
            shared.push(same as u8);
            for y in same..self.height {
                low.push(row(board, y) as u8);
                high.push((row(board, y) >> 8) as u8);
            }
            last = Some(board);
        }
        body.extend(shared);
        body.extend(low);
        body.extend(high);
        Ok(())
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<BoardFile, String> {
        let rest = bytes.strip_prefix(&MAGIC[..7]).ok_or("Not a board file (.tfb)")?;
        let (&version, rest) = rest.split_first().ok_or("The board file is cut off")?;
        if version != MAGIC[7] {
            return Err(format!("Board file version {version} is not supported (only {})", MAGIC[7]));
        }
        let mut head = Reader(rest);
        let len = head.number(4)? as usize;
        let text = std::str::from_utf8(head.take(len)?).map_err(|_| "The info of the board file is not UTF-8")?;
        let info = text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect();

        let mut body = Vec::new();
        GzDecoder::new(head.0).read_to_end(&mut body).map_err(|e| format!("The board file is damaged: {e}"))?;
        let mut r = Reader(&body);
        let height = r.number(1)? as usize;
        if height == 0 || height > MAX_HEIGHT {
            return Err(format!("The board file has boards of {height} rows"));
        }
        let columns = (0..r.number(1)?).map(|_| r.name()).collect::<Result<Vec<_>, _>>()?;
        let groups = (0..r.number(2)?).map(|_| r.group(height, columns.len())).collect::<Result<Vec<_>, _>>()?;
        if !r.0.is_empty() {
            return Err("The board file has data after its last group".into());
        }
        Ok(BoardFile { info, height, columns, groups })
    }
}

fn small(n: usize, what: &str) -> Result<u8, String> {
    u8::try_from(n).map_err(|_| format!("Too many {what}: {n}"))
}

fn put_name(body: &mut Vec<u8>, name: &str) -> Result<(), String> {
    body.push(small(name.len(), "letters in a name")?);
    body.extend(name.as_bytes());
    Ok(())
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let (part, rest) = self.0.split_at_checked(n).ok_or("The board file is cut off")?;
        self.0 = rest;
        Ok(part)
    }

    fn number(&mut self, bytes: usize) -> Result<u32, String> {
        Ok(self.take(bytes)?.iter().rev().fold(0, |n, &b| n << 8 | b as u32))
    }

    fn name(&mut self) -> Result<String, String> {
        let len = self.number(1)? as usize;
        String::from_utf8(self.take(len)?.to_vec()).map_err(|_| "A name in the board file is not UTF-8".into())
    }

    fn group(&mut self, height: usize, columns: usize) -> Result<Group, String> {
        let name = self.name()?;
        let count = self.number(4)? as usize;
        let shared = self.take(count)?;
        if shared.first().is_some_and(|&s| s != 0) || shared.iter().any(|&s| s as usize >= height) {
            return Err(format!("Group {name} of the board file is damaged"));
        }
        let rows = shared.iter().map(|&s| height - s as usize).sum();
        let (low, high) = (self.take(rows)?, self.take(rows)?);
        let mut stored = low.iter().zip(high).map(|(&l, &h)| (l as Grid | (h as Grid) << 8) & ROW);
        let mut boards = Vec::with_capacity(count);
        let mut board: Grid = 0;
        for &same in shared {
            board &= area_mask(same as usize);
            for (y, row) in (same as usize..height).zip(&mut stored) {
                board |= row << (y * WIDTH);
            }
            boards.push(board);
        }
        let mut values = Vec::with_capacity(columns);
        for _ in 0..columns {
            let width = self.number(1)? as usize;
            if !(1..=4).contains(&width) {
                return Err(format!("Group {name} of the board file is damaged"));
            }
            let mut column = vec![0u32; count];
            for i in 0..width {
                for (v, &b) in column.iter_mut().zip(self.take(count)?) {
                    *v |= (b as u32) << (8 * i);
                }
            }
            values.push(column);
        }
        Ok(Group { name, boards, values })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BoardFile {
        // boards with many rows in common, and numbers of different sizes
        let boards = (0..500u64).map(|i| {
            let mix = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let top = (mix >> 40) as Grid & 0xf_ffff;
            ((i % 7 + 3) as Grid | ((i % 3 + 1) as Grid * 5) << 10 | top << 20, vec![(mix >> 50) as u32, i as u32 * 70_000])
        });
        let groups = vec![Group::new("-", 4, 2, boards.collect()), Group::new("T", 4, 2, vec![]), Group::new("O", 4, 2, vec![(0, vec![0, 0])])];
        BoardFile { info: vec![("kicks".into(), "srs".into()), ("note".into(), "a=b".into())], height: 4, columns: vec!["tsd".into(), "any".into()], groups }
    }

    #[test]
    fn comes_back_the_same() {
        let file = sample();
        assert!(file.groups[0].boards.len() > 450);
        let bytes = file.to_bytes().unwrap();
        assert_eq!(BoardFile::from_bytes(&bytes).unwrap(), file);
        assert_eq!(file.get_info("note"), Some("a=b"));
        assert_eq!(file.group("O").unwrap().boards, [0]);
    }

    #[test]
    fn highest_boards() {
        let full = area_mask(MAX_HEIGHT);
        let file = BoardFile { height: MAX_HEIGHT, groups: vec![Group::new("", MAX_HEIGHT, 0, vec![(full, vec![]), (full >> 1, vec![])])], ..Default::default() };
        assert_eq!(BoardFile::from_bytes(&file.to_bytes().unwrap()).unwrap(), file);
    }

    #[test]
    fn damaged_files_are_refused() {
        let bytes = sample().to_bytes().unwrap();
        for cut in [0, 5, 7, 10, 20, bytes.len() / 2, bytes.len() - 1] {
            assert!(BoardFile::from_bytes(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        let mut other = bytes.clone();
        other[7] = 2;
        assert!(BoardFile::from_bytes(&other).unwrap_err().contains("version 2"));
        let mut flipped = bytes.clone();
        let at = bytes.len() - 100;
        flipped[at] ^= 0x10;
        assert!(BoardFile::from_bytes(&flipped).is_err());
    }

    #[test]
    fn wrong_boards_are_refused() {
        let mut file = sample();
        file.groups[0].boards.swap(0, 1);
        assert!(file.to_bytes().unwrap_err().contains("out of order"));
        file = sample();
        file.height = 3;
        assert!(file.to_bytes().unwrap_err().contains("higher"));
        file = sample();
        file.groups[0].values[1].pop();
        assert!(file.to_bytes().is_err());
    }
}
