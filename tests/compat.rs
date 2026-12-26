//! Compatibility with solution-finder on recorded runs.
//!
//! `tests/compat/<case>/` holds the command line (`args`, one argument per line, relative to the
//! repository root), which comparison to apply (`kind`) and the files solution-finder wrote for it
//! (`expected*`, recorded by `scripts/make_golden.py`). Each case runs the built binary and compares
//! normalised outputs: solutions as sets, section titles and counts, ordering where the order is specified.

use regex::Regex;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use tetris_finger::colorfield::{EMPTY, GRAY, color_piece};
use tetris_finger::fumen;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

struct Case {
    dir: PathBuf,
    name: String,
    args: Vec<String>,
}

impl Case {
    fn expected(&self, file: &str) -> String {
        fs::read_to_string(self.dir.join(file)).unwrap_or_else(|e| panic!("{}: {file}: {e}", self.name))
    }

    /// Run the binary with the case's arguments plus `extra`; returns the output file `<base><suffix>`.
    fn run(&self, extra: &[&str], suffix: &str) -> String {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!("tf-compat-{}-{n}-{}", std::process::id(), self.name));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let base = tmp.join("out");
        let log = tmp.join("log.txt");
        let status = Command::new(env!("CARGO_BIN_EXE_tetris-finger"))
            .current_dir(root())
            .args(&self.args)
            .args(extra)
            .arg("-lp")
            .arg(&log)
            .arg("-o")
            .arg(&base)
            .output()
            .unwrap();
        assert!(status.status.success(), "{}: {}", self.name, String::from_utf8_lossy(&status.stderr));
        let path = format!("{}{suffix}", base.display());
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {path}: {e}", self.name));
        let _ = fs::remove_dir_all(&tmp);
        text
    }
}

fn cases(kind: &str) -> Vec<Case> {
    let mut out = Vec::new();
    for entry in fs::read_dir(root().join("tests/compat")).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.is_dir() || fs::read_to_string(dir.join("kind")).map(|k| k.trim() != kind).unwrap_or(true) {
            continue;
        }
        let args = fs::read_to_string(dir.join("args")).unwrap().lines().map(str::to_owned).collect();
        out.push(Case { name: dir.file_name().unwrap().to_string_lossy().into_owned(), dir, args });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(!out.is_empty(), "no {kind} cases");
    out
}

/// Field text of every page (pieces and the page's own piece drawn), so equal solutions compare equal
/// whatever the fumen's encoding, page split or comment.
fn canon(url: &str) -> String {
    let data: String = url.split("115@").nth(1).unwrap().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/')).collect();
    let pages = fumen::decode(&format!("v115@{data}")).unwrap();
    let mut out = String::new();
    for p in &pages {
        let f = p.field_with_piece();
        let top = (0..23).rev().find(|&y| (0..10).any(|x| f.get(x, y) != EMPTY)).map_or(0, |y| y + 1);
        for y in (0..top).rev() {
            for x in 0..10 {
                out.push(match f.get(x, y) {
                    EMPTY => '_',
                    GRAY => 'X',
                    c => color_piece(c).map_or('?', |p| p.name()),
                });
            }
            out.push('/');
        }
        out.push('|');
    }
    out
}

fn rows(csv: &str) -> Vec<Vec<String>> {
    csv.lines().skip(1).filter(|l| !l.is_empty()).map(|l| l.split(',').map(str::to_owned).collect()).collect()
}

fn diff<T: std::fmt::Debug + Ord + Clone>(what: &str, name: &str, mut java: Vec<T>, mut rust: Vec<T>) {
    java.sort();
    rust.sort();
    if java != rust {
        let only_java: Vec<&T> = java.iter().filter(|x| !rust.contains(x)).take(3).collect();
        let only_rust: Vec<&T> = rust.iter().filter(|x| !java.contains(x)).take(3).collect();
        panic!("{name}: {what} differs (java {} / rust {}); only java: {only_java:?}; only rust: {only_rust:?}", java.len(), rust.len());
    }
}

// ---------------------------------------------------------------- spin

