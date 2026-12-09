//! Extra looks for `util fig` (`--style flat` / `--style shadow`).
//!
//! These are tetris-finger's own styles; they are not part of solution-finder, so there is nothing to
//! compare pixels with (tests/compat.rs checks sampled pixels and the image size instead).
//!
//! * `flat`: block faces with a lighter strip along the top edge, on a light background; the image is
//!   exactly the field (10 columns, no margin).
//! * `shadow`: the same blocks with a translucent drop shadow, a one-tile margin around the field, and
//!   cleared lines drawn in a slightly different color. `--palette light|dark` picks the colors.
//!
//! Page comments are not drawn (there is no font renderer).

use super::fig::Image;
use tetris_finger::colorfield::{EMPTY, GRAY, piece_color};
use tetris_finger::field::WIDTH;
use tetris_finger::fumen::Page;
use tetris_finger::piece::Piece;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Style {
    Flat,
    Shadow,
}

#[derive(Clone, Copy)]
pub(super) struct Options {
    pub style: Style,
    pub tile: i32,
    pub transparent: bool,
    pub dark: bool,
    /// Rows drawn; `None` fits the tallest page.
    pub rows: Option<i32>,
}

/// Face, top strip, and face in a cleared line.
#[derive(Clone, Copy)]
struct Tone {
    normal: u32,
    light: u32,
    clear: u32,
}

const fn tone(normal: u32, light: u32, clear: u32) -> Tone {
    Tone { normal, light, clear }
}

/// Indexed like `PIECES` followed by gray.
const LIGHT: [Tone; 8] = [
    tone(0x41afde, 0x43d3ff, 0x3bbcf5), // I
    tone(0xb451ac, 0xe56add, 0xcc5fc4), // T
    tone(0x66c65c, 0x88ee86, 0x72d467), // S
    tone(0xef624d, 0xff9484, 0xf97563), // Z
    tone(0xef9535, 0xffbf60, 0xf9a54b), // L
    tone(0x1983bf, 0x1ba6f9, 0x1893de), // J
    tone(0xf7d33e, 0xfff952, 0xf9de49), // O
    tone(0x686868, 0x949494, 0x848484), // gray
];

const DARK: [Tone; 8] = [
    tone(0x42afe1, 0x6ceaff, 0x5cc7f9),
    tone(0x9739a2, 0xd958e9, 0xb94bc6),
    tone(0x51b84d, 0x84f880, 0x70d36d),
    tone(0xeb4f65, 0xff7f79, 0xf96c67),
    tone(0xf38927, 0xffba59, 0xf99e4c),
    tone(0x1165b5, 0x339bff, 0x2c84da),
    tone(0xf6d03c, 0xffff7f, 0xf9df6c),
    tone(0x868686, 0xdddddd, 0xbdbdbd),
];

const PIECES: [Piece; 7] = [Piece::I, Piece::T, Piece::S, Piece::Z, Piece::L, Piece::J, Piece::O];

fn tone_index(color: u8) -> Option<usize> {
    if color == GRAY {
        return Some(7);
    }
    PIECES.iter().position(|&p| piece_color(p) == color)
}

fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Working canvas with alpha (`Image` has none).
struct Canvas {
    w: i32,
    h: i32,
    px: Vec<[u8; 4]>,
}

impl Canvas {
    fn new(w: i32, h: i32, background: [u8; 4]) -> Canvas {
        Canvas { w, h, px: vec![background; (w * h) as usize] }
    }

    /// Fills the inclusive rectangle `x0..=x1`, `y0..=y1` with `color` (source-over blending).
    fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: [u8; 4]) {
        for y in y0.max(0)..=y1.min(self.h - 1) {
            for x in x0.max(0)..=x1.min(self.w - 1) {
                let dst = &mut self.px[(y * self.w + x) as usize];
                *dst = over(*dst, color);
            }
        }
    }

    fn into_image(self, transparent: bool) -> Image {
        let mut rgb = Vec::with_capacity(self.px.len() * 3);
        let mut alpha = Vec::with_capacity(self.px.len());
        for p in &self.px {
            rgb.extend_from_slice(&p[..3]);
            alpha.push(p[3]);
        }
        Image { w: self.w, h: self.h, rgb, alpha: transparent.then_some(alpha) }
    }
}

