//! `util fig`: renders a fumen as an animated GIF (or numbered PNGs).
//!
//! The drawing follows solution-finder's `util fig` (flat blocks, themes from `theme/<name>.properties`,
//! hold / next boxes from a `#Q=` quiz comment) so that images are pixel-identical to the original's;
//! tests/compat.rs compares decoded pixels with images recorded from solution-finder. The GIF and PNG
//! encoders are the `gif` and `png` crates.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::common::*;
use super::fig_style;
use tetris_finger::colorfield::{EMPTY, GRAY, piece_color};
use tetris_finger::field::WIDTH;
use tetris_finger::fumen::{self, Page};
use tetris_finger::piece::{Piece, Rotation, shape};

const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("H", "hold", Kind::Value),
    ("d", "delay", Kind::Value),
    ("n", "next", Kind::Value),
    ("t", "tetfu", Kind::Value),
    ("s", "start", Kind::Value),
    ("e", "end", Kind::Value),
    ("l", "line", Kind::Value),
    ("L", "loop", Kind::Value),
    ("f", "frame", Kind::Value),
    ("F", "format", Kind::Value),
    ("c", "color", Kind::Value),
    ("o", "output", Kind::Value),
    ("lp", "log-path", Kind::Value),
    ("fp", "field-path", Kind::Value),
    ("S", "style", Kind::Value),
    ("ts", "tile-size", Kind::Value),
    ("tr", "transparent", Kind::Value),
    ("pl", "palette", Kind::Value),
];

type Rgb = [u8; 3];

// ---------------------------------------------------------------------------------------------
// Themes
// ---------------------------------------------------------------------------------------------

const BUILTIN_THEMES: [(&str, &str); 4] = [
    ("default", include_str!("themes/default.properties")),
    ("four", include_str!("themes/four.properties")),
    ("fumen", include_str!("themes/fumen.properties")),
    ("mipi", include_str!("themes/mipi.properties")),
];

/// Colors of one block type: field block, block in a cleared line, active piece.
#[derive(Clone, Copy)]
struct FigColor {
    normal: Rgb,
    clear: Rgb,
    piece: Rgb,
}

struct Theme {
    /// Indexed by the fumen color number (0 empty, 1..=7 pieces, 8 gray).
    colors: [FigColor; 9],
    border: Rgb,
    side_frame: Rgb,
    hold_frame: Rgb,
    next_frame: Rgb,
}