/// (title, [(clear, hole, piece)]) per section; a Rust title carries a trailing ` (n)`.
fn spin_sections(html: &str) -> Vec<(String, Vec<(u32, u32, u32)>)> {
    let title = Regex::new(r"<h2>([^<]*)</h2>").unwrap();
    let item = Regex::new(r"\[clear=(\d+), hole=(\d+), piece=(\d+)\]").unwrap();
    let count = Regex::new(r" \(\d+\)$").unwrap();
    let marks: Vec<(usize, String)> = title
        .captures_iter(html)
        .map(|c| (c.get(0).unwrap().start(), count.replace(c[1].trim(), "").into_owned()))
        .filter(|(_, t)| t != "Index")
        .collect();
    let mut out = Vec::new();
    for (i, (start, name)) in marks.iter().enumerate() {
        let end = marks.get(i + 1).map_or(html.len(), |m| m.0);
        let triples = item.captures_iter(&html[*start..end]).map(|c| (c[1].parse().unwrap(), c[2].parse().unwrap(), c[3].parse().unwrap())).collect();
        out.push((name.clone(), triples));
    }
    out
}

fn spin_name(n: &str) -> &str {
    if matches!(n, "Regular" | "MINI") { "" } else { n }
}

#[test]
fn spin_solutions_match() {
    for case in cases("spin") {
        let java = rows(&case.expected("expected.csv"));
        let rust = rows(&case.run(&["-fo", "csv"], ".csv"));
        let key = |r: &Vec<String>| (canon(&r[0]), r[1].clone(), r[3].clone(), r[4].clone(), r[5].clone(), spin_name(&r[6]).to_owned(), r[7].clone(), r[8].clone());
        diff("solutions", &case.name, java.iter().map(key).collect(), rust.iter().map(key).collect());
    }
}

#[test]
fn spin_java_csv_matches() {
    for case in cases("spin") {
        let java_text = case.expected("expected.csv");
        let rust_text = case.run(&["--csv-java"], ".csv");
        assert_eq!(java_text.lines().next(), rust_text.lines().next(), "{}: header", case.name);
        let (java, rust) = (rows(&java_text), rows(&rust_text));
        let key = |r: &Vec<String>| {
            let mut pieces: Vec<char> = r[2].chars().collect();
            pieces.sort();
            (canon(&r[0]), pieces, r[1..2].to_vec(), r[3..].to_vec())
        };
        diff("rows", &case.name, java.iter().map(key).collect(), rust.iter().map(key).collect());
        // Listed by solution-finder's priority.
        let priority = |r: &Vec<String>| {
            let n = |i: usize| r[i].parse::<u64>().unwrap();
            (r[5] == "O") as u64 * 20 * 24 * 24 * 500 + n(8) * 20 * 24 * 24 + (n(7) - n(4)) * 20 * 24 + n(11) * 20 + n(3)
        };
        let order = |rows: &[Vec<String>]| rows.iter().map(priority).collect::<Vec<_>>();
        assert_eq!(order(&java), order(&rust), "{}: priority order", case.name);
    }
}

#[test]
fn spin_html_sections_match() {
    for case in cases("spin") {
        let java = spin_sections(&case.expected("expected.html"));
        let rust = spin_sections(&case.run(&["-or", "priority"], ".html"));
        let names = |s: &[(String, Vec<(u32, u32, u32)>)]| s.iter().map(|(n, v)| (n.clone(), v.len())).collect::<Vec<_>>();
        assert_eq!(names(&java), names(&rust), "{}: sections", case.name);
        for (j, r) in java.iter().zip(&rust) {
            assert_eq!(j.1, r.1, "{}: order in {}", case.name, j.0);
        }
    }
}

// ---------------------------------------------------------------- ren

fn ren_sections(html: &str) -> BTreeMap<u32, Vec<String>> {
    let title = Regex::new(r"<h2>(\d+) Ren</h2>").unwrap();
    let link = Regex::new(r"<a href=[^>]*>([^<]*)</a>").unwrap();
    let marks: Vec<(usize, u32)> = title.captures_iter(html).map(|c| (c.get(0).unwrap().start(), c[1].parse().unwrap())).collect();
    let mut out = BTreeMap::new();
    for (i, (start, ren)) in marks.iter().enumerate() {
        let end = marks.get(i + 1).map_or(html.len(), |m| m.0);
        let mut ops: Vec<String> = link.captures_iter(&html[*start..end]).map(|c| c[1].to_owned()).collect();
        ops.sort();
        out.insert(*ren, ops);
    }
    out
}

#[test]
fn ren_routes_match() {
    for case in cases("ren") {
        let java = ren_sections(&case.expected("expected.html"));
        let rust = ren_sections(&case.run(&[], ".html"));
        assert_eq!(java, rust, "{}", case.name);
    }
}

// ---------------------------------------------------------------- path html

struct PathPage {
    solutions: String,
    sequences: String,
    sections: BTreeMap<String, Vec<(String, String)>>,
}

