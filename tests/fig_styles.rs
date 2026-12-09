//! `util fig --style flat|shadow`: tetris-finger's own looks (not part of solution-finder), so the
//! checks are structural: image size, the color at the center of every cell, shadow and transparency.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tetris_finger::colorfield::{EMPTY, GRAY, piece_color};
use tetris_finger::field::WIDTH;
use tetris_finger::fumen;
use tetris_finger::piece::Piece;

/// Same fumen as the `fig_*` cases (page 2 stacks T and O pieces on the field).
fn fumen_text() -> String {
    let text = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/fig_fumens.txt")).unwrap();
    text.lines().next().unwrap().trim().to_owned()
}

fn normal(piece: Piece, dark: bool) -> [u8; 3] {
    let hex = match (piece, dark) {
        (Piece::I, false) => 0x41afde,
        (Piece::T, false) => 0xb451ac,
        (Piece::S, false) => 0x66c65c,
        (Piece::Z, false) => 0xef624d,
        (Piece::L, false) => 0xef9535,
        (Piece::J, false) => 0x1983bf,
        (Piece::O, false) => 0xf7d33e,
        (Piece::I, true) => 0x42afe1,
        (Piece::T, true) => 0x9739a2,
        (Piece::S, true) => 0x51b84d,
        (Piece::Z, true) => 0xeb4f65,
        (Piece::L, true) => 0xf38927,
        (Piece::J, true) => 0x1165b5,
        (Piece::O, true) => 0xf6d03c,
    };
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

struct Png {
    w: usize,
    h: usize,
    channels: usize,
    data: Vec<u8>,
}

impl Png {
    fn at(&self, x: usize, y: usize) -> &[u8] {
        let i = (y * self.w + x) * self.channels;
        &self.data[i..i + self.channels]
    }
}

fn decode_png(path: &Path) -> Png {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).unwrap()));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    let channels = info.color_type.samples();
    Png { w: info.width as usize, h: info.height as usize, channels, data: buf }
}

/// Runs `util fig` for page 2 as a PNG and returns the written file.
fn render_png(tag: &str, extra: &[&str]) -> (PathBuf, PathBuf) {
    let tmp = std::env::temp_dir().join(format!("tf-figstyle-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tetris-finger"))
        .args(["util", "fig", "-t", &fumen_text(), "-F", "png", "-s", "2", "-e", "2", "-lp", "/dev/null", "-o"])
        .arg(tmp.join("fig"))
        .args(extra)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let dir = fs::read_dir(&tmp).unwrap().map(|e| e.unwrap().path()).find(|p| p.is_dir()).unwrap();
    let file = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    (tmp, file)
}

fn page() -> (tetris_finger::colorfield::ColorField, usize) {
    let pages = fumen::decode(&fumen_text()).unwrap();
    let field = pages[1].field_with_piece();
    let rows = field.used_height();
    (field, rows)
}

fn piece_of(color: u8) -> Option<Piece> {
    Piece::ALL.into_iter().find(|&p| piece_color(p) == color)
}

