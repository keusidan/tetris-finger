//! `util seq` and `util fumen`.


use super::common::*;
use tetris_finger::colorfield::{ColorField, EMPTY, FUMEN_HEIGHT, parse_color_names, piece_color};
use tetris_finger::field::WIDTH;
use tetris_finger::fumen::{self, Page};

pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("seq") => super::seq::seq(&args[1..]),
        Some("fumen") => fumen_util(&args[1..]),
        Some("fig") => Err("util fig (image output) is not implemented".to_owned()),
        _ => Err("usage: tetris-finger util <seq|fumen> [OPTIONS]".to_owned()),
    }
}

const FUMEN_SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Multi),
    ("M", "mode", Kind::Value),
    ("f", "filter", Kind::Value),
    ("o", "output-base", Kind::Value),
    ("lp", "log-path", Kind::Value),
    ("fp", "field-path", Kind::Value),
];

/// All locked pieces of a fumen, on its first page, in original coordinates.
/// Placements of the pieces that are not filtered out, converted like solution-finder's
/// `OperationTransform` does: each piece is first expressed by its lowest cell in rows that never
/// disappear (`y_key`), then moved down by the rows already cleared below it once the filtered
/// pieces are gone (so lines that no longer clear change the pieces' heights). A piece that
/// straddles a cleared row keeps solution-finder's result, which is not always where it rests.
fn filter_placements(pages: &[Page], filtered: &[u8]) -> Result<Vec<(tetris_finger::piece::Placement, String)>, String> {
    let first = &pages[0];
    let blank = || {
        let mut f = first.field.clone();
        f.rows.resize(64, [EMPTY; WIDTH]);
        f
    };
    // Clears the rows that are full (they stay in `cleared`, indexed by absolute row).
    fn clear_full(field: &ColorField, rows: &mut Vec<usize>, cleared: &mut [bool; 64]) {
        rows.retain(|&r| {
            let full = field.rows[r].iter().all(|&c| c != EMPTY);
            if full {
                cleared[r] = true;
            }
            !full
        });
    }
    // Pass 1: every piece with its lowest cell and axis offset in absolute rows.
    let mut field = blank();
    let mut rows: Vec<usize> = (0..64).collect();
    let mut cleared = [false; 64];
    let mut keyed = Vec::new();
    for page in pages {
        if !page.lock {
            continue;
        }
        if let Some(op) = page.op {
            clear_full(&field, &mut rows, &mut cleared);
            let placement = op.placement();
            let cells = placement.cells();
            let lowest = cells.iter().map(|&(_, y)| y).min().ok_or("Piece without cells")?;
            let absolute_lowest = *rows.get(lowest as usize).ok_or("Piece out of range")?;
            let y_key = absolute_lowest as i32 + (placement.y as i32 - lowest as i32);
            for (x, y) in cells {
                let oy = *rows.get(y as usize).ok_or("Piece out of range")?;
                field.rows[oy][x as usize] = piece_color(op.piece);
            }
            keyed.push((placement, y_key, page.comment.clone()));
        }
        if page.rise || page.mirror {
            break;
        }
    }
    // Pass 2: place the kept pieces again.
    let mut field = blank();
    let mut rows: Vec<usize> = (0..64).collect();
    let mut cleared = [false; 64];
    let mut kept = Vec::new();
    for (placement, y_key, comment) in keyed {
        if filtered.contains(&piece_color(placement.piece)) {
            continue;
        }
        clear_full(&field, &mut rows, &mut cleared);
        let below = (0..y_key.max(0) as usize).filter(|&r| r < 64 && cleared[r]).count() as i32;
        let y = y_key - below;
        if y < 0 {
            return Err("Piece is inside a cleared line".to_owned());
        }
        let mut moved = placement;
        moved.y = y as i8;
        for (x, cy) in moved.cells() {
            let oy = *rows.get(cy as usize).ok_or("Piece out of range")?;
            field.rows[oy][x as usize] = piece_color(placement.piece);
        }
        kept.push((moved, comment));
    }
    Ok(kept)
}

