//! `path`: list every perfect clear buildable from the patterns.

use std::path::PathBuf;

use super::common::*;
use tetris_finger::colorfield::{EMPTY, color_piece};
use tetris_finger::field::WIDTH;
use tetris_finger::fumen;
use tetris_finger::path::{self, PathRequest};
use tetris_finger::piece::Piece;

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Value),
    ("P", "page", Kind::Value),
    ("p", "patterns", Kind::Value),
    ("pp", "patterns-path", Kind::Value),
    ("K", "kicks", Kind::Value),
    ("d", "drop", Kind::Value),
    ("H", "hold", Kind::Value),
    ("so", "specified-only", Kind::Value),
    ("c", "clear-line", Kind::Value),
    ("L", "max-layer", Kind::Value),
    ("f", "format", Kind::Value),
    ("k", "key", Kind::Value),
    ("s", "split", Kind::Value),
    ("r", "reserved", Kind::Value),
    ("fp", "field-path", Kind::Value),
    ("lp", "log-path", Kind::Value),
    ("lu", "lut", Kind::Value),
    ("o", "output-base", Kind::Value),
    ("th", "threads", Kind::Value),
    ("cb", "cached-bit", Kind::Value),
];

/// solution-finder's rule: strip the extension; an empty name or a directory gets "path".
pub fn unique_output_path(base: &str) -> PathBuf {
    suffixed_output_path(base, "unique", "txt")
}

/// Same naming rule for the `--max-layer 2` file.
pub fn minimal_output_path(base: &str) -> PathBuf {
    suffixed_output_path(base, "minimal", "txt")
}

