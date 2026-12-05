//! `util seq` and `util fumen`.

use std::collections::HashSet;

use super::common::*;
use tetris_finger::colorfield::{ColorField, EMPTY, FUMEN_HEIGHT, parse_color_names, piece_color};
use tetris_finger::field::WIDTH;
use tetris_finger::fumen::{self, Page};
use tetris_finger::pattern::{Pattern, Sequences};
use tetris_finger::piece::Piece;

pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("seq") => seq(&args[1..]),
        Some("fumen") => fumen_util(&args[1..]),
        Some("fig") => Err("util fig (image output) is not implemented".to_owned()),
        _ => Err("usage: tetris-finger util <seq|fumen> [OPTIONS]".to_owned()),
    }
}

const SEQ_SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("p", "patterns", Kind::Value),
    ("pp", "patterns-path", Kind::Value),
    ("M", "mode", Kind::Value),
    ("l", "length", Kind::Value),
    ("d", "distinct", Kind::Value),
    ("e", "expression", Kind::Value),
    ("ne", "not-expression", Kind::Value),
    ("n", "num", Kind::Multi),
    ("hh", "head-hold", Kind::Value),
];

#[derive(Clone, Copy)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Op {
    fn test(self, a: i64, b: i64) -> bool {
        match self {
            Op::Eq => a == b,
            Op::Ne => a != b,
            Op::Lt => a < b,
            Op::Le => a <= b,
            Op::Gt => a > b,
            Op::Ge => a >= b,
        }
    }
}

/// `T=2`, `HOLD<=1`, `[SZ]>=1` ... `None` target = hold count.
struct Equation {
    pieces: Option<u8>,
    op: Op,
    value: i64,
}

fn parse_equations(items: &[String]) -> Result<Vec<Equation>, String> {
    let mut out = Vec::new();
    for item in items.iter().flat_map(|s| s.split(',')) {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let ops = [("==", Op::Eq), ("!=", Op::Ne), ("<=", Op::Le), (">=", Op::Ge), ("=", Op::Eq), ("<", Op::Lt), (">", Op::Gt)];
        let (at, len, op) = ops
            .iter()
            .filter_map(|&(s, op)| item.find(s).map(|i| (i, s.len(), op)))
            .min_by_key(|&(i, len, _)| (i, usize::MAX - len))
            .ok_or_else(|| format!("Invalid equation: {item}"))?;
        let lhs = item[..at].trim().to_ascii_uppercase();
        let value: i64 = item[at + len..].trim().parse().map_err(|_| format!("Invalid equation: {item}"))?;
        let pieces = if lhs == "HOLD" {
            None
        } else {
            let mut set = 0u8;
            for c in lhs.chars().filter(|c| !"[]".contains(*c)) {
                set |= 1 << Piece::from_char(c).ok_or_else(|| format!("Invalid equation: {item}"))?.index();
            }
            Some(set)
        };
        out.push(Equation { pieces, op, value });
    }
    Ok(out)
}

/// Every sequence of each pattern (with duplicates across patterns).
fn expand(pattern: &Pattern) -> Vec<Vec<Piece>> {
    let seq = Sequences::new(vec![pattern.clone()], pattern.len());
    let mut out = Vec::new();
    let mut buf = Vec::new();
    fn go(seq: &Sequences, state: tetris_finger::pattern::SeqState, buf: &mut Vec<Piece>, out: &mut Vec<Vec<Piece>>) {
        let mut next = [(Piece::T, state); 7];
        let n = seq.next(state, &mut next);
        if n == 0 {
            out.push(buf.clone());
            return;
        }
        for &(p, s) in &next[..n] {
            buf.push(p);
            go(seq, s, buf, out);
            buf.pop();
        }
    }
    for root in seq.roots() {
        go(&seq, root, &mut buf, &mut out);
    }
    out
}

/// Orders in which pieces can be used from `input` with one hold slot.
/// `head_hold`: the first piece starts in hold. Returns `(order, hold count)`.
fn forward(input: &[Piece], head_hold: bool) -> Vec<(Vec<Piece>, usize)> {
    let mut out = Vec::new();
    fn go(input: &[Piece], i: usize, hold: Option<Piece>, used: &mut Vec<Piece>, holds: usize, out: &mut Vec<(Vec<Piece>, usize)>) {
        let Some(&current) = input.get(i) else {
            out.push((used.clone(), holds));
            if let Some(h) = hold {
                used.push(h);
                out.push((used.clone(), holds));
                used.pop();
            }
            return;
        };
        used.push(current);
        go(input, i + 1, hold, used, holds, out);
        used.pop();
        match hold {
            None => go(input, i + 1, Some(current), used, holds + 1, out),
            Some(h) => {
                used.push(h);
                go(input, i + 1, Some(current), used, holds + 1, out);
                used.pop();
            }
        }
    }
    if head_hold && !input.is_empty() {
        go(input, 1, Some(input[0]), &mut Vec::new(), 0, &mut out);
    } else {
        go(input, 0, None, &mut Vec::new(), 0, &mut out);
    }
    out
}

