//! Fumen (v115) encoding and decoding.

use crate::colorfield::{ColorField, EMPTY, FUMEN_HEIGHT, GRAY, color_piece, piece_color};
use crate::field::WIDTH;
use crate::piece::{Piece, Placement, Rotation};

const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const COMMENT_TABLE: &[u8] =
    b" !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~";
const COMMENT_RADIX: u32 = 96;
/// 23 rows + 1 garbage row.
const BLOCKS: usize = (FUMEN_HEIGHT + 1) * WIDTH;

/// A piece on a page: fumen color and position in solution-finder coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageOp {
    pub piece: Piece,
    pub rotation: Rotation,
    pub x: i8,
    pub y: i8,
}

impl PageOp {
    pub fn placement(&self) -> Placement {
        Placement { piece: self.piece, rotation: self.rotation, x: self.x, y: self.y }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// The field as shown before the page's piece locks (23 rows).
    pub field: ColorField,
    pub op: Option<PageOp>,
    pub lock: bool,
    pub rise: bool,
    pub mirror: bool,
    pub comment: String,
}

impl Page {
    pub fn new(field: ColorField) -> Page {
        Page { field, op: None, lock: true, rise: false, mirror: false, comment: String::new() }
    }

    /// Field with the page's piece drawn in (what the viewer shows).
    pub fn field_with_piece(&self) -> ColorField {
        let mut f = self.field.clone();
        if let Some(op) = self.op {
            f.put(&op.placement(), piece_color(op.piece));
        }
        f
    }
}

struct Reader {
    values: Vec<u32>,
    pos: usize,
}

impl Reader {
    fn poll(&mut self, n: usize) -> Result<u32, String> {
        let mut v = 0u32;
        for i in 0..n {
            let d = *self.values.get(self.pos).ok_or("Unexpected end of fumen data")?;
            self.pos += 1;
            v += d * 64u32.pow(i as u32);
        }
        Ok(v)
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.values.len()
    }
}

/// Strip URL / prefix and return the raw data after `115@`.
fn extract_data(input: &str) -> Result<&str, String> {
    let s = input.trim();
    let s = s.split('#').next().unwrap_or(s);
    let at = s.find("115@").ok_or_else(|| format!("Unsupported fumen (only v115): {input}"))?;
    let prefix = &s[..at];
    if !(prefix.ends_with('v') || prefix.ends_with('V') || prefix.ends_with('d') || prefix.ends_with('D') || prefix.ends_with('m') || prefix.ends_with('M')) {
        return Err(format!("Unsupported fumen (only v115): {input}"));
    }
    Ok(&s[at + 4..])
}

fn rotation_from_fumen(v: u32) -> Rotation {
    match v {
        0 => Rotation::Reverse,
        1 => Rotation::Right,
        2 => Rotation::Spawn,
        _ => Rotation::Left,
    }
}

fn rotation_to_fumen(r: Rotation) -> u32 {
    match r {
        Rotation::Reverse => 0,
        Rotation::Right => 1,
        Rotation::Spawn => 2,
        Rotation::Left => 3,
    }
}

/// Fumen stores some pieces relative to a different center than SRS.
fn coordinate_fix(piece: Piece, rotation: Rotation) -> (i32, i32) {
    match (piece, rotation) {
        (Piece::O, Rotation::Left) => (1, -1),
        (Piece::O, Rotation::Reverse) => (1, 0),
        (Piece::O, Rotation::Spawn) => (0, -1),
        (Piece::I, Rotation::Reverse) => (1, 0),
        (Piece::I, Rotation::Left) => (0, -1),
        (Piece::S, Rotation::Spawn) => (0, -1),
        (Piece::S, Rotation::Right) => (-1, 0),
        (Piece::Z, Rotation::Spawn) => (0, -1),
        (Piece::Z, Rotation::Left) => (1, 0),
        _ => (0, 0),
    }
}

fn js_unescape(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let hex = |from: usize, len: usize| -> Option<char> {
        let text: String = chars.get(from..from + len)?.iter().collect();
        char::from_u32(u32::from_str_radix(&text, 16).ok()?)
    };
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if chars.get(i + 1) == Some(&'u')
                && let Some(c) = hex(i + 2, 4)
            {
                out.push(c);
                i += 6;
                continue;
            }
            if let Some(c) = hex(i + 1, 2) {
                out.push(c);
                i += 3;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn js_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let v = c as u32;
        // solution-finder also leaves the space unescaped (JavaScript's `escape` writes `%20`).
        if c.is_ascii_alphanumeric() || "@*_+-./ ".contains(c) {
            out.push(c);
        } else if v < 256 {
            out.push_str(&format!("%{v:02X}"));
        } else {
            out.push_str(&format!("%u{v:04X}"));
        }
    }
    out
}

pub fn decode(input: &str) -> Result<Vec<Page>, String> {
    let data = extract_data(input)?;
    let mut values = Vec::new();
    for c in data.chars() {
        if c == '?' {
            continue;
        }
        let v = TABLE.iter().position(|&t| t as char == c).ok_or_else(|| format!("Invalid fumen character '{c}'"))?;
        values.push(v as u32);
    }
    let mut r = Reader { values, pos: 0 };
    // Field including the garbage row at index FUMEN_HEIGHT (stored as row "-1").
    let mut prev = vec![[0i32; WIDTH]; FUMEN_HEIGHT + 1];
    let mut repeat = 0u32;
    let mut pages = Vec::new();
    let mut last_comment = String::new();

    while !r.is_empty() {
        let mut current = prev.clone();
        if repeat > 0 {
            repeat -= 1;
        } else {
            let mut index = 0;
            let mut unchanged = false;
            while index < BLOCKS {
                let v = r.poll(2)? as usize;
                let diff = (v / BLOCKS) as i32;
                let count = v % BLOCKS + 1;
                if diff == 8 && count == BLOCKS {
                    unchanged = true;
                }
                for _ in 0..count {
                    if index >= BLOCKS {
                        return Err("Broken fumen field data".to_owned());
                    }
                    let x = index % WIDTH;
                    let row = index / WIDTH; // 0 = top
                    let y = if row == FUMEN_HEIGHT { FUMEN_HEIGHT } else { FUMEN_HEIGHT - 1 - row };
                    current[y][x] += diff - 8;
                    index += 1;
                }
            }
            if unchanged {
                repeat = r.poll(1)?;
            }
        }

        let mut v = r.poll(3)?;
        let ty = v % 8;
        v /= 8;
        let rot = v % 4;
        v /= 4;
        let coord = v % BLOCKS as u32;
        v /= BLOCKS as u32;
        let rise = v % 2 == 1;
        v /= 2;
        let mirror = v % 2 == 1;
        v /= 2;
        let _color = v % 2 == 1;
        v /= 2;
        let has_comment = v % 2 == 1;
        v /= 2;
        let lock = v % 2 == 0;

        let op = color_piece(ty as u8).map(|piece| {
            let rotation = rotation_from_fumen(rot);
            let (fx, fy) = coordinate_fix(piece, rotation);
            let x = (coord % 10) as i32 + fx;
            let y = FUMEN_HEIGHT as i32 - (coord / 10) as i32 - 1 + fy;
            PageOp { piece, rotation, x: x as i8, y: y as i8 }
        });

        if has_comment {
            let len = r.poll(2)? as usize;
            let mut chars = String::new();
            for _ in 0..len.div_ceil(4) {
                let mut cv = r.poll(5)?;
                for _ in 0..4 {
                    chars.push(*COMMENT_TABLE.get((cv % COMMENT_RADIX) as usize).unwrap_or(&b' ') as char);
                    cv /= COMMENT_RADIX;
                }
            }
            let raw: String = chars.chars().take(len).collect();
            last_comment = js_unescape(&raw);
        }

        let mut shown = ColorField::new(FUMEN_HEIGHT);
        for y in 0..FUMEN_HEIGHT {
            for x in 0..WIDTH {
                shown.rows[y][x] = current[y][x].clamp(0, 8) as u8;
            }
        }
        pages.push(Page { field: shown, op, lock, rise, mirror, comment: last_comment.clone() });

        // Next page's base field.
        if lock {
            if let Some(op) = op {
                for (x, y) in op.placement().cells() {
                    if (0..WIDTH as i8).contains(&x) && (0..FUMEN_HEIGHT as i8).contains(&y) {
                        current[y as usize][x as usize] = piece_color(op.piece) as i32;
                    }
                }
            }
            // Clear full lines (visible rows only).
            let mut rows: Vec<[i32; WIDTH]> =
                current[..FUMEN_HEIGHT].iter().copied().filter(|row| row.contains(&0)).collect();
            rows.resize(FUMEN_HEIGHT, [0; WIDTH]);
            let garbage = current[FUMEN_HEIGHT];
            current = rows;
            current.push(garbage);
            if rise {
                let g = current[FUMEN_HEIGHT];
                current.pop();
                current.insert(0, g);
                current.truncate(FUMEN_HEIGHT);
                current.push([0; WIDTH]);
            }
            if mirror {
                for row in current[..FUMEN_HEIGHT].iter_mut() {
                    row.reverse();
                }
            }
        }
        prev = current;
    }
    if pages.is_empty() {
        return Err("Empty fumen".to_owned());
    }
    Ok(pages)
}

struct Writer {
    values: Vec<u32>,
}

impl Writer {
    fn push(&mut self, mut v: u32, n: usize) {
        for _ in 0..n {
            self.values.push(v % 64);
            v /= 64;
        }
    }
}

/// Encode pages (`field` is the field before the page's piece; extra rows above 23 are ignored).
pub fn encode(pages: &[Page]) -> String {
    let mut w = Writer { values: Vec::new() };
    let mut prev = vec![[0u8; WIDTH]; FUMEN_HEIGHT + 1];
    let mut last_repeat: Option<usize> = None;
    let mut prev_comment = String::new();

    for (index, page) in pages.iter().enumerate() {
        let mut current = vec![[0u8; WIDTH]; FUMEN_HEIGHT + 1];
        for y in 0..FUMEN_HEIGHT {
            for x in 0..WIDTH {
                current[y][x] = page.field.get(x, y).min(GRAY);
            }
        }
        current[FUMEN_HEIGHT] = prev[FUMEN_HEIGHT];

        // Field diff, run-length encoded from the top row.
        let cell = |f: &Vec<[u8; WIDTH]>, i: usize| -> u8 {
            let row = i / WIDTH;
            let y = if row == FUMEN_HEIGHT { FUMEN_HEIGHT } else { FUMEN_HEIGHT - 1 - row };
            f[y][i % WIDTH]
        };
        let mut runs = Writer { values: Vec::new() };
        let mut changed = false;
        let mut i = 0;
        while i < BLOCKS {
            let diff = cell(&current, i) as i32 - cell(&prev, i) as i32 + 8;
            let mut count = 1;
            while i + count < BLOCKS && cell(&current, i + count) as i32 - cell(&prev, i + count) as i32 + 8 == diff {
                count += 1;
            }
            if diff != 8 {
                changed = true;
            }
            runs.push(diff as u32 * BLOCKS as u32 + count as u32 - 1, 2);
            i += count;
        }
        if changed {
            w.values.extend(runs.values);
            last_repeat = None;
        } else {
            match last_repeat {
                Some(at) if w.values[at] < 63 => w.values[at] += 1,
                _ => {
                    w.values.extend(runs.values);
                    w.values.push(0);
                    last_repeat = Some(w.values.len() - 1);
                }
            }
        }

        let comment_changed = page.comment != prev_comment;
        let (ty, rot, coord) = match page.op {
            Some(op) => {
                let (fx, fy) = coordinate_fix(op.piece, op.rotation);
                let x = op.x as i32 - fx;
                let y = op.y as i32 - fy;
                let coord = (FUMEN_HEIGHT as i32 - y - 1) * 10 + x;
                (piece_color(op.piece) as u32, rotation_to_fumen(op.rotation), coord.max(0) as u32)
            }
            None => (0, 0, 0),
        };
        let mut v = if page.lock { 0 } else { 1 };
        v = v * 2 + comment_changed as u32;
        v = v * 2 + (index == 0) as u32;
        v = v * 2 + page.mirror as u32;
        v = v * 2 + page.rise as u32;
        v = v * BLOCKS as u32 + coord;
        v = v * 4 + rot;
        v = v * 8 + ty;
        w.push(v, 3);

        if comment_changed {
            let escaped = js_escape(&page.comment);
            let chars: Vec<u32> = escaped
                .bytes()
                .map(|b| COMMENT_TABLE.iter().position(|&t| t == b).unwrap_or(0) as u32)
                .collect();
            let len = chars.len().min(4095);
            w.push(len as u32, 2);
            for chunk in chars[..len].chunks(4) {
                let mut cv = 0u32;
                for (k, &c) in chunk.iter().enumerate() {
                    cv += c * COMMENT_RADIX.pow(k as u32);
                }
                w.push(cv, 5);
            }
            prev_comment = page.comment.clone();
        }

        // Base field for the next page.
        let mut next = current.clone();
        if page.lock {
            if let Some(op) = page.op {
                for (x, y) in op.placement().cells() {
                    if (0..WIDTH as i8).contains(&x) && (0..FUMEN_HEIGHT as i8).contains(&y) {
                        next[y as usize][x as usize] = piece_color(op.piece);
                    }
                }
            }
            let garbage = next[FUMEN_HEIGHT];
            let mut rows: Vec<[u8; WIDTH]> =
                next[..FUMEN_HEIGHT].iter().copied().filter(|row| row.contains(&EMPTY)).collect();
            rows.resize(FUMEN_HEIGHT, [0; WIDTH]);
            rows.push(garbage);
            next = rows;
        }
        prev = next;
    }

    let data: String = w.values.iter().map(|&v| TABLE[v as usize] as char).collect();
    let mut out = String::from("v115@");
    if data.len() < 41 {
        out.push_str(&data);
    } else {
        out.push_str(&data[..42.min(data.len())]);
        let mut rest = &data[42.min(data.len())..];
        while !rest.is_empty() {
            let n = rest.len().min(47);
            out.push('?');
            out.push_str(&rest[..n]);
            rest = &rest[n..];
        }
    }
    out
}

/// One page per operation, each piece locked in turn (lines clear between pages).
/// `ops` use coordinates of the field at the time each piece is placed.
pub fn pages_from_ops(initial: &ColorField, ops: &[Placement], comment: &str) -> Vec<Page> {
    let mut field = initial.clone();
    field.rows.resize(FUMEN_HEIGHT, [EMPTY; WIDTH]);
    let mut pages = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        let mut page = Page::new(field.clone());
        page.op = Some(PageOp { piece: op.piece, rotation: op.rotation, x: op.x, y: op.y });
        if i == 0 {
            page.comment = comment.to_owned();
        }
        pages.push(page);
        field.put(op, piece_color(op.piece));
        field.clear_lines();
    }
    if pages.is_empty() {
        let mut page = Page::new(field);
        page.comment = comment.to_owned();
        pages.push(page);
    }
    pages
}

