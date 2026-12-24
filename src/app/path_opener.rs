//! `path '*p7*p7*p7' --tst --tsd`: openers with a triple, a double and a perfect clear, ranked.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use super::common::*;
use tetris_finger::colorfield::ColorField;
use tetris_finger::fumen;
use tetris_finger::opener::cover::Least;
use tetris_finger::opener::play::Stack;
use tetris_finger::opener::search::{self, Limits, Ranked, RankedBranch, Three, build_order};
use tetris_finger::opener::table::Table;
use tetris_finger::opener::{HEIGHT, ORDERS, forms::Form};
use tetris_finger::pattern::Pattern;
use tetris_finger::piece::{Piece, Placement};
use tetris_finger::reach::Movement;

/// Least share of bag 1 for a form, and what a branch has to add to it at least.
const BAG1: f64 = 0.5;
const GAIN: f64 = 0.002;
/// Shapes from this share up are listed in full.
const SHAPE: f64 = 0.45;

enum Format {
    Html,
    Csv,
    Fumen,
}

pub fn run(opts: &Opts) -> Result<(), String> {
    if !opts.has("tst") || !opts.has("tsd") {
        return Err("--tst and --tsd only work together: a T-spin triple at the end of bag 2, then a T-spin double and a perfect clear".into());
    }
    let format = match opts.get("format").map(str::to_ascii_lowercase).as_deref() {
        None | Some("html" | "link") => Format::Html,
        Some("csv") => Format::Csv,
        Some("fumen") => Format::Fumen,
        Some(other) => return Err(format!("Unsupported format: format={other} (html, csv, fumen)")),
    };
    let count = opts.int("count")?.unwrap_or(10);
    if !(1..=100).contains(&count) {
        return Err(format!("--count should be 1 to 100: {count}"));
    }
    check_rules(opts, &load_patterns(opts)?)?;
    let movement = load_movement(opts)?;
    let mut log = Log::new(opts);
    log.quiet = opts.get("output-base") == Some("-");
    log.out("# Openers: T-spin triple at the end of bag 2, T-spin double and perfect clear in bag 3");
    log.out(format!("Rows: {HEIGHT}"));
    log.out(format!("Version = tetris-finger {}", super::VERSION));

    let pool = thread_pool(opts)?;
    let start = Instant::now();
    let table = match opts.get("lut") {
        None => Table::stored()?,
        Some(path) => Table::from_file(&super::lut::read_boards(path)?).map_err(|e| format!("{path}: {e}"))?,
    };
    log.out(format!("Boards after the triple with at least {}: {}", percent(table.least as f64 / ORDERS as f64), table.len()));
    let limits = Limits { count: count as usize, least: Least { shape: SHAPE, bag1: BAG1, gain: GAIN, floor: table.least as f64 / ORDERS as f64 } };
    let shared = Mutex::new(&mut log);
    let ranked = pool.install(|| search::run(&movement, &table, &limits, &|line| shared.lock().unwrap().out(format!("[{:.1} s] {line}", start.elapsed().as_secs_f64()))))?;
    log.out("");

    let view = View::new(&movement, &ranked);
    view.text().lines().for_each(|line| log.out(line));
    let base = opts.get("output-base").unwrap_or("output/path_opener");
    let (extension, text) = match format {
        Format::Html => ("html", view.html()),
        Format::Csv => ("csv", view.csv()),
        Format::Fumen => ("txt", view.fumens()),
    };
    let out: PathBuf = with_extension(base, extension);
    write_output(&out, &text)?;
    log.out(format!("  -> {}", out.display()));
    log.save();
    Ok(())
}

/// The stored boards are for one set of rules only.
fn check_rules(opts: &Opts, patterns: &[Pattern]) -> Result<(), String> {
    let bags = |p: &Pattern| p.elements.iter().all(|e| e.set == 127 && e.count == 7).then_some(p.elements.len());
    match patterns {
        [one] if bags(one) == Some(3) => {}
        _ => return Err("--tst --tsd needs the pattern '*p7*p7*p7' (three bags)".into()),
    }
    if opts.has("tetfu") || opts.has("field-path") {
        return Err("--tst --tsd starts from the empty field".into());
    }
    if opts.int("clear-line")?.is_some_and(|h| h as usize != HEIGHT) {
        return Err(format!("--tst --tsd clears {HEIGHT} rows (-c {HEIGHT})"));
    }
    let is = |name: &str, default: &str| opts.get(name).is_none_or(|v| v.eq_ignore_ascii_case(default));
    if !is("kicks", "srs") || !is("drop", "softdrop") || !use_hold(opts)? {
        return Err("--tst --tsd works with SRS, softdrop and hold only: the stored boards are for these rules".into());
    }
    Ok(())
}