/// `java.awt.Color.decode`.
fn decode_color(text: &str) -> Result<Rgb, String> {
    let t = text.trim();
    let (digits, radix) = if let Some(h) = t.strip_prefix('#') {
        (h, 16)
    } else if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        (h, 16)
    } else if t.len() > 1 && t.starts_with('0') {
        (&t[1..], 8)
    } else {
        (t, 10)
    };
    let v = u32::from_str_radix(digits, radix).map_err(|_| format!("Invalid color in theme: {text}"))?;
    Ok([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// `java.util.Properties.load` (`key=value` / `key:value` / `key value`, `#` and `!` comments).
fn parse_properties(text: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let split = line.find(|c: char| c == '=' || c == ':' || c.is_whitespace()).unwrap_or(line.len());
        let key = &line[..split];
        let rest = line[split..].trim_start();
        let rest = rest.strip_prefix(['=', ':']).unwrap_or(rest).trim_start();
        map.insert(key.to_owned(), rest.to_owned());
    }
    map
}

impl Theme {
    /// `theme/<name>.properties` in the working directory (like solution-finder), else a built-in theme.
    fn load(name: &str) -> Result<Theme, String> {
        let path = format!("theme/{name}.properties");
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => BUILTIN_THEMES
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, t)| (*t).to_owned())
                .ok_or_else(|| format!("Not found color theme: {path}"))?,
        };
        Theme::parse(&text)
    }

    fn parse(text: &str) -> Result<Theme, String> {
        let props = parse_properties(text);
        let get = |key: &str| -> Result<Rgb, String> {
            decode_color(props.get(key).ok_or_else(|| format!("Color theme has no '{key}'"))?)
        };
        let mut colors = [FigColor { normal: [0; 3], clear: [0; 3], piece: [0; 3] }; 9];
        for piece in Piece::ALL {
            let name = format!("{piece:?}");
            colors[piece_color(piece) as usize] =
                FigColor { normal: get(&format!("{name}.normal"))?, clear: get(&format!("{name}.clear"))?, piece: get(&format!("{name}.piece"))? };
        }
        colors[GRAY as usize] = FigColor { normal: get("Gray.normal")?, clear: get("Gray.clear")?, piece: [0; 3] };
        colors[EMPTY as usize] = FigColor { normal: get("Empty")?, clear: [0; 3], piece: [0; 3] };
        let optional = |key: &str, default: Rgb| props.get(key).map(|v| decode_color(v)).transpose().map(|c| c.unwrap_or(default));
        let box_frame = props.get("BoxFrame").map(|v| decode_color(v)).transpose()?;
        Ok(Theme {
            colors,
            border: get("Border")?,
            side_frame: optional("SideFrame", [0x33, 0x33, 0x33])?,
            hold_frame: box_frame.unwrap_or([0xdd, 0xdd, 0xdd]),
            next_frame: box_frame.unwrap_or([0x99, 0x99, 0x99]),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Layout (solution-finder's FigSetting and position deciders)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    No,
    Basic,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

const FIELD_WIDTH_BLOCK: i32 = WIDTH as i32;
const NEXT_BOX_SIZE: i32 = 47;
const NEXT_BOX_MARGIN: i32 = 5;
const NEXT_BLOCK_SIZE: i32 = 10;
const NEXT_BLOCK_MARGIN: i32 = 1;
const FIELD_BLOCK_SIZE: i32 = 32;
const FIELD_BLOCK_MARGIN: i32 = 2;

struct Layout {
    frame: Frame,
    height_block: i32,
}

impl Layout {
    fn field_width_px(&self) -> i32 {
        (FIELD_BLOCK_SIZE + FIELD_BLOCK_MARGIN) * FIELD_WIDTH_BLOCK + FIELD_BLOCK_MARGIN
    }

    fn screen_width(&self) -> i32 {
        match self.frame {
            Frame::No => self.field_width_px(),
            Frame::Right => self.field_width_px() - FIELD_BLOCK_MARGIN + NEXT_BOX_SIZE + NEXT_BOX_MARGIN * 2,
            Frame::Basic => self.field_width_px() - 2 * FIELD_BLOCK_MARGIN + NEXT_BOX_SIZE * 2 + NEXT_BOX_MARGIN * 4,
        }
    }

    fn screen_height(&self) -> i32 {
        (FIELD_BLOCK_SIZE + FIELD_BLOCK_MARGIN) * self.height_block + FIELD_BLOCK_MARGIN
    }

    /// Width of the left (hold) column in `Basic` frames.
    fn hold_left_margin(&self) -> i32 {
        NEXT_BOX_SIZE + 2 * NEXT_BOX_MARGIN - FIELD_BLOCK_MARGIN
    }

    fn left(&self) -> i32 {
        if self.frame == Frame::Basic { self.hold_left_margin() } else { 0 }
    }

    fn field(&self) -> Rect {
        Rect { x: self.left(), y: 0, w: self.field_width_px(), h: self.screen_height() }
    }

    fn in_field(&self, x: i32, y: i32) -> Rect {
        let size = FIELD_BLOCK_SIZE + FIELD_BLOCK_MARGIN;
        Rect {
            x: self.left() + x * size + FIELD_BLOCK_MARGIN,
            y: (self.height_block - y - 1) * size + FIELD_BLOCK_MARGIN,
            w: FIELD_BLOCK_SIZE,
            h: FIELD_BLOCK_SIZE,
        }
    }

    fn hold(&self) -> Rect {
        match self.frame {
            Frame::Basic => Rect { x: NEXT_BOX_MARGIN, y: NEXT_BOX_MARGIN, w: NEXT_BOX_SIZE, h: NEXT_BOX_SIZE },
            _ => Rect {
                x: self.field_width_px() - FIELD_BLOCK_MARGIN + NEXT_BOX_MARGIN,
                y: self.screen_height() - (NEXT_BOX_SIZE + NEXT_BOX_MARGIN),
                w: NEXT_BOX_SIZE,
                h: NEXT_BOX_SIZE,
            },
        }
    }

    fn next(&self, index: i32) -> Rect {
        let x = self.left() + self.field_width_px() - FIELD_BLOCK_MARGIN + NEXT_BOX_MARGIN;
        let y = (NEXT_BOX_SIZE + NEXT_BOX_MARGIN) * index + NEXT_BOX_MARGIN;
        Rect { x, y, w: NEXT_BOX_SIZE, h: NEXT_BOX_SIZE }
    }
}

// ---------------------------------------------------------------------------------------------
// Raster image
// ---------------------------------------------------------------------------------------------

pub(super) struct Image {
    pub(super) w: i32,
    pub(super) h: i32,
    pub(super) rgb: Vec<u8>,
    /// Per-pixel alpha; `None` for the opaque images of the solution-finder style.
    pub(super) alpha: Option<Vec<u8>>,
}

impl Image {
    fn new(w: i32, h: i32) -> Image {
        Image { w, h, rgb: vec![0; (w * h * 3) as usize], alpha: None }
    }

    fn fill_rect(&mut self, r: Rect, c: Rgb) {
        for y in r.y.max(0)..(r.y + r.h).min(self.h) {
            for x in r.x.max(0)..(r.x + r.w).min(self.w) {
                let i = ((y * self.w + x) * 3) as usize;
                self.rgb[i..i + 3].copy_from_slice(&c);
            }
        }
    }

    fn set(&mut self, x: i32, y: i32, c: Rgb) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            let i = ((y * self.w + x) * 3) as usize;
            self.rgb[i..i + 3].copy_from_slice(&c);
        }
    }

    /// `Graphics2D.drawRoundRect` with a 2px stroke (no anti-aliasing): the outline is centered on the
    /// rectangle's edge, so it covers one pixel on each side of it. `arc` is the corner diameter.
    fn stroke_round_rect(&mut self, r: Rect, arc: i32, c: Rgb) {
        let (x0, y0, x1, y1) = (r.x - 1, r.y - 1, r.x + r.w + 1, r.y + r.h + 1);
        for y in y0..y1 {
            for x in x0..x1 {
                let on_stroke = x < x0 + 2 || x >= x1 - 2 || y < y0 + 2 || y >= y1 - 2;
                // Rounded corners (arc 2): the upper ones lose their outermost three pixels, the lower ones
                // only the extreme one (what Java2D's non-anti-aliased fill gives).
                let i = (x - x0).min(x1 - 1 - x);
                let (j, reach) = if y - y0 < y1 - 1 - y { (y - y0, 2) } else { (y1 - 1 - y, 1) };
                if on_stroke && !(arc > 0 && i + j < reach) {
                    self.set(x, y, c);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Bag (next / hold tracking from a quiz comment)
// ---------------------------------------------------------------------------------------------

struct Bag {
    pieces: VecDeque<Piece>,
    hold: Option<Piece>,
}

impl Bag {
    fn use_piece(&mut self, piece: Piece) -> Result<(), String> {
        loop {
            if self.pieces.front() == Some(&piece) {
                self.pieces.pop_front();
                return Ok(());
            } else if self.hold == Some(piece) {
                self.hold = self.pieces.pop_front();
                return Ok(());
            } else if self.hold.is_none() && !self.pieces.is_empty() {
                self.hold = self.pieces.pop_front();
            } else {
                return Err(format!("Piece {piece:?} is not in the next / hold of the quiz (the page order does not match '#Q=')"));
            }
        }
    }

    fn next(&self, count: usize) -> Vec<Piece> {
        self.pieces.iter().take(count).copied().collect()
    }
}

fn parse_piece_char(c: char) -> Result<Piece, String> {
    Ok(match c.to_ascii_uppercase() {
        'T' => Piece::T,
        'I' => Piece::I,
        'L' => Piece::L,
        'J' => Piece::J,
        'S' => Piece::S,
        'Z' => Piece::Z,
        'O' => Piece::O,
        _ => return Err(format!("No enum constant Piece.{}", c.to_ascii_uppercase())),
    })
}

/// Page comments as solution-finder reads them: a comment belongs to the page where it changes
/// (fumen stores it only there), the other pages have an empty one.
fn own_comments(pages: &[Page]) -> Vec<String> {
    let mut prev = "";
    pages
        .iter()
        .map(|p| {
            let own = if p.comment != prev { p.comment.clone() } else { String::new() };
            prev = &p.comment;
            own
        })
        .collect()
}

fn create_bag(comments: &[String], pages: &[Page], start: usize, using: &[Page]) -> Result<Bag, String> {
    // The nearest quiz comment at or before the start page.
    let quiz = (0..=start).rev().find(|&i| comments[i].starts_with("#Q=")).map(|i| (i, &comments[i]));
    match quiz {
        Some((index, comment)) => {
            let chars: Vec<char> = comment.chars().collect();
            let pos = |c: char| chars.iter().position(|&x| x == c);
            let hold_index = pos('[').ok_or("Invalid quiz: no '['")? + 1;
            let hold_char = *chars.get(hold_index).ok_or("Index out of bounds in quiz comment")?;
            let hold = if hold_char == ']' { None } else { Some(parse_piece_char(hold_char)?) };
            let current_index = pos('(').ok_or("Invalid quiz: no '('")? + 1;
            let current = *chars.get(current_index).ok_or("Index out of bounds in quiz comment")?;
            let close = pos(')').ok_or("Invalid quiz: no ')'")?;
            let mut list = vec![parse_piece_char(current)?];
            for &c in &chars[close + 1..] {
                list.push(parse_piece_char(c)?);
            }
            let mut bag = Bag { pieces: list.into(), hold };
            for page in &pages[index..start] {
                if let Some(op) = page.op {
                    bag.use_piece(op.piece)?;
                }
            }
            Ok(bag)
        }
        None => Ok(Bag { pieces: using.iter().filter_map(|p| p.op.map(|o| o.piece)).collect(), hold: None }),
    }
}

// ---------------------------------------------------------------------------------------------
// Frame drawing (solution-finder's Field/NoHold/All FigGenerator)
// ---------------------------------------------------------------------------------------------

struct Painter<'a> {
    theme: &'a Theme,
    layout: Layout,
    /// Draws the hold box.
    with_hold: bool,
    next_count: usize,
}

impl Painter<'_> {
    fn draw_mino(&self, img: &mut Image, piece: Piece, rect: Rect) {
        let color = self.theme.colors[piece_color(piece) as usize].clear;
        let s = shape(piece, Rotation::Spawn);
        let (min_x, max_x) = (s.min_x as i32, s.max_x as i32);
        let mx = (max_x - min_x + 1) as f64 / 2.0 + min_x as f64;
        let (min_y, max_y) = (-(s.max_y as i32), -(s.min_y as i32));
        let my = (max_y - min_y + 1) as f64 / 2.0 + min_y as f64;
        let size = (NEXT_BLOCK_SIZE + NEXT_BLOCK_MARGIN) as f64;
        let cx = rect.x as f64 + rect.w as f64 / 2.0;
        let cy = rect.y as f64 + rect.h as f64 / 2.0;
        for &(px, py) in &s.cells {
            let x = (cx + (px as f64 - mx) * size + NEXT_BLOCK_MARGIN as f64 / 2.0) as i32;
            let y = (cy - (py as f64 + my) * size + NEXT_BLOCK_MARGIN as f64 / 2.0) as i32;
            img.fill_rect(Rect { x, y, w: NEXT_BLOCK_SIZE, h: NEXT_BLOCK_SIZE }, color);
        }
    }

    fn frame(&self, page: &Page, bag: &mut Bag) -> Result<Image, String> {
        let l = &self.layout;
        let t = self.theme;
        let mut img = Image::new(l.screen_width(), l.screen_height());
        if l.frame != Frame::No {
            img.fill_rect(Rect { x: 0, y: 0, w: img.w, h: img.h }, t.side_frame);
        }
        img.fill_rect(l.field(), t.border);

        // Field; a line counts as cleared when it is full with the piece (only if the page locks).
        let cells: Vec<(i32, i32)> = match page.op.filter(|_| page.lock) {
            Some(op) => op.placement().cells().iter().map(|&(x, y)| (x as i32, y as i32)).collect(),
            None => Vec::new(),
        };
        for y in 0..l.height_block {
            let filled = (0..FIELD_WIDTH_BLOCK).all(|x| page.field.get(x as usize, y as usize) != EMPTY || cells.contains(&(x, y)));
            for x in 0..FIELD_WIDTH_BLOCK {
                let c = &t.colors[page.field.get(x as usize, y as usize) as usize];
                img.fill_rect(l.in_field(x, y), if filled { c.clear } else { c.normal });
            }
        }

        // The piece of the page.
        if let Some(op) = page.op {
            let color = t.colors[piece_color(op.piece) as usize].piece;
            for (x, y) in op.placement().cells() {
                img.fill_rect(l.in_field(x as i32, y as i32), color);
            }
            bag.use_piece(op.piece)?;
        }

        if l.frame != Frame::No {
            // Next.
            let next = bag.next(self.next_count);
            for (index, piece) in next.into_iter().enumerate() {
                let rect = l.next(index as i32);
                img.fill_rect(rect, t.colors[EMPTY as usize].normal);
                img.stroke_round_rect(rect, 2, t.next_frame);
                self.draw_mino(&mut img, piece, rect);
            }
            // Hold.
            if self.with_hold {
                let rect = l.hold();
                img.fill_rect(rect, t.colors[EMPTY as usize].normal);
                img.stroke_round_rect(rect, 0, t.hold_frame);
                if let Some(piece) = bag.hold {
                    self.draw_mino(&mut img, piece, rect);
                }
            }
        }
        Ok(img)
    }
}

// ---------------------------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------------------------

fn write_gif(path: &Path, frames: &[Image], delay: u16, infinite: bool) -> Result<(), String> {
    let file = fs::File::create(path).map_err(|e| format!("Failed to output file {}: {e}", path.display()))?;
    let (w, h) = (frames[0].w as u16, frames[0].h as u16);
    let mut encoder = gif::Encoder::new(file, w, h, &[]).map_err(|e| e.to_string())?;
    if infinite {
        encoder.set_repeat(gif::Repeat::Infinite).map_err(|e| e.to_string())?;
    }
    for img in frames {
        let mut palette: Vec<u8> = Vec::new();
        let mut indices = Vec::with_capacity((img.w * img.h) as usize);
        let mut transparent = None;
        for (n, px) in img.rgb.chunks_exact(3).enumerate() {
            // Pixels that are mostly transparent share one palette entry marked transparent.
            if img.alpha.as_ref().is_some_and(|a| a[n] < 128) {
                let index = *transparent.get_or_insert_with(|| {
                    palette.extend_from_slice(&[0, 0, 0]);
                    (palette.len() / 3 - 1) as u8
                });
                indices.push(index);
                continue;
            }
            let at = palette.chunks_exact(3).enumerate().position(|(i, c)| c == px && transparent != Some(i as u8));
            let index = match at {
                Some(i) => i,
                None => {
                    if palette.len() / 3 >= 256 {
                        return Err("Too many colors for a GIF frame".to_owned());
                    }
                    palette.extend_from_slice(px);
                    palette.len() / 3 - 1
                }
            };
            indices.push(index as u8);
        }
        let mut frame = gif::Frame { width: w, height: h, delay, palette: Some(palette), buffer: indices.into(), transparent, ..gif::Frame::default() };
        frame.dispose = gif::DisposalMethod::Keep;
        encoder.write_frame(&frame).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_png(path: &Path, img: &Image) -> Result<(), String> {
    let file = fs::File::create(path).map_err(|e| format!("Failed to output file {}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), img.w as u32, img.h as u32);
    encoder.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = match &img.alpha {
        Some(alpha) => {
            encoder.set_color(png::ColorType::Rgba);
            img.rgb.chunks_exact(3).zip(alpha).flat_map(|(c, &a)| [c[0], c[1], c[2], a]).collect()
        }
        None => {
            encoder.set_color(png::ColorType::Rgb);
            img.rgb.clone()
        }
    };
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&data).map_err(|e| e.to_string())
}

/// `yyyyMMdd_HHmmss` of the current time (UTC).
fn timestamp() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}_{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn remove_extension(path: &str) -> &str {
    let sep = path.rfind(['/', '\\']).map_or(0, |i| i + 1);
    match path[sep..].rfind('.') {
        Some(dot) => &path[..sep + dot],
        None => path,
    }
}

fn bool_option(opts: &Opts, long: &str) -> Result<Option<bool>, String> {
    let Some(v) = opts.get(long) else { return Ok(None) };
    Ok(Some(match v.to_ascii_lowercase().as_str() {
        "true" | "t" | "y" | "ok" | "yes" | "on" | "use" | "allow" | "enable" | "visible" => true,
        "false" | "f" | "n" | "no" | "ng" | "off" | "avoid" | "disable" | "hidden" => false,
        _ => return Err(format!("Cannot parse {long} option: value={v}")),
    }))
}

fn int_option(opts: &Opts, long: &str) -> Result<Option<i32>, String> {
    opts.get(long).map(|v| v.parse::<i32>().map_err(|_| format!("Cannot parse {long} option: value={v}"))).transpose()
}

pub fn fig(args: &[String]) -> Result<(), String> {
    let opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("util fig", "render a fumen as a GIF or PNGs", SPEC));
        return Ok(());
    }
    let hold_option = bool_option(&opts, "hold")?;
    let infinite_loop = bool_option(&opts, "loop")?.unwrap_or(true);
    let output = opts.get("output").unwrap_or("output/fig.gif").to_owned();
    let delay = int_option(&opts, "delay")?.unwrap_or(30);
    if delay <= 0 {
        return Err(format!("Delay should be positive: delay={delay}"));
    }
    let mut frame = match opts.get("frame").map(str::to_ascii_lowercase).as_deref() {
        None | Some("basic") => Frame::Basic,
        Some("no") => Frame::No,
        Some("right") => Frame::Right,
        Some(other) => return Err(format!("Unsupported frame: frame={other}")),
    };
    let png = match opts.get("format").map(str::to_ascii_lowercase).as_deref() {
        None | Some("gif") => false,
        Some("png") => true,
        Some(other) => return Err(format!("Unsupported format: format={other}")),
    };
    let style = match opts.get("style").map(str::to_ascii_lowercase).as_deref() {
        None | Some("sfinder") => None,
        Some("flat") => Some(fig_style::Style::Flat),
        Some("shadow") => Some(fig_style::Style::Shadow),
        Some(other) => return Err(format!("Unsupported style: style={other} (sfinder, flat, shadow)")),
    };
    let tile = int_option(&opts, "tile-size")?.unwrap_or(if style == Some(fig_style::Style::Shadow) { 20 } else { 22 });
    if tile <= 0 {
        return Err(format!("Tile size should be positive: tile-size={tile}"));
    }
    let transparent = bool_option(&opts, "transparent")?.unwrap_or(false);
    let dark = match opts.get("palette").map(str::to_ascii_lowercase).as_deref() {
        None | Some("light") => false,
        Some("dark") => true,
        Some(other) => return Err(format!("Unsupported palette: palette={other} (light, dark)")),
    };
    let line = int_option(&opts, "line")?;
    if line == Some(0) {
        return Err("Line should be positive or -1: line=0".to_owned());
    }

    // Fumen.
    let input = match opts.get("tetfu") {
        Some(t) => t.to_owned(),
        None => {
            let path = opts.get("field-path").unwrap_or("input/field.txt");
            let text = fs::read_to_string(path).map_err(|e| format!("Cannot open field file: {path}: {e}"))?;
            text.lines()
                .map(|l| l.split('#').next().unwrap_or("").trim())
                .find(|l| !l.is_empty())
                .ok_or("Should specify field-definition in field file")?
                .to_owned()
        }
    };
    let pages = fumen::decode(&input)?;
    let start = int_option(&opts, "start")?.unwrap_or(1);
    if start <= 0 {
        return Err(format!("Tetfu-start-page should be 1 <= page: StartPage={start}"));
    }
    if (pages.len() as i64) < start as i64 {
        return Err(format!("Tetfu-start-page is over max page: StartPage={start}"));
    }
    let end = match int_option(&opts, "end")?.unwrap_or(-1) {
        -1 => pages.len() as i32,
        e => e,
    };
    if end < start {
        return Err(format!("Tetfu-end-page should be {start} <= page: EndPage={end}"));
    }
    if (pages.len() as i64) < end as i64 {
        return Err(format!("Tetfu-end-page is over max page: EndPage={end}"));
    }
    let (start_index, end) = ((start - 1) as usize, end as usize);
    let next_count = int_option(&opts, "next")?.map_or(5, |n| n.max(0)) as usize;
    let theme_name = opts.get("color").unwrap_or("default");
    let theme_name = theme_name.strip_prefix(['@', '+']).unwrap_or(theme_name);

    // Settings.adjust().
    let comments = own_comments(&pages);
    let using = &pages[start_index..end];
    let mut with_hold = hold_option.unwrap_or(true);
    if !comments[..=start_index].iter().any(|c| c.starts_with("#Q=")) {
        with_hold = false;
    }
    let mut height = line.unwrap_or(-1);
    if height == -1 {
        let max = using
            .iter()
            .map(|page| {
                let field_height = page.field.used_height() as i32;
                match page.op {
                    Some(op) => field_height.max(op.y as i32 + shape(op.piece, op.rotation).max_y as i32 + 1),
                    None => field_height,
                }
            })
            .max();
        height = (max.unwrap_or(0) + 1).clamp(1, 23);
    }
    if !with_hold && frame == Frame::Basic {
        frame = Frame::Right;
    }
    if frame != Frame::No {
        let can_put = (34 * height + 2 - 5) / 52;
        let count = if with_hold && frame == Frame::Right { next_count as i32 + 1 } else { next_count as i32 };
        if count > can_put {
            let need_px = 52 * count + 5;
            height = ((need_px - 2) as f64 / 34.0).ceil() as i32;
        }
    }
    if height <= 0 {
        return Err(format!("Line should be positive or -1: line={height}"));
    }

    let mut log = Log::new(&opts);
    log.out("# Setup");
    log.out(format!("Version = tetris-finger {}", super::VERSION));
    log.out("");
    log.out("# Generate");
    log.out("  -> Stopwatch start");
    let started = Instant::now();

    let frames = match style {
        Some(style) => {
            log.out(format!("  -> Style = {style:?} (next / hold / theme / frame options are not used)"));
            fig_style::render(using, fig_style::Options { style, tile, transparent, dark, rows: line.filter(|&l| l > 0) })
        }
        None => {
            let theme = Theme::load(theme_name)?;
            let mut bag = create_bag(&comments, &pages, start_index, using)?;
            if comments[start_index + 1..end].iter().any(|c| c.starts_with("#Q=")) {
                log.out("#### WARNING: Contains Quiz in tetfu after start page. ignored");
            }
            let painter = Painter { theme: &theme, layout: Layout { frame, height_block: height }, with_hold, next_count };
            using.iter().map(|page| painter.frame(page, &mut bag)).collect::<Result<Vec<_>, _>>()?
        }
    };

    if png {
        let origin = Path::new(&output);
        let parent = origin.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let base = parent.join(timestamp());
        let mut dir = base.clone();
        let mut suffix = 0;
        while dir.exists() {
            dir = PathBuf::from(format!("{}_{suffix}", base.display()));
            suffix += 1;
        }
        let name = remove_extension(origin.file_name().and_then(|n| n.to_str()).unwrap_or(""));
        let name = if name.is_empty() { "fig" } else { name };
        fs::create_dir_all(&dir).map_err(|e| format!("Failed to make output directory: {}: {e}", dir.display()))?;
        log.out(format!("  .... Output to {}", dir.display()));
        for (i, img) in frames.iter().enumerate() {
            write_png(&dir.join(format!("{name}_{:03}.png", start_index + 1 + i)), img)?;
        }
    } else {
        let mut path = remove_extension(&output).to_owned();
        if path.is_empty() {
            path = "fig".to_owned();
        }
        path.push_str(".gif");
        let path = PathBuf::from(path);
        if path.is_dir() {
            return Err(format!("Cannot specify directory as output file path: Output={output}"));
        }
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        }
        log.out(format!("  .... Output to {}", path.display()));
        write_gif(&path, &frames, delay as u16, infinite_loop)?;
    }
    log.out(format!("  -> Stopwatch stop : avg.time = {} ms [1 counts]", started.elapsed().as_millis()));
    log.save();
    Ok(())
}