/// A single page showing `field` (no piece operation).
pub fn single_page(field: &ColorField, comment: &str) -> String {
    let mut f = field.clone();
    f.rows.resize(FUMEN_HEIGHT, [EMPTY; WIDTH]);
    let mut page = Page::new(f);
    page.comment = comment.to_owned();
    encode(&[page])
}

pub fn url(data: &str) -> String {
    format!("http://fumen.zui.jp/?{data}")
}

/// Page selection suffix used by `cover`: `#x:y`, `#:y`, `#x:`.
pub fn split_page_range(input: &str) -> (&str, Option<(Option<usize>, Option<usize>)>) {
    match input.rsplit_once('#') {
        Some((data, range)) if range.contains(':') => {
            let (a, b) = range.split_once(':').unwrap();
            (data, Some((a.trim().parse().ok(), b.trim().parse().ok())))
        }
        _ => (input, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_field_and_ops() {
        let mut f = ColorField::new(FUMEN_HEIGHT);
        for x in 0..6 {
            f.set(x, 0, GRAY);
            f.set(x, 1, 5);
        }
        let mut pages = vec![Page::new(f.clone())];
        pages[0].comment = "*p7 テスト".to_owned();
        let mut p2 = Page::new(ColorField::new(FUMEN_HEIGHT));
        p2.op = Some(PageOp { piece: Piece::I, rotation: Rotation::Left, x: 9, y: 1 });
        pages.push(p2);
        let mut p3 = Page::new(ColorField::new(FUMEN_HEIGHT));
        p3.op = Some(PageOp { piece: Piece::O, rotation: Rotation::Spawn, x: 6, y: 0 });
        pages.push(p3);
        // Page 2/3 fields are recomputed from page 1 when decoding; encode with matching fields.
        pages[1].field = f.clone();
        let mut after = f.clone();
        after.put(&pages[1].op.unwrap().placement(), 1);
        pages[2].field = after;
        let data = encode(&pages);
        let decoded = decode(&data).unwrap();
        assert_eq!(decoded.len(), 3);
        assert_eq!(decoded[0].field, pages[0].field);
        assert_eq!(decoded[0].comment, "*p7 テスト");
        assert_eq!(decoded[1].op, pages[1].op);
        assert_eq!(decoded[2].op, pages[2].op);
        assert_eq!(decoded[2].field, pages[2].field);
    }

    #[test]
    fn decodes_known_fumen() {
        // From the solution-finder docs (percent sample).
        let pages = decode("v115@9gE8DeG8CeH8BeG8CeA8JeAgH").unwrap();
        let f = &pages[0].field;
        // Same field solution-finder prints for this fumen.
        assert_eq!(f.to_text(4), "XXXXX____X\nXXXXXX___X\nXXXXXXX__X\nXXXXXX___X\n");
    }
}
