//! `setup`: every way to fill the fill cells (optionally using margin cells).

use super::common::*;
use rayon::prelude::*;
use std::io::Write;
use tetris_finger::colorfield::{ColorField, EMPTY, FILL, FREE, GRAY, MARGIN, parse_color_names, piece_color};
use tetris_finger::field::{Grid, WIDTH, bit};
use tetris_finger::fumen::{self, Page};
use tetris_finger::piece::{Piece, Placement, Rotation};
use tetris_finger::setup::{self, SetupRequest, SetupSolution};

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Value),
    ("P", "page", Kind::Value),
    ("p", "patterns", Kind::Value),
    ("pp", "patterns-path", Kind::Value),
    ("l", "line", Kind::Value),
    ("c", "combination", Kind::Value),
    ("H", "hold", Kind::Value),
    ("m", "margin", Kind::Value),
    ("F", "free", Kind::Value),
    ("f", "fill", Kind::Value),
    ("K", "kicks", Kind::Value),
    ("d", "drop", Kind::Value),
    ("e", "exclude", Kind::Value),
    ("op", "operate", Kind::Multi),
    ("np", "n-pieces", Kind::Value),
    ("fo", "format", Kind::Value),
    ("s", "split", Kind::Value),
    ("fp", "field-path", Kind::Value),
    ("lp", "log-path", Kind::Value),
    ("o", "output-base", Kind::Value),
    ("th", "threads", Kind::Value),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Exclude {
    None,
    Holes,
    StrictHoles,
}

enum Operation {
    Block(usize, usize),
    Piece(Placement),
    Row(usize),
    Clear,
}

fn parse_operation(s: &str) -> Result<Operation, String> {
    let s = s.trim();
    let bad = || format!("Invalid operation: {s}");
    let (name, rest) = s.split_once('(').ok_or_else(bad)?;
    let args: Vec<i32> = rest
        .trim_end_matches(')')
        .split(',')
        .filter(|a| !a.trim().is_empty())
        .map(|a| a.trim().parse::<i32>().map_err(|_| bad()))
        .collect::<Result<_, _>>()?;
    let name = name.trim();
    match name.to_ascii_lowercase().as_str() {
        "block" if args.len() == 2 => Ok(Operation::Block(args[0] as usize, args[1] as usize)),
        "row" if args.len() == 1 => Ok(Operation::Row(args[0] as usize)),
        "clear" => Ok(Operation::Clear),
        _ => {
            let (p, r) = name.split_once('-').ok_or_else(bad)?;
            let piece = p.chars().next().and_then(Piece::from_char).ok_or_else(bad)?;
            let rotation = Rotation::from_long_name(r).ok_or_else(bad)?;
            if args.len() != 2 {
                return Err(bad());
            }
            Ok(Operation::Piece(Placement { piece, rotation, x: args[0] as i8, y: args[1] as i8 }))
        }
    }
}