fn suffixed_output_path(base: &str, kind: &str, ext: &str) -> PathBuf {
    let sep = base.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let mut name = match base[sep..].rfind('.') {
        Some(dot) => base[..sep + dot].to_owned(),
        None => base.to_owned(),
    };
    if name.is_empty() || name.ends_with('/') || name.ends_with('\\') {
        name.push_str("path");
    }
    PathBuf::from(format!("{name}_{kind}.{ext}"))
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("path", "list every perfect clear buildable from the patterns", SPEC));
        return Ok(());
    }
    let reserved_mode = opts.yes_no("reserved", false)?;
    let mut html = false;
    match opts.get("format").map(str::to_ascii_lowercase).as_deref() {
        None | Some("fumen") => {}
        Some("html" | "link") => html = true,
        Some("csv") => {
            return Err("CSV output was removed: path writes one fumen (v115@...) per solution. \
                        Use `tetris-finger util fumen -M ops` to read the operations."
                .to_owned());
        }
        Some(other) => return Err(format!("Unsupported format: {other} (fumen, html)")),
    }
    // 1: unique only (default), 2: also the minimal set.
    let layer: u8 = match opts.get("max-layer") {
        None | Some("1") => 1,
        Some("2") => 2,
        Some(other) => return Err(format!("--max-layer {other} is not supported (1 or 2)")),
    };
    // `-so yes` (solution-finder's default) selects the minimal set over the given sequences;
    // `-so no` also counts the sequences reachable from them by hold.
    let specified_only = opts.yes_no("specified-only", true)?;

    let mut log = Log::new(&opts);
    let loaded = load_field(&mut opts, SPEC, true)?;
    let height = match opts.int("clear-line")? {
        Some(h) => h as usize,
        None => loaded.file_height.unwrap_or(4),
    };
    // `--reserved yes`: colored (non-gray) cells are not blocks but cells that this very piece must fill.
    let mut base = loaded.field.clone();
    let mut reserved: Vec<(usize, usize, Piece)> = Vec::new();
    if reserved_mode {
        for y in 0..height.min(base.height()) {
            for x in 0..WIDTH {
                if let Some(piece) = color_piece(base.get(x, y)) {
                    reserved.push((x, y, piece));
                    base.set(x, y, EMPTY);
                }
            }
        }
    }
    let field = base.to_field_def(height)?;
    let patterns = load_patterns(&opts)?;
    let hold = use_hold(&opts)?;
    let movement = load_movement(&opts)?;

    log.out("# Setup Field");
    log.out(field.to_text().trim_end());
    log.out("");
    log.out("# Initialize / User-defined");
    log.out(format!("Max clear lines: {}", field.height));
    log.out(format!("Using hold: {}", if hold { "use" } else { "avoid" }));
    log.out(format!("Kicks: {}", movement.rotation_system().name()));
    log.out(format!("Drop: {}", movement.drop_type().name()));
    pattern_summary(&mut log, &patterns);
    log.out("");

    let pool = thread_pool(&opts)?;
    let lut = load_lut(&opts, &field, &mut log)?;
    let request = PathRequest { field: &field, patterns, use_hold: hold, movement: &movement, lut: lut.as_ref(), track_sequences: layer >= 2 || html, specified_only, track_specified: html };
    let mut result = match pool.install(|| path::run(&request)) {
        Ok(r) => r,
        Err(e) => {
            log.out(e.clone());
            log.save();
            return Err(e);
        }
    };

    if reserved_mode {
        let keep: Vec<bool> = result
            .solutions
            .iter()
            .map(|s| {
                let cells = path::solution_cells(&field, &s.operations);
                reserved.iter().all(|&(x, y, p)| cells.contains(&(p, x, y)))
            })
            .collect();
        let mut it = keep.iter();
        result.solutions.retain(|_| *it.next().unwrap());
        for list in [&mut result.covered, &mut result.specified] {
            if !list.is_empty() {
                let mut it = keep.iter();
                list.retain(|_| *it.next().unwrap());
            }
        }
    }

    log.out("# Initialize / System");
    log.out(format!("Version = tetris-finger {}", super::VERSION));
    log.out(format!("Threads = {}", pool.current_num_threads()));
    log.out(format!("Need Pieces = {}", result.stats.need_pieces));
    log.out(format!("Piece pop count = {}", result.stats.pop_count));
    log.out("");
    log.out("# Search");
    log.out(format!("Candidates = {}{}", result.stats.candidates, if result.stats.used_lut { " (from LUT)" } else { "" }));
    log.out(format!("  -> time = {} ms", result.stats.search_time.as_millis()));
    log.out("");

    let unique_path = unique_output_path(opts.get("output-base").unwrap_or("output/path.csv"));
    // One fumen per solution: the field, then one page per piece in build order
    // (pieces lock and lines clear between pages, like the game).
    let output_base = opts.get("output-base").unwrap_or("output/path.csv").to_owned();
    let unique_path = if html { suffixed_output_path(&output_base, "unique", "html") } else { unique_path };
    let all: Vec<usize> = (0..result.solutions.len()).collect();
    let text = if html {
        html_page(&base, &field, &result, &all)
    } else {
        let mut text = String::new();
        for solution in &result.solutions {
            let pages = fumen::pages_from_ops(&base, &solution.operations, "");
            text.push_str(&fumen::encode(&pages));
            text.push('\n');
        }
        text
    };
    write_output(&unique_path, &text)?;

    log.out("# Output file");
    log.out(format!("Found path [unique] = {}", result.solutions.len()));
    log.out(format!("  -> {}", unique_path.display()));
    if layer >= 2 {
        let keep = path::select_minimal(&result.covered);
        let text = if html {
            html_page(&base, &field, &result, &keep)
        } else {
            let mut text = String::new();
            for &i in &keep {
                let pages = fumen::pages_from_ops(&base, &result.solutions[i].operations, "");
                text.push_str(&fumen::encode(&pages));
                text.push('\n');
            }
            text
        };
        let minimal_path = if html { suffixed_output_path(&output_base, "minimal", "html") } else { minimal_output_path(&output_base) };
        write_output(&minimal_path, &text)?;
        log.out(format!("Found path [minimal] = {}", keep.len()));
        log.out(format!("  -> {}", minimal_path.display()));
    }
    log.out("");
    log.out("# Finalize");
    log.out("done");
    log.save();
    Ok(())
}