fn percent(share: f64) -> String {
    format!("{:.2} %", share * 100.)
}

fn three(t: &Three) -> [String; 3] {
    [t.drawn, t.mirrored, t.either].map(percent)
}

fn held(piece: Option<Piece>) -> String {
    piece.map_or("-".to_owned(), |p| p.name().to_string())
}

fn encode(order: &[Placement]) -> String {
    if order.is_empty() { String::new() } else { fumen::encode(&fumen::pages_from_ops(&ColorField::new(HEIGHT), order, "")) }
}

struct Column {
    title: &'static str,
    key: &'static str,
}

/// A ranking as text cells, with the fumens as drawn and mirrored.
struct Rows {
    title: String,
    notes: Vec<String>,
    columns: Vec<Column>,
    rows: Vec<Row>,
}

struct Row {
    cells: Vec<String>,
    fumens: [String; 2],
    /// Ways to go on, a table of its own.
    branches: Option<Rows>,
}

struct View {
    tables: [Rows; 2],
}

fn columns(list: &[(&'static str, &'static str)]) -> Vec<Column> {
    list.iter().map(|&(title, key)| Column { title, key }).collect()
}

impl View {
    fn new(movement: &Movement, ranked: &Ranked) -> View {
        let form_fumen = |form: &Form| encode(&Stack::new(movement, 0, &form.pieces, None).build_order().unwrap_or_default());
        let forms = Rows {
            title: "1 巡目の形ごと（2 巡目は一番よい分岐）".into(),
            notes: vec![format!("ほかの形はどれも {} 以下", percent(ranked.other_forms))],
            columns: columns(&[
                ("TSD+PC そのまま", "double"),
                ("TSD+PC 反転", "double_mirrored"),
                ("TSD+PC どちらか", "double_either"),
                ("PC(TSD 問わず) どちらか", "any_either"),
                ("1巡目 そのまま", "bag1"),
                ("1巡目 反転", "bag1_mirrored"),
                ("1巡目 どちらか", "bag1_either"),
                ("2巡目 分岐あり", "bag2"),
                ("ホールド", "held"),
            ]),
            rows: ranked
                .forms
                .iter()
                .map(|f| {
                    let mut cells: Vec<String> = three(&f.double).into();
                    cells.push(percent(f.any.either));
                    cells.extend(three(&f.bag1));
                    cells.extend([percent(f.bag2), held(Some(f.form.held))]);
                    Row { cells, fumens: [form_fumen(&f.form), form_fumen(&f.form.mirrored())], branches: Some(branches(movement, &f.branches)) }
                })
                .collect(),
        };
        let shapes = Rows {
            title: "TST までの形ごと（14 ミノ固定）".into(),
            notes: vec![format!("{} 以上の形はすべて数えています", percent(ranked.shapes_from))],
            columns: columns(&[
                ("setup+TSD+PC そのまま", "double"),
                ("setup+TSD+PC 反転", "double_mirrored"),
                ("setup+TSD+PC どちらか", "double_either"),
                ("setup そのまま", "setup"),
                ("setup 反転", "setup_mirrored"),
                ("setup どちらか", "setup_either"),
                ("TSD+PC", "rate_double"),
                ("PC(TSD 問わず)", "rate_any"),
                ("3巡目へのホールド", "held"),
            ]),
            rows: ranked
                .shapes
                .iter()
                .map(|s| {
                    let mut cells: Vec<String> = three(&s.double).into();
                    cells.extend(three(&s.setup));
                    cells.extend([percent(s.rates[0].double as f64 / ORDERS as f64), percent(s.rates[0].any as f64 / ORDERS as f64), held(s.held)]);
                    Row { cells, fumens: [&s.shape, &s.shape.mirrored()].map(|s| encode(&build_order(movement, s))), branches: None }
                })
                .collect(),
        };
        View { tables: [forms, shapes] }
    }