fn path_page(html: &str) -> PathPage {
    let head = Regex::new(r"<div>(\d+) solutions <span[^>]*>\[(\d+) input sequences\]").unwrap().captures(html).unwrap();
    let section = Regex::new(r"(?s)<section id='(\w+)'>(.*?)</section>").unwrap();
    let item = Regex::new(r"/ ([\d.]+) % <span[^>]*>\[(\d+)\]").unwrap();
    let mut sections = BTreeMap::new();
    for c in section.captures_iter(html) {
        let mut v: Vec<(String, String)> = item.captures_iter(&c[2]).map(|i| (i[1].to_owned(), i[2].to_owned())).collect();
        v.sort();
        sections.insert(c[1].to_owned(), v);
    }
    PathPage { solutions: head[1].to_owned(), sequences: head[2].to_owned(), sections }
}

#[test]
fn path_html_matches() {
    for case in cases("pathhtml") {
        let unique_java = path_page(&case.expected("expected_unique.html"));
        let unique_rust = path_page(&case.run(&["-f", "html"], "_unique.html"));
        assert_eq!((&unique_java.solutions, &unique_java.sequences), (&unique_rust.solutions, &unique_rust.sequences), "{}: unique header", case.name);
        assert_eq!(unique_java.sections, unique_rust.sections, "{}: unique sections", case.name);
        // The minimal set has the same size; which of several equivalent solutions is kept may differ.
        let minimal_java = path_page(&case.expected("expected_minimal.html"));
        let minimal_rust = path_page(&case.run(&["-f", "html"], "_minimal.html"));
        assert_eq!(minimal_java.solutions, minimal_rust.solutions, "{}: minimal count", case.name);
    }
}

// ---------------------------------------------------------------- stdout commands

/// `util seq` / `util fumen` print to stdout in an order the algorithm defines: compare it exactly.
#[test]
fn util_stdout_matches() {
    for case in cases("stdout") {
        // A case may run in another directory (relative to the repository root) via a `cwd` file.
        let cwd = fs::read_to_string(case.dir.join("cwd")).map(|c| root().join(c.trim())).unwrap_or_else(|_| root());
        let out = Command::new(env!("CARGO_BIN_EXE_tetris-finger")).current_dir(cwd).args(&case.args).output().unwrap();
        assert!(out.status.success(), "{}: {}", case.name, String::from_utf8_lossy(&out.stderr));
        let rust = String::from_utf8_lossy(&out.stdout).into_owned();
        let java = case.expected("expected.txt");
        let (j, r): (Vec<&str>, Vec<&str>) = (java.lines().collect(), rust.lines().collect());
        assert_eq!(j, r, "{}: stdout differs", case.name);
    }
}

/// `percent`: settings, piece enumeration and results (rate, success tree, failed patterns in solution-finder's order).
#[test]
fn percent_output_matches() {
    for case in cases("percent") {
        let out = Command::new(env!("CARGO_BIN_EXE_tetris-finger"))
            .current_dir(root())
            .args(&case.args)
            // solution-finder knows the whole order.
            .args(["--next", "all"])
            .args(["-lp", if cfg!(windows) { "NUL" } else { "/dev/null" }])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}: {}", case.name, String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let cut = |a: &str, b: &str| text[text.find(a).unwrap()..text.find(b).unwrap()].to_owned();
        let section = cut("# Initialize / User-defined", "# Initialize / System") + &cut("# Enumerate pieces", "# Search") + &cut("# Output", "# Finalize");
        // The JVM prints the tree glyph as `?` when its locale is not UTF-8: compare with either.
        let rust: Vec<String> = section.lines().map(|l| l.replace('∟', "?")).collect();
        let java: Vec<String> = case.expected("expected.txt").lines().map(|l| l.replace('∟', "?")).collect();
        assert_eq!(java, rust, "{}", case.name);
    }
}

// ---------------------------------------------------------------- setup

#[test]
fn setup_solutions_match() {
    for case in cases("setup") {
        // The `use` column (solution-finder's piece order) is compared exactly.
        let key = |r: &Vec<String>| (canon(&r[0]), r[1].clone(), r[2].clone());
        let java: Vec<_> = rows(&case.expected("expected.csv")).iter().map(key).collect();
        let rust: Vec<_> = rows(&case.run(&["-fo", "csv"], ".csv")).iter().map(key).collect();
        diff("setup rows", &case.name, java, rust);
    }
}

// ---------------------------------------------------------------- cover

