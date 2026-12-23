//! `spin`: piece sets that complete a T-spin on the field.

use super::common::*;
use rayon::prelude::*;
use std::io::Write;
use tetris_finger::colorfield::{ColorField, EMPTY, piece_color};
use tetris_finger::field::{Grid, WIDTH};
use tetris_finger::fumen::{self, Page};
use tetris_finger::pattern::Sequences;
use tetris_finger::piece::{Piece, Placement};
use tetris_finger::reach::{DropType, Movement, TSpin, TSpinName};
use tetris_finger::spin::{self, Mark, Placed, Side, SpinRequest, SpinSolution};

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Value),
    ("P", "page", Kind::Value),
    ("p", "patterns", Kind::Value),
    ("pp", "patterns-path", Kind::Value),
    ("fb", "fill-bottom", Kind::Value),
    ("ft", "fill-top", Kind::Value),
    ("m", "margin-height", Kind::Value),
    ("c", "line", Kind::Value),
    ("r", "roof", Kind::Value),
    ("mr", "max-roof", Kind::Value),
    ("f", "filter", Kind::Value),
    ("s", "split", Kind::Value),
    ("ms", "max-solutions", Kind::Value),
    ("or", "order", Kind::Value),
    ("cj", "csv-java", Kind::Flag),
    ("mc", "mirror-check", Kind::Flag),
    ("fo", "format", Kind::Value),
    ("K", "kicks", Kind::Value),
    ("fp", "field-path", Kind::Value),
    ("lp", "log-path", Kind::Value),
    ("o", "output-base", Kind::Value),
    ("th", "threads", Kind::Value),
];

fn label(p: &Placement) -> String {
    format!("{}-{}", p.piece.name(), p.rotation.long_name())
}

fn kind_name(s: &SpinSolution) -> &'static str {
    match s.lines {
        1 => "Single",
        2 => "Double",
        3 => "Triple",
        _ => "Zero",
    }
}