/// Original sequences (one piece longer, `None` = unknown) from which `target` can be used in order.
fn backward(target: &[Piece], head_hold: bool) -> Vec<(Vec<Option<Piece>>, usize)> {
    // Unknown pieces are variables; `Var(k)` is position k of the original sequence.
    #[derive(Clone, Copy, PartialEq)]
    enum Hold {
        Empty,
        Var(usize),
    }
    let mut out = Vec::new();
    #[allow(clippy::too_many_arguments)]
    fn go(target: &[Piece], t: usize, hold: Hold, seq: &mut Vec<Option<Piece>>, holds: usize, out: &mut Vec<(Vec<Option<Piece>>, usize)>) {
        if t == target.len() {
            let mut s = seq.clone();
            if hold == Hold::Empty {
                s.push(None);
            }
            out.push((s, holds));
            return;
        }
        // Use the arriving piece directly.
        seq.push(Some(target[t]));
        go(target, t + 1, hold, seq, holds, out);
        seq.pop();
        match hold {
            Hold::Empty => {
                // The arriving piece goes to hold, nothing is used.
                seq.push(None);
                let k = seq.len() - 1;
                go(target, t, Hold::Var(k), seq, holds + 1, out);
                seq.pop();
            }
            Hold::Var(k) => {
                // Swap: the held piece is used, the arriving one is held.
                let before = seq[k];
                if before.is_none() || before == Some(target[t]) {
                    seq[k] = Some(target[t]);
                    seq.push(None);
                    let n = seq.len() - 1;
                    go(target, t + 1, Hold::Var(n), seq, holds + 1, out);
                    seq.pop();
                    seq[k] = before;
                }
            }
        }
    }
    if head_hold {
        go(target, 0, Hold::Var(0), &mut vec![None], 0, &mut out);
    } else {
        go(target, 0, Hold::Empty, &mut Vec::new(), 0, &mut out);
    }
    out
}

fn seq(args: &[String]) -> Result<(), String> {
    let opts = Opts::parse(SEQ_SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("util seq", "expand patterns into sequences", SEQ_SPEC));
        return Ok(());
    }
    let patterns = load_patterns(&opts)?;
    let mode = opts.get("mode").unwrap_or("pass").to_ascii_lowercase();
    let length = opts.int("length")?.unwrap_or(-1);
    let distinct = opts.yes_no("distinct", true)?;
    let head_hold = opts.yes_no("head-hold", true)?;
    let equations = parse_equations(opts.all("num").unwrap_or(&[]))?;
    let expr = opts.get("expression").map(regex::Regex::new).transpose().map_err(|e| e.to_string())?;
    let not_expr = opts.get("not-expression").map(regex::Regex::new).transpose().map_err(|e| e.to_string())?;

    let counts_ok = |s: &[Option<Piece>], holds: usize| {
        equations.iter().all(|e| {
            let v = match e.pieces {
                None => holds as i64,
                Some(set) => s.iter().flatten().filter(|p| set & (1 << p.index()) != 0).count() as i64,
            };
            e.op.test(v, e.value)
        })
    };
    let text_ok = |t: &str| expr.as_ref().is_none_or(|r| r.is_match(t)) && not_expr.as_ref().is_none_or(|r| !r.is_match(t));
    let name = |s: &[Option<Piece>]| s.iter().map(|p| p.map_or('*', |p| p.name())).collect::<String>();

    let mut seen = HashSet::new();
    let mut emit = |t: String| {
        if !distinct || seen.insert(t.clone()) {
            println!("{t}");
        }
    };
    for pattern in &patterns {
        let n = pattern.len() as i64;
        let candidates: Vec<(Vec<Option<Piece>>, usize)> = match mode.as_str() {
            "pass" => expand(pattern).into_iter().map(|s| (s.into_iter().map(Some).collect(), 0)).collect(),
            "forward" => expand(pattern)
                .iter()
                .flat_map(|s| forward(s, head_hold))
                .map(|(s, h)| (s.into_iter().map(Some).collect(), h))
                .collect(),
            "backward" | "backward-and-pass" | "backward-pass" => expand(pattern).iter().flat_map(|s| backward(s, head_hold)).collect(),
            other => return Err(format!("Unsupported mode: {other}")),
        };
        let target = match (length, mode.as_str()) {
            (l, _) if l > 0 => l as usize,
            (_, "pass") => n as usize,
            (_, "forward") => (n - 1).max(1) as usize,
            _ => n as usize + 1,
        };
        for (s, holds) in candidates {
            if s.len() < target {
                continue;
            }
            // Hold count filter applies before shortening.
            if !equations.iter().filter(|e| e.pieces.is_none()).all(|e| e.op.test(holds as i64, e.value)) {
                continue;
            }
            let s = &s[..target];
            if !counts_ok(s, holds) {
                continue;
            }
            let text = name(s);
            if !text_ok(&text) {
                continue;
            }
            if mode.starts_with("backward-") {
                let mut all = vec![String::new()];
                for c in text.chars() {
                    all = if c == '*' {
                        all.iter().flat_map(|p| Piece::ALL.iter().map(move |q| format!("{p}{}", q.name()))).collect()
                    } else {
                        all.into_iter().map(|p| format!("{p}{c}")).collect()
                    };
                }
                for t in all {
                    emit(t);
                }
            } else {
                emit(text);
            }
        }
    }
    Ok(())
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
                let mut kept = Vec::new();
                for page in &pages {
                    if !page.lock {
                        continue;
                    }
                    if let Some(op) = page.op
                        && !colors.contains(&piece_color(op.piece))
                    {
                        kept.push(op.placement());
                    }
                    if page.rise || page.mirror {
                        break;
                    }
                }
                fumen::encode(&fumen::pages_from_ops(&reduced_base, &kept, &pages[0].comment))
            }
            other => return Err(format!("Unsupported mode: {other}")),
        };
        println!("{}", fumen::url(&out));
    }
    Ok(())
}