fn reduce(pages: &[Page]) -> Result<Page, String> {
    let first = &pages[0];
    let mut field = first.field.clone();
    field.rows.resize(64, [EMPTY; WIDTH]);
    // Visible row -> original row.
    let mut rows: Vec<usize> = (0..64).collect();
    let mut full = [false; 64];
    for page in pages {
        if let Some(op) = page.op.filter(|_| page.lock) {
            for (x, y) in op.placement().cells() {
                let oy = *rows.get(y as usize).ok_or("Piece out of range")?;
                field.rows[oy][x as usize] = piece_color(op.piece);
            }
            for &oy in rows.iter() {
                if field.rows[oy].iter().all(|&c| c != EMPTY) {
                    full[oy] = true;
                }
            }
            rows.retain(|&oy| !full[oy]);
        }
        if page.rise || page.mirror {
            break;
        }
    }
    if field.used_height() > FUMEN_HEIGHT {
        return Err("Reduced field is higher than 23 rows".to_owned());
    }
    field.rows.truncate(FUMEN_HEIGHT);
    let mut page = Page::new(field);
    page.comment = first.comment.clone();
    Ok(page)
}

fn fumen_util(args: &[String]) -> Result<(), String> {
    let opts = Opts::parse(FUMEN_SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("util fumen", "convert fumen (reduce, remove-comment, filter)", FUMEN_SPEC));
        return Ok(());
    }
    let inputs: Vec<String> = match opts.all("tetfu") {
        Some(v) => v.to_vec(),
        None => {
            let path = opts.get("field-path").unwrap_or("input/field.txt");
            std::fs::read_to_string(path)
                .map_err(|e| format!("Cannot open {path}: {e}"))?
                .split_whitespace()
                .filter(|s| s.contains("115@"))
                .map(str::to_owned)
                .collect()
        }
    };
    let mode = opts.get("mode").ok_or("Specify --mode (reduce, remove-comment, filter, text, ops)")?.to_ascii_lowercase();
    for input in inputs {
        let pages = fumen::decode(&input)?;
        let out = match mode.as_str() {
            "reduce" => fumen::encode(&[reduce(&pages)?]),
            "text" => {
                let f = pages[0].field_with_piece();
                let h = f.used_height().max(1);
                println!("{}", f.to_text(h).trim_end().replace('\n', "/"));
                continue;
            }
            "ops" => {
                // Piece operations in solution-finder notation (`T,0,4,1;...`), coordinates
                // relative to the field when each piece is placed.
                let ops: Vec<String> = pages.iter().filter_map(|p| p.op).map(|op| op.placement().to_string()).collect();
                println!("{}", ops.join(";"));
                continue;
            }
            "remove-comment" => {
                let pages: Vec<Page> = pages.into_iter().map(|mut p| {
                    p.comment.clear();
                    p
                }).collect();
                fumen::encode(&pages)
            }
            "filter" => {
                let colors = parse_color_names(opts.get("filter").ok_or("Specify --filter")?)?;
                let reduced_base: ColorField = pages[0].field.clone();
                let kept = filter_placements(&pages, &colors)?;
                let placements: Vec<_> = kept.iter().map(|(p, _)| *p).collect();
                let mut filtered_pages = fumen::pages_from_ops(&reduced_base, &placements, &pages[0].comment);
                if !kept.is_empty() {
                    // Each page keeps its own comment, the first kept page's included.
                    for (page, (_, comment)) in filtered_pages.iter_mut().zip(&kept) {
                        page.comment = comment.clone();
                    }
                }
                fumen::encode(&filtered_pages)
            }
            other => return Err(format!("Unsupported mode: {other}")),
        };
        println!("{out}");
    }
    Ok(())
}