/// solution-finder's HTML result page: solutions without / with line clears (by how many input
/// sequences each covers), each linking to its fumen, and a link to every solution on one fumen.
fn html_page(base: &tetris_finger::colorfield::ColorField, field: &tetris_finger::field::FieldDef, result: &path::PathResult, indexes: &[usize]) -> String {
    use tetris_finger::colorfield::piece_color;
    let shown = if result.specified.is_empty() { &result.covered } else { &result.specified };
    let total = shown.first().map_or(0, |b| b.len);
    struct Item {
        label: String,
        link: String,
        counter: u64,
        deleted: bool,
        names: String,
        page: fumen::Page,
        order: (bool, usize, Vec<(usize, usize)>),
    }
    let mut items: Vec<Item> = indexes
        .iter()
        .map(|&i| {
            let solution = &result.solutions[i];
            let counter: u64 = shown[i].words.iter().map(|w| w.count_ones() as u64).sum();
            let cells = path::solution_cells(field, &solution.operations);
            // A piece whose blocks skip a row sits across a row that was cleared earlier.
            let deleted = cells.chunks(4).any(|c| {
                let mut rows: Vec<usize> = c.iter().map(|&(_, _, y)| y).collect();
                rows.sort_unstable();
                rows.dedup();
                rows.last().unwrap() - rows[0] + 1 != rows.len()
            });
            let names: String = solution.operations.iter().map(|p| p.piece.name()).collect();
            let percent = if total == 0 { 0.0 } else { counter as f64 / total as f64 * 100.0 };
            let pages = fumen::pages_from_ops(base, &solution.operations, &format!("{percent:.1} % : {names}"));
            let mut drawn = base.clone();
            drawn.rows.resize(tetris_finger::colorfield::FUMEN_HEIGHT, [EMPTY; WIDTH]);
            for &(piece, x, y) in &cells {
                drawn.set(x, y, piece_color(piece));
            }
            let mut page = fumen::Page::new(drawn);
            page.comment = format!("{percent:.1} % : {names}");
            let label = solution.operations.iter().map(|p| format!("{}-{}", p.piece.name(), p.rotation.long_name())).collect::<Vec<_>>().join(" ");
            Item {
                link: format!(
                    "<a href='{}'>{label}</a> / {percent:.1} % <span style='color: #999'>[{counter}]</span>",
                    fumen::url(&fumen::encode(&pages))
                ),
                label,
                counter,
                deleted,
                names,
                page,
                order: (deleted, solution.operations.len(), solution.operations.iter().map(|p| (p.piece.index(), p.rotation.index())).collect()),
            }
        })
        .collect();
    items.sort_by(|a, b| b.counter.cmp(&a.counter).then_with(|| a.order.cmp(&b.order)));
    let mut out = String::from("<!DOCTYPE html>\n<html lang=ja><head><meta charset=\"utf-8\"><title>Path Result</title></head><body>\n<header>\n");
    out.push_str(&format!("<div>{} solutions <span style='color: #999'>[{total} input sequences]</span></div>\n", items.len()));
    if !items.is_empty() {
        let pages: Vec<fumen::Page> = items.iter().map(|i| i.page.clone()).collect();
        out.push_str(&format!("<div><a href='{}'>All solutions</a></div>\n", fumen::url(&fumen::encode(&pages))));
    }
    out.push_str("</header>\n");
    let mut first = true;
    for (deleted, id, title) in [(false, "notdeletedline", "ライン消去なし"), (true, "deletedline", "ライン消去あり")] {
        let group: Vec<&Item> = items.iter().filter(|i| i.deleted == deleted).collect();
        if group.is_empty() {
            continue;
        }
        if !first {
            out.push_str("<hr>\n");
        }
        first = false;
        out.push_str(&format!("<section id='{id}'>\n<h2>{title}</h2>\n"));
        for item in group {
            out.push_str(&format!("<div>{}</div>\n", item.link));
        }
        out.push_str("</section>\n");
    }
    out.push_str("</body>\n</html>\n");
    let _ = items.iter().map(|i| (&i.label, &i.names)).count();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_names_follow_solution_finder() {
        assert_eq!(unique_output_path("output/path.csv"), PathBuf::from("output/path_unique.txt"));
        assert_eq!(unique_output_path("dir/result"), PathBuf::from("dir/result_unique.txt"));
        assert_eq!(unique_output_path("out/"), PathBuf::from("out/path_unique.txt"));
        assert_eq!(unique_output_path("a.b/c"), PathBuf::from("a.b/c_unique.txt"));
    }

    #[test]
    fn short_and_long_options() {
        let args: Vec<String> =
            ["-pp", "x.txt", "--clear-line=4", "-H", "avoid"].iter().map(|s| s.to_string()).collect();
        let m = Opts::parse(SPEC, &args).unwrap();
        assert_eq!(m.get("patterns-path"), Some("x.txt"));
        assert_eq!(m.get("clear-line"), Some("4"));
        assert_eq!(m.get("hold"), Some("avoid"));
        assert!(Opts::parse(SPEC, &["--nope".to_owned()]).is_err());
    }
}