/// solution-finder's `--exclude` test, reproduced including its quirks:
/// * the solution field gets the `--operate` operations and then its full rows are cleared;
/// * free cells are subtracted in their *original* coordinates, not moved with cleared rows;
/// * `strict-holes` floods from the top row using only down / sideways moves (never up, and
///   never straight back), visiting down before right before left.
fn has_holes(base: &ColorField, height: usize, solution: &SetupSolution, ops: &[Operation], exclude: Exclude) -> bool {
    if exclude == Exclude::None {
        return false;
    }
    let mut f = ColorField::new(height + 8);
    let mut free = vec![[false; WIDTH]; height];
    for y in 0..height {
        for x in 0..WIDTH {
            f.rows[y][x] = match base.get(x, y) {
                FREE => {
                    free[y][x] = true;
                    EMPTY
                }
                FILL | MARGIN | EMPTY => EMPTY,
                _ => GRAY,
            };
        }
    }
    for p in &solution.placements {
        f.put(p, GRAY);
    }
    for op in ops {
        match op {
            Operation::Block(x, y) => f.set(*x, *y, GRAY),
            Operation::Piece(p) => f.put(p, GRAY),
            Operation::Row(y) => {
                for x in 0..WIDTH {
                    f.set(x, *y, GRAY);
                }
            }
            Operation::Clear => clear_solid(&mut f),
        }
    }
    clear_solid(&mut f);
    let solid = |x: usize, y: usize| f.get(x, y) != EMPTY;
    match exclude {
        Exclude::Holes => (0..WIDTH).any(|x| {
            let top = (0..height).rev().find(|&y| solid(x, y));
            top.is_some_and(|top| (0..top).any(|y| !solid(x, y) && !free[y][x]))
        }),
        Exclude::StrictHoles => {
            #[derive(Clone, Copy, PartialEq)]
            enum From {
                None,
                Left,
                Right,
            }
            fn fill(seen: &mut Vec<[bool; WIDTH]>, h: usize, x: usize, y: usize, from: From) {
                if seen[y][x] {
                    return;
                }
                seen[y][x] = true;
                if y > 0 {
                    fill(seen, h, x, y - 1, From::None);
                }
                if from != From::Right && x + 1 < WIDTH {
                    fill(seen, h, x + 1, y, From::Left);
                }
                if from != From::Left && x > 0 {
                    fill(seen, h, x - 1, y, From::Right);
                }
            }
            let mut seen: Vec<[bool; WIDTH]> = (0..height)
                .map(|y| std::array::from_fn(|x| solid(x, y)))
                .collect();
            for x in 0..WIDTH {
                fill(&mut seen, height, x, height - 1, From::None);
            }
            // Free cells count as filled.
            !(0..height).all(|y| (0..WIDTH).all(|x| seen[y][x] || free[y][x]))
        }
        Exclude::None => false,
    }
}