fn over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let sa = src[3] as u32;
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let da = dst[3] as u32;
    // out_a = sa + da (1 - sa); colors are un-premultiplied.
    let out_a = sa * 255 + da * (255 - sa);
    let mut out = [0u8; 4];
    for i in 0..3 {
        let num = src[i] as u32 * sa * 255 + dst[i] as u32 * da * (255 - sa);
        out[i] = ((num + out_a / 2) / out_a) as u8;
    }
    out[3] = ((out_a + 127) / 255) as u8;
    out
}

fn opaque(c: u32) -> [u8; 4] {
    let [r, g, b] = rgb(c);
    [r, g, b, 255]
}

/// Rows needed by a page: the field plus the piece it places.
fn page_rows(page: &Page) -> i32 {
    page.field_with_piece().used_height() as i32
}

pub(super) fn render(pages: &[Page], opts: Options) -> Vec<Image> {
    let tallest = pages.iter().map(page_rows).max().unwrap_or(0);
    // `flat` keeps one empty row above the stack, `shadow` draws its own margin.
    let rows = opts.rows.unwrap_or(match opts.style {
        Style::Flat => tallest + 1,
        Style::Shadow => tallest.max(1),
    });
    let rows = rows.clamp(1, 23);
    pages.iter().map(|page| draw(page, opts, rows)).collect()
}

fn draw(page: &Page, opts: Options, rows: i32) -> Image {
    let tones = if opts.dark { &DARK } else { &LIGHT };
    let t = opts.tile;
    let field = page.field_with_piece();
    let width = WIDTH as i32;
    let color_at = |x: i32, y: i32| field.get(x as usize, y as usize);
    let filled = |x: i32, y: i32| color_at(x, y) != EMPTY;

    let background = match (opts.style, opts.dark) {
        (Style::Flat, _) => 0xf3f3ed,
        (Style::Shadow, false) => 0xffffff,
        (Style::Shadow, true) => 0x313338,
    };
    let bg = if opts.transparent { [rgb(background)[0], rgb(background)[1], rgb(background)[2], 0] } else { opaque(background) };

    match opts.style {
        Style::Flat => {
            let (w, h) = (t * width, t * rows);
            let mut canvas = Canvas::new(w, h, bg);
            let strip = (t as f64 / 5.0).round() as i32;
            for pass in 0..2 {
                for y in 0..rows {
                    for x in 0..width {
                        let Some(i) = tone_index(color_at(x, y)).filter(|_| filled(x, y)) else { continue };
                        let top = h - (y + 1) * t;
                        if pass == 0 {
                            canvas.rect(x * t, top - strip, (x + 1) * t - 1, top + t - 1, opaque(tones[i].light));
                        } else {
                            canvas.rect(x * t, top, (x + 1) * t - 1, top + t - 1, opaque(tones[i].normal));
                        }
                    }
                }
            }
            canvas.into_image(opts.transparent)
        }
        Style::Shadow => {
            let (w, h) = (t * (width + 1), t * (rows + 3));
            let mut canvas = Canvas::new(w, h, bg);
            let top_of = |y: i32| (rows - y + 1) * t;
            let shadow = if opts.dark { [0x09, 0x09, 0x09, 0x38] } else { [0x6f, 0x6f, 0x6f, 0x17] };
            for y in 0..rows {
                for x in 0..width {
                    if filled(x, y) {
                        let (dx, dy) = (t / 4, t * 2 / 5);
                        canvas.rect(x * t + dx, top_of(y) + dy, (x + 1) * t + dx - 1, top_of(y) + t + dy - 1, shadow);
                    }
                }
            }
            let strip = t / 5;
            for y in 0..rows {
                for x in 0..width {
                    if let Some(i) = tone_index(color_at(x, y)).filter(|_| filled(x, y)) {
                        canvas.rect(x * t, top_of(y) - strip, (x + 1) * t - 1, top_of(y) + t - 1, opaque(tones[i].light));
                    }
                }
            }
            for y in 0..rows {
                let cleared = page.lock && (0..width).all(|x| filled(x, y));
                for x in 0..width {
                    if let Some(i) = tone_index(color_at(x, y)).filter(|_| filled(x, y)) {
                        let c = if cleared { tones[i].clear } else { tones[i].normal };
                        canvas.rect(x * t, top_of(y), (x + 1) * t - 1, top_of(y) + t - 1, opaque(c));
                    }
                }
            }
            canvas.into_image(opts.transparent)
        }
    }
}