#[test]
fn flat_cells_have_face_color() {
    let (field, used) = page();
    let (tmp, file) = render_png("flat", &["-S", "flat"]);
    let png = decode_png(&file);
    let tile = 22;
    let rows = used + 1;
    assert_eq!((png.w, png.h), (tile * WIDTH, tile * rows));
    let mut seen = 0;
    for y in 0..rows {
        for x in 0..WIDTH {
            let (cx, cy) = (x * tile + tile / 2, (rows - 1 - y) * tile + tile / 2);
            let want = match field.get(x, y) {
                EMPTY => [0xf3, 0xf3, 0xed],
                GRAY => [0x68, 0x68, 0x68],
                c => normal(piece_of(c).unwrap(), false),
            };
            assert_eq!(png.at(cx, cy), want, "cell ({x},{y})");
            seen += (field.get(x, y) != EMPTY) as usize;
        }
    }
    assert!(seen > 0);
    // The lighter strip above a cell that has an empty cell over it.
    let top = (0..WIDTH).flat_map(|x| (0..rows).map(move |y| (x, y))).find(|&(x, y)| field.get(x, y) != EMPTY && field.get(x, y + 1) == EMPTY).unwrap();
    let c = field.get(top.0, top.1);
    if let Some(p) = piece_of(c) {
        let strip_y = (rows - 1 - top.1) * tile - 2;
        assert_ne!(png.at(top.0 * tile + tile / 2, strip_y), normal(p, false), "strip above the stack");
        assert_ne!(png.at(top.0 * tile + tile / 2, strip_y), [0xf3, 0xf3, 0xed], "strip is not background");
    }
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn shadow_has_margin_shadow_and_palette() {
    let (field, used) = page();
    for (dark, bg) in [(false, [0xff, 0xff, 0xff]), (true, [0x31, 0x33, 0x38])] {
        let (tmp, file) = render_png(if dark { "shadow-dark" } else { "shadow-light" }, &["-S", "shadow", "-pl", if dark { "dark" } else { "light" }]);
        let png = decode_png(&file);
        let tile = 20;
        assert_eq!((png.w, png.h), (tile * (WIDTH + 1), tile * (used + 3)));
        for y in 0..used {
            for x in 0..WIDTH {
                let (cx, cy) = (x * tile + tile / 2, (used - y + 1) * tile + tile / 2);
                if let Some(p) = piece_of(field.get(x, y)) {
                    assert_eq!(png.at(cx, cy), normal(p, dark), "cell ({x},{y}) dark={dark}");
                }
            }
        }
        assert_eq!(png.at(png.w - 1, 0), bg, "background dark={dark}");
        // The shadow of the bottom-left block falls below and to the right of it: not the background.
        let (x, y) = (0..WIDTH).flat_map(|x| (0..used).map(move |y| (x, y))).find(|&(x, y)| field.get(x, y) != EMPTY && field.get(x + 1, y) == EMPTY && (y == 0 || field.get(x + 1, y - 1) == EMPTY)).unwrap();
        let (sx, sy) = ((x + 1) * tile + tile / 4 - 2, (used - y + 2) * tile + tile * 2 / 5 - 2);
        assert_ne!(png.at(sx, sy), bg, "shadow at ({sx},{sy}) dark={dark}");
        let _ = fs::remove_dir_all(tmp);
    }
}

#[test]
fn transparent_background() {
    let (tmp, file) = render_png("transparent", &["-S", "shadow", "-tr", "yes"]);
    let png = decode_png(&file);
    assert_eq!(png.channels, 4);
    assert_eq!(png.at(png.w - 1, 0)[3], 0, "corner is transparent");
    let (_, used) = page();
    let c = png.at(10, (used + 1) * 20 + 10);
    assert_eq!(c[3], 255, "a block stays opaque");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn gif_marks_transparent_pixels() {
    let tmp = std::env::temp_dir().join(format!("tf-figstyle-{}-gif", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tetris-finger"))
        .args(["util", "fig", "-t", &fumen_text(), "-S", "flat", "-tr", "yes", "-lp", "/dev/null", "-o"])
        .arg(tmp.join("fig"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let bytes = fs::read(tmp.join("fig.gif")).unwrap();
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = options.read_info(&bytes[..]).unwrap();
    let mut frames = 0;
    while let Some(frame) = decoder.read_next_frame().unwrap() {
        frames += 1;
        assert!(frame.transparent.is_some(), "frame {frames} has a transparent index");
        assert_eq!(frame.buffer[3], 0, "top-left pixel of frame {frames} is transparent");
    }
    assert_eq!(frames, fumen::decode(&fumen_text()).unwrap().len());
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn unknown_style_is_rejected() {
    let out = Command::new(env!("CARGO_BIN_EXE_tetris-finger")).args(["util", "fig", "-t", &fumen_text(), "-S", "neon", "-lp", "/dev/null"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Unsupported style"));
}