    fn text(&self) -> String {
        let mut out = String::new();
        for table in &self.tables {
            out += &format!("## {}\n", table.title);
            table.notes.iter().for_each(|n| out += &format!("{n}\n"));
            for (i, row) in table.rows.iter().enumerate() {
                let cells: Vec<String> = table.columns.iter().zip(&row.cells).map(|(c, v)| format!("{}: {v}", c.title)).collect();
                out += &format!("{:>3}. {}\n     {}\n     反転 {}\n", i + 1, cells.join(" / "), row.fumens[0], row.fumens[1]);
            }
            out += "\n";
        }
        out
    }

    fn csv(&self) -> String {
        let mut out = String::new();
        for (name, table) in ["form", "shape"].iter().zip(&self.tables) {
            let keys: Vec<&str> = table.columns.iter().map(|c| c.key).collect();
            out += &format!("ranking,rank,{},fumen,fumen_mirrored\n", keys.join(","));
            for (i, row) in table.rows.iter().enumerate() {
                let cells: Vec<&str> = row.cells.iter().map(|c| c.trim_end_matches(" %")).collect();
                out += &format!("{name},{},{},{},{}\n", i + 1, cells.join(","), row.fumens[0], row.fumens[1]);
            }
        }
        out
    }

    fn fumens(&self) -> String {
        self.tables.iter().flat_map(|t| &t.rows).map(|r| r.fumens[0].clone() + "\n").collect()
    }

    fn html(&self) -> String {
        let mut out = String::from(
            "<!DOCTYPE html>\n<html lang=ja><head><meta charset=\"utf-8\"><title>Opener Result</title>\n<style>table{border-collapse:collapse;margin:.5em 0}th,td{border:1px solid #bbb;padding:.2em .5em;text-align:right}details{margin:.2em 0}</style></head><body>\n",
        );
        for table in &self.tables {
            out += &format!("<h2>{}</h2>\n", table.title);
            table.notes.iter().for_each(|n| out += &format!("<p>{n}</p>\n"));
            out += &table.html();
            for (i, row) in table.rows.iter().enumerate() {
                if let Some(branches) = &row.branches {
                    out += &format!("<details><summary>{} 位の 2 巡目の分岐（{} 通り）</summary>\n{}</details>\n", i + 1, branches.rows.len(), branches.html());
                }
            }
        }
        out + "</body>\n</html>\n"
    }
}

impl Rows {
    fn html(&self) -> String {
        let link = |fumen: &String| if fumen.is_empty() { "-".to_owned() } else { format!("<a href='{}'>開く</a>", fumen::url(fumen)) };
        let mut out = String::from("<table>\n<tr><th>#</th>");
        self.columns.iter().for_each(|c| out += &format!("<th>{}</th>", c.title));
        out += "<th>テト譜</th><th>反転</th></tr>\n";
        for (i, row) in self.rows.iter().enumerate() {
            out += &format!("<tr><td>{}</td>", i + 1);
            row.cells.iter().for_each(|c| out += &format!("<td>{c}</td>"));
            out += &format!("<td>{}</td><td>{}</td></tr>\n", link(&row.fumens[0]), link(&row.fumens[1]));
        }
        out + "</table>\n"
    }
}

fn branches(movement: &Movement, list: &[RankedBranch]) -> Rows {
    Rows {
        title: String::new(),
        notes: vec![],
        columns: columns(&[("一番よい順", "best"), ("組める順", "possible"), ("TSD+PC", "rate_double"), ("PC(TSD 問わず)", "rate_any"), ("3巡目へのホールド", "held")]),
        rows: list
            .iter()
            .map(|b| Row {
                cells: vec![percent(b.best), percent(b.possible), percent(b.rates.double as f64 / ORDERS as f64), percent(b.rates.any as f64 / ORDERS as f64), held(b.held)],
                fumens: [&b.shape, &b.shape.mirrored()].map(|s| encode(&build_order(movement, s))),
                branches: None,
            })
            .collect(),
    }
}