/// `cover`: per-fumen rates and OR/AND on stdout, and the covered-sequence table (`-o` csv).
#[test]
fn cover_matches() {
    for case in cases("cover") {
        let tmp = std::env::temp_dir().join(format!("tf-cover-{}-{}", std::process::id(), case.name));
        fs::create_dir_all(&tmp).unwrap();
        let csv = tmp.join("out.csv");
        let out = Command::new(env!("CARGO_BIN_EXE_tetris-finger"))
            .current_dir(root())
            .args(&case.args)
            .args(["-lp", "/dev/null", "-o"])
            .arg(&csv)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}: {}", case.name, String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let section = |t: &str| -> Vec<String> {
            let s = &t[t.find("# Output").unwrap()..];
            s.lines().take_while(|l| !l.starts_with("AND")).chain(s.lines().filter(|l| l.starts_with("AND")).take(1)).map(str::to_owned).collect()
        };
        assert_eq!(section(&case.expected("expected.txt")), section(&text), "{}: stdout", case.name);
        // csv: header differs in naming; compare the sequence rows (sequence, then one O/X per fumen).
        let java: Vec<String> = case.expected("expected.csv").lines().skip(1).map(str::to_owned).collect();
        let rust: Vec<String> = fs::read_to_string(&csv).unwrap().lines().skip(1).map(str::to_owned).collect();
        assert_eq!(java, rust, "{}: csv rows", case.name);
        let _ = fs::remove_dir_all(&tmp);
    }
}

// ---------------------------------------------------------------- util fig

/// RGB pixels of a PNG file.
fn decode_png(path: &std::path::Path) -> (u32, u32, Vec<u8>) {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb, "{}", path.display());
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

/// Frames (RGBA pixels, delay in 10ms units) of a GIF file and whether it has the infinite-loop extension.
fn decode_gif(path: &std::path::Path) -> (u16, u16, Vec<(Vec<u8>, u16)>, bool) {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let looped = bytes.windows(11).any(|w| w == b"NETSCAPE2.0");
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = options.read_info(&bytes[..]).unwrap();
    let (w, h) = (decoder.width(), decoder.height());
    let mut frames = Vec::new();
    while let Some(frame) = decoder.read_next_frame().unwrap() {
        assert_eq!((frame.width, frame.height, frame.left, frame.top), (w, h, 0, 0), "{}: partial frame", path.display());
        frames.push((frame.buffer.to_vec(), frame.delay));
    }
    (w, h, frames, looped)
}

/// `util fig`: every frame is pixel-identical to solution-finder's (PNG frames or GIF with delay and loop).
#[test]
fn fig_images_match() {
    for case in cases("fig") {
        let tmp = std::env::temp_dir().join(format!("tf-fig-{}-{}", std::process::id(), case.name));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_tetris-finger"))
            .current_dir(root())
            .args(&case.args)
            .args(["-lp", "/dev/null", "-o"])
            .arg(tmp.join("fig"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}: {}", case.name, String::from_utf8_lossy(&out.stderr));
        if case.dir.join("expected.gif").exists() {
            let java = decode_gif(&case.dir.join("expected.gif"));
            let rust = decode_gif(&tmp.join("fig.gif"));
            assert_eq!((java.0, java.1), (rust.0, rust.1), "{}: size", case.name);
            assert_eq!(java.3, rust.3, "{}: infinite loop", case.name);
            assert_eq!(java.2.len(), rust.2.len(), "{}: frame count", case.name);
            for (i, (j, r)) in java.2.iter().zip(&rust.2).enumerate() {
                assert_eq!(j.1, r.1, "{}: delay of frame {i}", case.name);
                assert!(j.0 == r.0, "{}: pixels of frame {i}", case.name);
            }
        } else {
            let dirs: Vec<_> = fs::read_dir(&tmp).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()).collect();
            assert_eq!(dirs.len(), 1, "{}: one output directory", case.name);
            let mut expected: Vec<_> = fs::read_dir(&case.dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.ends_with(".png")).collect();
            expected.sort();
            let mut actual: Vec<_> = fs::read_dir(&dirs[0]).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            actual.sort();
            // Java names frames `<name>_NNN.png`; the recorded copies keep only `NNN.png`.
            let actual_numbers: Vec<_> = actual.iter().map(|n| format!("expected_{}", n.rsplit_once('_').unwrap().1)).collect();
            assert_eq!(expected, actual_numbers, "{}: frame files", case.name);
            for (e, a) in expected.iter().zip(&actual) {
                let java = decode_png(&case.dir.join(e));
                let rust = decode_png(&dirs[0].join(a));
                assert_eq!((java.0, java.1), (rust.0, rust.1), "{}: size of {e}", case.name);
                assert!(java.2 == rust.2, "{}: pixels of {e}", case.name);
            }
        }
        let _ = fs::remove_dir_all(&tmp);
    }
}

// ---------------------------------------------------------------- path -f csv