fn clear_solid(f: &mut ColorField) {
    let h = f.height();
    f.rows.retain(|r| r.iter().any(|&c| c == EMPTY));
    f.rows.resize(h, [EMPTY; WIDTH]);
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("setup", "every way to fill the fill cells", SPEC));
        return Ok(());
    }
    let mut log = Log::new(&opts);
    let loaded = load_field(&mut opts, SPEC, false)?;
    let mut field = loaded.field;

    // Map fumen colors to fill / margin / free.
    let fill_colors = opts.get("fill").map(parse_color_names).transpose()?.unwrap_or_default();
    let margin_colors = opts.get("margin").map(parse_color_names).transpose()?.unwrap_or_default();
    let free_colors = opts.get("free").map(parse_color_names).transpose()?.unwrap_or_default();
    for row in &mut field.rows {
        for c in row.iter_mut() {
            if fill_colors.contains(c) {
                *c = FILL;
            } else if free_colors.contains(c) {
                *c = FREE;
            } else if margin_colors.contains(c) {
                *c = MARGIN;
            }
        }
    }
    let height = match opts.int("line")?.or(loaded.file_height.map(|h| h as i64)) {
        Some(h) if h > 0 => h as usize,
        _ => field.used_height().max(1),
    };
    let blocks: Grid = field.grid_where(height, |c| c != EMPTY && c != FILL && c != MARGIN && c != FREE);
    let fill = field.grid_where(height, |c| c == FILL);
    let margin = field.grid_where(height, |c| c == MARGIN || c == FREE);
    let patterns = load_patterns(&opts)?;
    let hold = use_hold(&opts)?;
    let movement = load_movement(&opts)?;
    let combination = opts.yes_no("combination", false)?;
    let n_pieces = opts.int("n-pieces")?.filter(|&n| n > 0).map(|n| n as usize);
    let exclude = match opts.get("exclude").unwrap_or("none").to_ascii_lowercase().as_str() {
        "none" => Exclude::None,
        "holes" => Exclude::Holes,
        "strict-holes" => Exclude::StrictHoles,
        other => return Err(format!("Unsupported exclude: {other}")),
    };
    let ops: Vec<Operation> = opts.all("operate").unwrap_or(&[]).iter().map(|s| parse_operation(s)).collect::<Result<_, _>>()?;
    let format = opts.get("format").unwrap_or("html").to_ascii_lowercase();
    let split = opts.yes_no("split", false)?;

    log.out("# Setup Field");
    log.out(field.to_text(height).trim_end());
    log.out("");
    log.out("# Initialize / User-defined");
    log.out(format!("Max height: {height}"));
    log.out(format!("Using hold: {}", if hold { "use" } else { "avoid" }));
    log.out(format!("Combination: {}", if combination { "yes" } else { "no" }));
    log.out(format!("Drop: {}", movement.drop_type().name()));
    pattern_summary(&mut log, &patterns);
    log.out("");

    let pool = thread_pool(&opts)?;
    let request = SetupRequest { height, blocks, fill, margin, patterns, combination, n_pieces, use_hold: hold, movement: &movement };
    let start = std::time::Instant::now();
    let result = pool.install(|| setup::run(&request))?;
    let solutions: Vec<&SetupSolution> =
        pool.install(|| result.solutions.par_iter().filter(|s| !has_holes(&field, height, s, &ops, exclude)).collect());

    log.out("# Search");
    log.out(format!("Candidates = {}", result.candidates));
    log.out(format!("  -> time = {} ms", start.elapsed().as_millis()));
    log.out("");

    // Base field for output: blocks in gray, pieces in their colors.
    let mut base = ColorField::new(height);
    for y in 0..height {
        for x in 0..WIDTH {
            if blocks & bit(x, y) != 0 {
                base.rows[y][x] = GRAY;
            }
        }
    }
    let link = |s: &SetupSolution| -> String {
        let data = if split {
            let pages: Vec<Page> = s
                .placements
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let mut f = base.clone();
                    for q in &s.placements[..i] {
                        f.put(q, piece_color(q.piece));
                    }
                    let mut page = Page::new(f);
                    page.op = Some(fumen::PageOp { piece: p.piece, rotation: p.rotation, x: p.x, y: p.y });
                    page.lock = false;
                    page
                })
                .collect();
            fumen::encode(&pages)
        } else {
            let mut f = base.clone();
            for p in &s.placements {
                f.put(p, piece_color(p.piece));
            }
            fumen::single_page(&f, "")
        };
        fumen::url(&data)
    };

    let base_name = opts.get("output-base").unwrap_or("output/setup.html").to_owned();
    if format == "csv" {
        let out = if base_name == "-" { "-".into() } else { with_extension(&base_name, "csv") };
        let mut file = open_output(&out)?;
        file.write_all(b"fumen,use,num-build\n")
            .and_then(|()| write_rows(&pool, &mut file, &solutions, 1 << 10, |text, s| writeln!(text, "{},{},{}", link(s), s.name, s.orders)))
            .and_then(|()| file.flush())
            .map_err(|e| format!("Failed to output file {}: {e}", out.display()))?;
    } else {
        let mut html = String::from(
            "<!DOCTYPE html>\n<html lang=\"ja\"><head><meta charset=\"UTF-8\"><title>tetris-finger setup</title></head><body>\n",
        );
        html.push_str(&format!("<h1>{} solutions</h1>\n", solutions.len()));
        // Group by filled shape (column heights).
        let mut groups: Vec<(Grid, Vec<&SetupSolution>)> = Vec::new();
        let mut place: rustc_hash::FxHashMap<Grid, usize> = rustc_hash::FxHashMap::default();
        for s in &solutions {
            let key = s.grid();
            let at = *place.entry(key).or_insert_with(|| {
                groups.push((key, Vec::new()));
                groups.len() - 1
            });
            groups[at].1.push(s);
        }
        for (shape, group) in &groups {
            let filled = *shape | blocks;
            let heights: String = (0..WIDTH)
                .map(|x| (0..height).filter(|&y| filled & bit(x, y) != 0).count().to_string())
                .collect();
            html.push_str(&format!("<section><h2>{heights}</h2><pre>"));
            for y in (0..height).rev() {
                for x in 0..WIDTH {
                    html.push(if filled & bit(x, y) != 0 { 'X' } else { '_' });
                }
                html.push('\n');
            }
            html.push_str("</pre><ul>\n");
            let line = |s: &&SetupSolution| format!("<li><a href=\"{}\" target=\"_blank\">{} [{}]</a></li>\n", link(s), s.name, s.orders);
            html.push_str(&pool.install(|| group.par_iter().map(line).collect::<Vec<_>>()).concat());
            html.push_str("</ul></section>\n");
        }
        html.push_str("</body></html>\n");
        write_output(&with_extension(&base_name, "html"), &html)?;
    }

    log.out("# Output");
    log.out(format!("Found solutions = {}", solutions.len()));
    log.out("");
    log.out("# Finalize");
    log.out("done");
    log.save();
    Ok(())
}