/// Writes one entry per solution, made in parallel and written in order.
fn write_lines(
    pool: &rayon::ThreadPool,
    out: &mut dyn Write,
    solutions: &[usize],
    line: impl Fn(&mut Vec<u8>, usize) -> std::io::Result<()> + Sync,
) -> std::io::Result<()> {
    // Only one part is in memory at a time.
    for part in solutions.chunks(1 << 17) {
        let blocks: Vec<std::io::Result<Vec<u8>>> = pool.install(|| {
            part.par_chunks(1 << 10)
                .map(|ids| {
                    let mut text = Vec::new();
                    ids.iter().try_for_each(|&i| line(&mut text, i))?;
                    Ok(text)
                })
                .collect()
        });
        for block in blocks {
            out.write_all(&block?)?;
        }
    }
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("spin", "piece sets that complete a T-spin", SPEC));
        return Ok(());
    }
    let mut log = Log::new(&opts);
    let loaded = load_field(&mut opts, SPEC, false)?;
    let field = loaded.field;
    let used = field.used_height();

    let fill_bottom = opts.int("fill-bottom")?.unwrap_or(0).max(0) as usize;
    let fill_top = match opts.int("fill-top")?.unwrap_or(-1) {
        n if n < 0 => used,
        n => n as usize,
    };
    let margin = match opts.int("margin-height")?.unwrap_or(-1) {
        n if n < 0 => fill_top + 2,
        n => n as usize,
    };
    if fill_top <= fill_bottom {
        return Err(format!("fill-top ({fill_top}) should be greater than fill-bottom ({fill_bottom})"));
    }
    if margin < fill_top {
        return Err(format!("margin-height ({margin}) should be fill-top ({fill_top}) or more"));
    }
    let required_lines = opts.int("line")?.unwrap_or(2);
    if !(1..=3).contains(&required_lines) {
        return Err(format!("line should be 1 <= line <= 3: line={required_lines}"));
    }
    let search_roof = opts.yes_no("roof", true)?;
    let max_roof = match opts.int("max-roof")?.unwrap_or(-1) {
        n if n < 0 => None,
        n => Some(n as usize),
    };
    let filter = opts.get("filter").unwrap_or("strict").to_ascii_lowercase();
    let keep = |m: Mark| match filter.as_str() {
        "strict" => m == Mark::Spin,
        "ignore-t" => m != Mark::Unbuildable,
        _ => true,
    };
    if !matches!(filter.as_str(), "strict" | "ignore-t" | "none") {
        return Err(format!("Unsupported filter: {filter} (strict, ignore-t, none)"));
    }
    let csv_java = opts.has("csv-java");
    let format = opts.get("format").unwrap_or(if csv_java { "csv" } else { "html" }).to_ascii_lowercase();
    if csv_java && format != "csv" {
        return Err(format!("--csv-java writes a CSV file, but --format is {format}"));
    }
    let mirror_check = opts.has("mirror-check");
    if mirror_check && (csv_java || format != "csv") {
        return Err("--mirror-check needs --format csv (it adds a column)".to_owned());
    }
    let split = opts.yes_no("split", false)?;
    let max_solutions = opts.count_or_all("max-solutions", None)?;
    // `--csv-java` lists solutions by priority like solution-finder unless `--order` says otherwise.
    let order = opts.get("order").unwrap_or(if csv_java { "priority" } else { "default" }).to_ascii_lowercase();
    if !matches!(order.as_str(), "default" | "priority" | "sorted") {
        return Err(format!("Unsupported order: {order} (default, priority, sorted)"));
    }

    let patterns = load_patterns(&opts)?;
    let longest = patterns.iter().map(|p| p.len()).max().unwrap_or(0);
    let counters = Sequences::new(patterns.clone(), longest).maximal_counters();
    let [counter] = counters.as_slice() else {
        return Err("Should specify only one combination".to_owned());
    };
    if counter.total() <= 1 {
        return Err("Specified piece size should be greater than 1".to_owned());
    }
    let kicks = tetris_finger::kicks::RotationSystem::load(opts.get("kicks").unwrap_or("srs"))?;
    let mut movement = Movement::new(kicks, DropType::Softdrop)?;
    if mirror_check {
        movement = movement.with_mirror_check();
    }

    let grid: Grid = field.grid_where(margin, |c| c != EMPTY);

    log.out("# Setup Field");
    log.out(field.to_text(used.max(1)).trim_end());
    log.out("");
    log.out("# Initialize / User-defined");
    log.out(format!("Fill: [{fill_bottom},{fill_top})"));
    log.out(format!("Margin height: {margin}"));
    log.out(format!("Required clear line: {required_lines}"));
    log.out(format!("Search roof: {}", if search_roof { "yes" } else { "no" }));
    log.out(format!("Max roof num: {}", max_roof.map_or("no limit".to_owned(), |n| n.to_string())));
    log.out("Searching sequence:");
    log.out(format!("  {}", Piece::ALL.iter().flat_map(|&p| std::iter::repeat_n(p.name(), counter.get(p) as usize)).collect::<String>()));
    log.out("");

    let pool = thread_pool(&opts)?;
    let request = SpinRequest {
        field: grid,
        height: margin,
        fill_bottom,
        fill_top,
        required_lines: required_lines as u32,
        pieces: *counter,
        search_roof,
        max_roof,
        movement: &movement,
    };
    let start = std::time::Instant::now();
    let all = pool.install(|| spin::run(&request))?;
    log.out("# Search");
    log.out(format!("  -> time = {} ms", start.elapsed().as_millis()));
    if mirror_check {
        let one_side = (0..all.len()).filter(|&i| keep(all.head(i).mark) && all.head(i).side != Side::Both).count();
        log.out(format!("  -> solutions on one of the field and its mirror image only: {one_side}"));
    }
    log.out("");
    let pieces_label = |s: &SpinSolution| std::iter::once(&s.t).chain(s.fill.iter().map(|p| &p.base)).chain(s.roof.iter().map(|p| &p.base)).map(label).collect::<Vec<_>>().join(" ");
    // Indices into `all`; a solution is rebuilt in full only where its pieces are needed.
    let mut solutions: Vec<usize> = (0..all.len()).filter(|&i| keep(all.head(i).mark)).collect();
    // `default`: mark, lines (most first), pieces; `priority`: solution-finder's priority (not mini,
    // fewer holes, lower T, fewer lines cleared besides the T's, fewer pieces); `sorted`: by piece names.
    match order.as_str() {
        "default" => {}
        "priority" => solutions.sort_by_key(|&i| {
            let s = all.head(i);
            (s.kind == TSpin::Mini) as u32 * 20 * 24 * 24 * 500
                + s.holes * 20 * 24 * 24
                + (s.cleared.count_ones() - s.lines) * 20 * 24
                + s.t.y as u32 * 20
                + s.piece_count() as u32
        }),
        _ => solutions.sort_by_cached_key(|&i| pieces_label(&all.get(i))),
    }
    let found = solutions.len();
    if let Some(limit) = max_solutions {
        solutions.truncate(limit);
    }

    let used_pieces = |s: &SpinSolution| -> String { s.operations().iter().map(|p| p.piece.name()).collect() };
    let link = |s: &SpinSolution| -> String {
        let ops = s.operations();
        let mut base = field.clone();
        base.rows.resize(margin.max(base.height()), [EMPTY; WIDTH]);
        let to_op = |p: &Placed| fumen::PageOp { piece: p.piece, rotation: p.rotation, x: p.x, y: p.y };
        let data = if split {
            let pages: Vec<Page> = ops
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let mut f = base.clone();
                    for q in &ops[..i] {
                        f.put_cells(&q.cells(), piece_color(q.piece));
                    }
                    // A piece split by cleared rows cannot be a page piece: draw its blocks.
                    let split_piece = p.gap != 0;
                    if split_piece {
                        f.put_cells(&p.cells(), piece_color(p.piece));
                    }
                    let mut page = Page::new(f);
                    page.op = if split_piece { None } else { Some(to_op(p)) };
                    page.lock = false;
                    page
                })
                .collect();
            fumen::encode(&pages)
        } else {
            let mut f: ColorField = base.clone();
            for q in &ops[..ops.len() - 1] {
                f.put_cells(&q.cells(), piece_color(q.piece));
            }
            let mut page = Page::new(f);
            page.op = Some(to_op(&Placed::from(s.t)));
            page.lock = false;
            fumen::encode(&[page])
        };
        fumen::url(&data)
    };
    // `--csv-java`: one page with every piece drawn and the piece names as the comment.
    let link_java = |s: &SpinSolution| -> String {
        let mut f: ColorField = field.clone();
        f.rows.resize(margin.max(f.height()), [EMPTY; WIDTH]);
        for q in &s.operations() {
            f.put_cells(&q.cells(), piece_color(q.piece));
        }
        let mut page = Page::new(f);
        page.comment = used_pieces(s);
        fumen::url(&fumen::encode(&[page]))
    };
    let mini = |s: &SpinSolution| s.kind == TSpin::Mini;
    // solution-finder's spin name: NEO whatever the kind, MINI for an unnamed mini.
    let name = |s: &SpinSolution| match (s.kind, s.name) {
        (_, TSpinName::Neo) => "NEO".to_owned(),
        (TSpin::Mini, _) => "MINI".to_owned(),
        (_, n) => n.name().to_owned(),
    };

    let base_name = opts.get("output-base").unwrap_or("output/spin.html").to_owned();
    if csv_java {
        // solution-finder's CSV: Japanese header, no roof column, T rotation as 0/L/2/R and the
        // rows T needs cleared first (always 0 here: T is never split), no name for a plain Regular.
        // Written line by line: a large result would otherwise sit in memory twice.
        let out = if base_name == "-" { "-".into() } else { with_extension(&base_name, "csv") };
        let fail = |e: std::io::Error| format!("Failed to output file {}: {e}", out.display());
        let mut w = open_output(&out)?;
        w.write_all("テト譜,有効マーク,使用ミノ,使用ミノ数,T-Spinライン数,MINI,名前,トータルクリアライン数,hole,t-rotate,t-x,t-y,t-deleted-linekey\n".as_bytes()).map_err(fail)?;
        write_lines(&pool, &mut w, &solutions, |w, i| {
            let s = &all.get(i);
            let rotate = match s.t.rotation {
                tetris_finger::piece::Rotation::Spawn => "0",
                tetris_finger::piece::Rotation::Right => "R",
                tetris_finger::piece::Rotation::Reverse => "2",
                tetris_finger::piece::Rotation::Left => "L",
            };
            let (mini_mark, spin_name) = if search_roof {
                (
                    if mini(s) { "O" } else { "X" },
                    match (s.kind, s.name) {
                        (_, TSpinName::Neo) => "NEO",
                        (TSpin::Regular, TSpinName::Fin) => "FIN",
                        (TSpin::Regular, TSpinName::Iso) => "ISO",
                        _ => "",
                    }
                    .to_owned(),
                )
            } else {
                ("X", String::new())
            };
            writeln!(
                w,
                "{},{},{},{},{},{mini_mark},{spin_name},{},{},{rotate},{},{},0",
                link_java(s),
                s.mark.symbol(),
                used_pieces(s),
                s.piece_count(),
                s.lines,
                s.cleared.count_ones(),
                s.holes,
                s.t.x,
                s.t.y
            )
        })
        .map_err(fail)?;
        w.flush().map_err(fail)?;
    } else if format == "csv" {
        let out = if base_name == "-" { "-".into() } else { with_extension(&base_name, "csv") };
        let fail = |e: std::io::Error| format!("Failed to output file {}: {e}", out.display());
        let mut w = open_output(&out)?;
        let side_header = if mirror_check { ",side" } else { "" };
        writeln!(w, "fumen,mark,use,num-pieces,tspin-lines,mini,name,total-clear,hole,roof,t-rotate,t-x,t-y{side_header}").map_err(fail)?;
        write_lines(&pool, &mut w, &solutions, |w, i| {
            let s = &all.get(i);
            let used: String = std::iter::once(&s.t).chain(s.fill.iter().map(|p| &p.base)).chain(s.roof.iter().map(|p| &p.base)).map(|p| p.piece.name()).collect();
            writeln!(
                w,
                "{},{},{used},{},{},{},{},{},{},{},{},{},{}{}",
                link(s),
                s.mark.symbol(),
                s.piece_count(),
                s.lines,
                if mini(s) { "O" } else { "X" },
                name(s),
                s.cleared.count_ones(),
                s.holes,
                s.roof.len(),
                s.t.rotation.long_name(),
                s.t.x,
                s.t.y,
                if mirror_check { format!(",{}", s.side.name()) } else { String::new() }
            )
        })
        .map_err(fail)?;
        w.flush().map_err(fail)?;
    } else {
        let mut html = String::from(
            "<!DOCTYPE html>\n<html lang=\"ja\"><head><meta charset=\"UTF-8\"><title>tetris-finger spin</title></head><body>\n",
        );
        html.push_str(&format!("<h1>Spin Result</h1><p>{} solutions</p>\n", solutions.len()));
        // Sections like solution-finder: one per (lines, kind, name) with roofs, one per line count
        // without; most priority first, i.e. lines, then regular unnamed > FIN > ISO > MINI > NEO.
        let section = |s: &SpinSolution| -> (u32, u32, u32, u32) {
            if !search_roof {
                return (s.lines, 0, 0, 0);
            }
            let form = match (s.kind, s.name) {
                (_, TSpinName::Neo) => 1,
                (TSpin::Regular, TSpinName::Regular) => 5,
                (TSpin::Regular, TSpinName::Fin) => 4,
                (TSpin::Regular, TSpinName::Iso) => 3,
                _ => 2,
            };
            // Ties: Mini before Regular, NoName > ISO > FIN > NEO.
            let kind = (s.kind == TSpin::Mini) as u32;
            let named = match s.name {
                TSpinName::Regular => 3,
                TSpinName::Iso => 2,
                TSpinName::Fin => 1,
                TSpinName::Neo => 0,
            };
            (s.lines * 10 + form, kind, named, s.lines)
        };
        let mut groups: Vec<((u32, u32, u32, u32), String, Vec<usize>)> = Vec::new();
        for &i in &solutions {
            let s = &all.get(i);
            let key = section(s);
            match groups.iter_mut().find(|(k, _, _)| *k == key) {
                Some((_, _, v)) => v.push(i),
                None => {
                    let title = if search_roof { format!("{} [{}]", kind_name(s), name(s)) } else { kind_name(s).to_owned() };
                    groups.push((key, title, vec![i]));
                }
            }
        }
        groups.sort_by_key(|g| std::cmp::Reverse(g.0));
        let groups: Vec<(String, Vec<usize>)> = groups.into_iter().map(|(_, t, v)| (t, v)).collect();
        for (key, group) in &groups {
            html.push_str(&format!("<section><h2>{key} ({})</h2><ul>\n", group.len()));
            let mut items: Vec<u8> = Vec::new();
            write_lines(&pool, &mut items, group, |w, i| {
                let s = &all.get(i);
                writeln!(
                    w,
                    "<li>[{}] <a href=\"{}\" target=\"_blank\">{}</a> [clear={}, hole={}, piece={}]</li>",
                    s.mark.symbol(),
                    link(s),
                    pieces_label(s),
                    s.cleared.count_ones(),
                    s.holes,
                    s.piece_count()
                )
            })
            .and_then(|()| std::str::from_utf8(&items).map(|items| html.push_str(items)).map_err(std::io::Error::other))
            .map_err(|e| format!("Cannot make the HTML: {e}"))?;
            html.push_str("</ul></section>\n");
        }
        html.push_str("</body></html>\n");
        write_output(&with_extension(&base_name, "html"), &html)?;
    }

    log.out("# Output");
    log.out(format!("Found solutions = {}", solutions.len()));
    if solutions.len() < found {
        log.out(format!("  (limited by --max-solutions: {} of {found})", solutions.len()));
    }
    log.out("");
    log.out("# Finalize");
    log.out("done");
    log.save();
    Ok(())
}