/// Blocks of a build order (`P,R,x,y;...`) in the field's original coordinates, so equal solutions
/// compare equal whatever order the pieces are listed in.
fn replay_blocks(field: &tetris_finger::field::FieldDef, line: &str) -> std::collections::BTreeSet<(char, Vec<(i32, i32)>)> {
    use tetris_finger::field::{WIDTH, bit};
    use tetris_finger::piece::{Piece, Placement, Rotation};
    let h = field.height as i32;
    let mut filled = std::collections::BTreeSet::new();
    for y in 0..h {
        for x in 0..WIDTH as i32 {
            if field.grid & bit(x as usize, y as usize) != 0 {
                filled.insert((x, y));
            }
        }
    }
    let full = |filled: &std::collections::BTreeSet<(i32, i32)>, y: i32| (0..WIDTH as i32).all(|x| filled.contains(&(x, y)));
    let mut rows: Vec<i32> = (0..h).filter(|&y| !full(&filled, y)).collect();
    let mut solution = std::collections::BTreeSet::new();
    for op in line.split(';') {
        let p: Vec<&str> = op.split(',').collect();
        let rotation = match p[1] {
            "0" => Rotation::Spawn,
            "R" => Rotation::Right,
            "2" => Rotation::Reverse,
            _ => Rotation::Left,
        };
        let op = Placement { piece: Piece::from_char(p[0].chars().next().unwrap()).unwrap(), rotation, x: p[2].parse().unwrap(), y: p[3].parse().unwrap() };
        let mut original: Vec<(i32, i32)> = op.cells().iter().map(|&(x, y)| (x as i32, rows[y as usize])).collect();
        filled.extend(original.iter().copied());
        original.sort_unstable();
        solution.insert((op.piece.name(), original));
        rows.retain(|&y| !full(&filled, y));
    }
    solution
}

/// One CSV row with its fumens decoded and its `;`-separated lists sorted, so that row and list order
/// (a `HashSet` order in solution-finder) do not matter.
fn csv_row(key: &str, row: &[String]) -> Vec<String> {
    let list = |s: &str| -> String {
        let mut v: Vec<&str> = s.split(';').filter(|x| !x.is_empty()).collect();
        v.sort_unstable();
        v.join(";")
    };
    let fumens = |s: &str| -> String {
        let mut v: Vec<String> = s.split(';').filter(|x| !x.is_empty()).map(canon).collect();
        v.sort_unstable();
        v.join(";")
    };
    match key {
        "solution" => vec![canon(&row[0]), row[1].clone(), row[2].clone(), row[3].clone(), row[4].clone(), list(&row[5]), list(&row[6]), list(&row[7])],
        "pattern" => vec![row[0].clone(), row[1].clone(), list(&row[2]), list(&row[3]), fumens(&row[4])],
        _ => vec![row[0].clone(), row[1].clone(), row[2].clone(), fumens(&row[3]), list(&row[4])],
    }
}

/// `path -f csv`: each `--key` layout equals solution-finder's (rows and lists as sets).
#[test]
fn path_csv_matches() {
    for case in cases("pathcsv") {
        let key = case.args[case.args.iter().position(|a| a == "-k").unwrap() + 1].clone();
        if key == "none" {
            let fp = &case.args[case.args.iter().position(|a| a == "-fp").unwrap() + 1];
            let field = tetris_finger::field::FieldDef::parse_text(&fs::read_to_string(root().join(fp)).unwrap(), None).unwrap();
            let lines = |text: String| -> std::collections::BTreeSet<_> { text.lines().filter(|l| !l.is_empty()).map(|l| replay_blocks(&field, l)).collect() };
            let java = lines(case.expected("expected_unique.csv"));
            let rust = lines(case.run(&[], "_unique.csv"));
            assert!(!java.is_empty());
            assert_eq!(java, rust, "{}: solutions", case.name);
            continue;
        }
        let rows_of = |text: String| -> (String, Vec<Vec<String>>) {
            let mut lines = text.lines();
            let header = lines.next().unwrap().to_owned();
            let mut rows: Vec<Vec<String>> = lines.map(|l| csv_row(&key, &l.split(',').map(str::to_owned).collect::<Vec<_>>())).collect();
            rows.sort();
            (header, rows)
        };
        let java = rows_of(case.expected("expected.csv"));
        let rust = rows_of(case.run(&[], ".csv"));
        assert_eq!(java.0, rust.0, "{}: header", case.name);
        assert_eq!(java.1.len(), rust.1.len(), "{}: row count", case.name);
        assert!(java.1 == rust.1, "{}: rows", case.name);
    }
}
