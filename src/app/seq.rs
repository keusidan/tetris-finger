//! `util seq`: expand patterns into sequences, optionally through the hold.

use std::collections::HashSet;
use std::io::Write;

use super::common::*;
use super::seq_fast::{Code, Job, Seen};
use tetris_finger::pattern::Pattern;
use tetris_finger::piece::Piece;

pub const SEQ_SPEC: Spec = &[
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

const TOO_SHORT: &str = "Index out of bounds (the pattern is too short for this mode)";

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

    /// `3 < T` is `T > 3`.
    fn flip(self) -> Op {
        match self {
            Op::Eq => Op::Eq,
            Op::Ne => Op::Ne,
            Op::Lt => Op::Gt,
            Op::Le => Op::Ge,
            Op::Gt => Op::Lt,
            Op::Ge => Op::Le,
        }
    }
}

/// `T=2` (a piece's count) or `HOLD<=1` (how many times the hold was used).
struct Equations {
    pieces: Vec<(Piece, Op, i64)>,
    hold: Option<(Op, i64)>,
}

fn piece_of(s: &str) -> Option<Piece> {
    match s {
        "t" | "i" | "o" | "s" | "z" | "l" | "j" => Piece::from_char(s.chars().next()?.to_ascii_uppercase()),
        _ => None,
    }
}

/// solution-finder's `EquationInterpreter`.
fn parse_equations(items: &[String]) -> Result<Equations, String> {
    let mut out = Equations { pieces: Vec::new(), hold: None };
    for item in items {
        for equation in item.split(',') {
            let trim = equation.trim();
            let head = trim.find('<').or_else(|| trim.find('>')).or_else(|| trim.find('!')).or_else(|| trim.find('=')).ok_or("Not found operator")?;
            let end = if trim.len() - 1 <= head || trim.as_bytes()[head + 1] != b'=' { head } else { head + 1 };
            let left = equation[..head].trim().to_ascii_lowercase();
            let op_str = equation[head..=end].trim().to_ascii_lowercase();
            let right = equation[end + 1..].trim().to_ascii_lowercase();
            if left.is_empty() {
                return Err("Left operand is blank".to_owned());
            }
            if right.is_empty() {
                return Err("Right operand is blank".to_owned());
            }
            let is_target = |s: &str| s == "hold" || piece_of(s).is_some();
            if is_target(&left) == is_target(&right) {
                return Err("Invalid operand".to_owned());
            }
            let mut op = match op_str.as_str() {
                "=" | "==" => Op::Eq,
                "!=" => Op::Ne,
                "<" => Op::Lt,
                "<=" => Op::Le,
                ">" => Op::Gt,
                ">=" => Op::Ge,
                other => return Err(format!("Invalid operator: operator={other}")),
            };
            let (target, number) = if is_target(&left) { (left, right) } else { op = op.flip(); (right, left) };
            let value: i64 = number.parse().map_err(|_| format!("Invalid number: {number}"))?;
            if value < 0 {
                return Err("Negative value is unsupported".to_owned());
            }
            if target == "hold" {
                if out.hold.is_some() {
                    return Err("Duplicate hold equations".to_owned());
                }
                out.hold = Some((op, value));
            } else {
                out.pieces.push((piece_of(&target).unwrap(), op, value));
            }
        }
    }
    Ok(out)
}

/// solution-finder's `CombinationIterable` order (over positions of `items`).
fn combinations(items: &[Piece], pop: usize) -> Vec<Vec<Piece>> {
    let size = items.len();
    // Mirrors the Java iterator, including enumerating the complement when that is the smaller side.
    let reverse = size - pop < pop;
    let k = if reverse { size - pop } else { pop };
    let mut keys: Vec<usize> = (0..k).collect();
    let get = |keys: &[usize]| -> Vec<Piece> {
        if reverse {
            items.iter().enumerate().filter(|(i, _)| !keys.contains(i)).map(|(_, &p)| p).collect()
        } else {
            keys.iter().map(|&i| items[i]).collect()
        }
    };
    let mut out = Vec::new();
    if k == 0 {
        out.push(items.to_vec());
        return out;
    }
    out.push(get(&keys));
    loop {
        let mut index = k as isize - 1;
        while index >= 0 {
            let i = index as usize;
            keys[i] += 1;
            if keys[i] >= size {
                index -= 1;
                continue;
            }
            if i < k - 1 {
                keys[i + 1] = keys[i];
            } else {
                break;
            }
            index += 1;
        }
        if keys[0] >= size {
            return out;
        }
        out.push(get(&keys));
    }
}

/// `AllPermutationIterable` (Steinhaus-Johnson-Trotter order).
fn all_permutations(items: &[Piece]) -> Vec<Vec<Piece>> {
    let n = items.len();
    let mut keys: Vec<usize> = (0..n).collect();
    let mut direction = vec![false; n];
    let mut next = Some(items.to_vec());
    let mut out = Vec::new();
    while let Some(current) = next.take() {
        out.push(current);
        let mut largest: Option<(usize, usize)> = None; // (key, index)
        for i in 0..n {
            let mobile = (direction[i] && i + 1 < n && keys[i] > keys[i + 1]) || (!direction[i] && i > 0 && keys[i] > keys[i - 1]);
            if mobile && largest.is_none_or(|(k, _)| keys[i] > k) {
                largest = Some((keys[i], i));
            }
        }
        let Some((largest_key, at)) = largest else { break };
        let other = if direction[at] { at + 1 } else { at - 1 };
        keys.swap(at, other);
        direction.swap(at, other);
        let mut list = Vec::with_capacity(n);
        for i in 0..n {
            if largest_key < keys[i] {
                direction[i] = !direction[i];
            }
            list.push(items[keys[i]]);
        }
        next = Some(list);
    }
    out
}

/// Options of each element in solution-finder's order (`PermutationIterable` per element).
fn element_options(pattern: &Pattern) -> Vec<Vec<Vec<Piece>>> {
    pattern
        .elements
        .iter()
        .map(|e| {
            let items: Vec<Piece> = Piece::ALL.iter().copied().filter(|p| e.set & (1 << p.index()) != 0).collect();
            combinations(&items, e.count as usize).iter().flat_map(|c| all_permutations(c)).collect()
        })
        .collect()
}

/// Number of sequences `for_each_sequence` visits (duplicates included).
pub fn sequence_count(pattern: &Pattern) -> u128 {
    element_options(pattern).iter().map(|o| o.len() as u128).product()
}

/// Visits every sequence of the pattern in solution-finder's order (elements nested left to right).
pub fn for_each_sequence(pattern: &Pattern, mut f: impl FnMut(&[Piece])) {
    fn go(options: &[Vec<Vec<Piece>>], index: usize, buf: &mut Vec<Piece>, f: &mut dyn FnMut(&[Piece])) {
        if index == options.len() {
            f(buf);
            return;
        }
        for option in &options[index] {
            let len = buf.len();
            buf.extend_from_slice(option);
            go(options, index + 1, buf, f);
            buf.truncate(len);
        }
    }
    go(&element_options(pattern), 0, &mut Vec::new(), &mut f);
}

fn expand(pattern: &Pattern) -> Vec<Vec<Piece>> {
    let mut out = Vec::new();
    for_each_sequence(pattern, |s| out.push(s.to_vec()));
    out
}

/// Index lists (into the input) with the number of holds used, as solution-finder's
/// `CountForwardOrderLookUp*`: the orders `to_depth` pieces can come out of the hold
/// when `to_depth` of the `from_depth` inputs are used.
fn forward_lookup(to_depth: usize, from_depth: usize, starts_without_hold: bool) -> Result<Vec<(Vec<i32>, i32)>, String> {
    let over = to_depth < from_depth;
    if to_depth == 1 {
        return if starts_without_hold {
            Ok(vec![(vec![0], 0), (vec![1], 1)])
        } else if over {
            Ok(vec![(vec![0], 1), (vec![1], 0)])
        } else {
            Err("Hold is empty always".to_owned())
        };
    }
    // (blocks, hold count)
    let mut c: Vec<(Vec<i32>, i32)> = if starts_without_hold { vec![(vec![0, 1], 0), (vec![1, 0], 1)] } else { vec![(vec![1, 0], 0), (vec![0, 1], 1)] };
    let add_last_two = |b: &mut Vec<i32>, n: i32| b.insert(b.len() - 1, n);
    for depth in 2..to_depth {
        let n = depth as i32;
        for i in 0..c.len() {
            let mut freeze = c[i].clone();
            if !starts_without_hold || c[i].1 > 0 {
                add_last_two(&mut c[i].0, n); // place
                freeze.0.push(n); // hold
                freeze.1 += 1;
            } else {
                add_last_two(&mut c[i].0, n); // hold
                c[i].1 += 1;
                freeze.0.push(n); // place
            }
            c.push(freeze);
        }
    }
    if over {
        let n = to_depth as i32;
        for i in 0..c.len() {
            let freeze = c[i].clone();
            let has_hold = !starts_without_hold || c[i].1 > 0;
            let replace_last = |b: &mut Vec<i32>| {
                let last = b.len() - 1;
                b[last] = n;
            };
            if has_hold {
                replace_last(&mut c[i].0); // place
                let mut f = freeze;
                f.1 += 1; // hold
                c.push(f);
            } else {
                replace_last(&mut c[i].0); // hold
                c[i].1 += 1;
                c.push(freeze); // place
            }
        }
    } else {
        for cand in &mut c {
            if !starts_without_hold || cand.1 > 0 {
                cand.1 += 1;
            }
        }
    }
    Ok(c)
}

/// `CountReverseOrderLookUp*`: the original sequences (as indexes into the output, `-1` = anything)
/// the hold can turn into an output of `to_depth` pieces, with the holds used.
fn reverse_lookup(to_depth: usize, from_depth: usize, starts_without_hold: bool) -> Vec<(Vec<i32>, i32)> {
    #[derive(Clone)]
    struct Order {
        blocks: Vec<i32>,
        stock: usize,
        hold: i32,
        first_add: bool,
    }
    let stock = |o: &mut Order, n: i32| {
        o.blocks.insert(o.stock, n);
        if starts_without_hold {
            o.stock = o.blocks.len();
            if o.first_add {
                o.hold += 1;
            }
        } else {
            if o.stock != 0 {
                o.hold += 1;
            }
            o.stock = o.blocks.len();
        }
    };
    let mut c = vec![Order { blocks: Vec::new(), stock: 0, hold: 0, first_add: false }];
    for depth in 0..from_depth {
        let number = if depth < to_depth { depth as i32 } else { -1 };
        if depth + 1 < from_depth {
            for i in 0..c.len() {
                let mut freeze = c[i].clone();
                c[i].blocks.push(number);
                c[i].first_add = true;
                stock(&mut freeze, number);
                c.push(freeze);
            }
        } else {
            for o in &mut c {
                stock(o, number);
            }
        }
    }
    if to_depth == from_depth {
        for o in &mut c {
            if !starts_without_hold || o.hold > 0 {
                o.hold += 1;
            }
        }
    }
    c.into_iter().map(|o| (o.blocks, o.hold)).collect()
}

pub fn seq(args: &[String]) -> Result<(), String> {
    let opts = Opts::parse(SEQ_SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("util seq", "expand patterns into sequences", SEQ_SPEC));
        return Ok(());
    }
    let patterns = load_patterns(&opts)?;
    let mode = opts.get("mode").unwrap_or("pass").trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "pass" | "forward" | "backward" | "backward-pass" | "backward-and-pass") {
        return Err(format!("Unsupported mode: mode={mode}"));
    }
    let length = opts.int("length")?.unwrap_or(-1);
    let limit = (length > 0).then_some(length as usize);
    let distinct = opts.yes_no("distinct", true)?;
    let starts_without_hold = !opts.yes_no("head-hold", true)?;
    let equations = parse_equations(opts.all("num").unwrap_or(&[]))?;
    let expr = opts.get("expression").map(str::trim).filter(|e| !e.is_empty()).map(regex::Regex::new).transpose().map_err(|e| e.to_string())?;
    let not_expr = opts.get("not-expression").map(str::trim).filter(|e| !e.is_empty()).map(regex::Regex::new).transpose().map_err(|e| e.to_string())?;

    let request = Request { mode: &mode, limit, distinct, starts_without_hold, equations: &equations, expr: expr.as_ref(), not_expr: not_expr.as_ref() };
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let result = request.write(&patterns, &mut out);
    out.flush().map_err(|e| e.to_string())?;
    result
}

struct Request<'a> {
    mode: &'a str,
    limit: Option<usize>,
    distinct: bool,
    starts_without_hold: bool,
    equations: &'a Equations,
    expr: Option<&'a regex::Regex>,
    not_expr: Option<&'a regex::Regex>,
}

impl Request<'_> {
    fn text_ok(&self, t: &str) -> bool {
        self.expr.is_none_or(|r| r.is_match(t)) && self.not_expr.is_none_or(|r| !r.is_match(t))
    }

    fn write(&self, patterns: &[Pattern], out: &mut impl Write) -> Result<(), String> {
        let (mut short, mut long) = (Seen::<u64>::default(), Seen::<u128>::default());
        let mut listed = HashSet::new();
        for pattern in patterns {
            let mut orders = self.orders(pattern.len())?;
            // Longer lines (only fixed pieces make them possible) are written one by one.
            let longest = orders.iter().map(Vec::len).max().unwrap_or(0);
            if longest > u128::PIECES {
                self.write_listed(pattern, &mut listed, out)?;
                continue;
            }
            // The first sequence stops at the first order that asks for a piece it does not have.
            let missing = orders.iter().position(|o| o.iter().any(|&i| i >= pattern.len() as i32));
            let mut elements = element_options(pattern);
            if let Some(at) = missing {
                orders.truncate(at);
                elements.iter_mut().for_each(|e| e.truncate(1));
            }
            let keep = |line: &str| {
                self.equations.pieces.iter().all(|&(p, op, v)| op.test(line.chars().filter(|&c| c == p.name()).count() as i64, v)) && self.text_ok(line)
            };
            let job = Job { elements: &elements, orders: &orders, keep, each_piece: self.mode.starts_with("backward-"), distinct: self.distinct };
            let done = if longest <= u64::PIECES { job.run(&mut short, out) } else { job.run(&mut long, out) };
            done.map_err(|e| e.to_string())?;
            if missing.is_some() {
                return Err(TOO_SHORT.to_owned());
            }
        }
        Ok(())
    }

    /// What each line of a pattern of `depth` pieces is made of: indexes into the sequence, `-1` =
    /// any piece; cut to the length asked for.
    fn orders(&self, depth: usize) -> Result<Vec<Vec<i32>>, String> {
        let lookup = match self.mode {
            "pass" => return Ok(vec![(0..self.limit.map_or(depth, |l| l.min(depth)) as i32).collect()]),
            "forward" => forward_lookup(self.forward_depth(depth), depth, self.starts_without_hold)?,
            _ if depth == 0 => return Err("Pattern is empty".to_owned()),
            _ => reverse_lookup(depth, self.backward_depth(depth), self.starts_without_hold),
        };
        // A piece that is missing counts even when the line is cut before it.
        let missing = |o: &[i32]| o.iter().any(|&i| i >= depth as i32);
        Ok(lookup
            .into_iter()
            .filter(|&(_, holds)| self.hold_ok(holds))
            .map(|(mut o, _)| {
                if !missing(&o) {
                    o.truncate(self.limit.unwrap_or(o.len()));
                }
                o
            })
            .collect())
    }

    fn hold_ok(&self, holds: i32) -> bool {
        self.equations.hold.is_none_or(|(op, v)| op.test(holds as i64, v))
    }

    fn forward_depth(&self, depth: usize) -> usize {
        match self.limit {
            Some(l) => depth.min(l),
            None => depth.saturating_sub(1),
        }
    }

    fn backward_depth(&self, depth: usize) -> usize {
        match self.limit {
            Some(l) => depth.max(l),
            None => depth + 1,
        }
    }

    /// The lines of one pattern, one after the other, for any length.
    fn write_listed(&self, pattern: &Pattern, seen: &mut HashSet<String>, out: &mut impl Write) -> Result<(), String> {
        let counts_ok = |s: &[Option<Piece>]| {
            self.equations.pieces.iter().all(|&(p, op, v)| op.test(s.iter().filter(|&&q| q == Some(p)).count() as i64, v))
        };
        let hold_ok = |holds: i32| self.hold_ok(holds);
        let text_ok = |t: &str| self.text_ok(t);
        let name = |s: &[Option<Piece>]| s.iter().map(|p| p.map_or('*', |p| p.name())).collect::<String>();

        let mut failed = Ok(());
        let mut emit = |t: String| {
            if failed.is_ok() && (!self.distinct || seen.insert(t.clone())) {
                failed = writeln!(out, "{t}");
            }
        };
        let take = |s: &[Option<Piece>]| -> Vec<Option<Piece>> { s[..self.limit.map_or(s.len(), |l| l.min(s.len()))].to_vec() };
        let depth = pattern.len();
        let sequences = expand(pattern);
        match self.mode {
            "pass" => {
                for s in &sequences {
                    let s: Vec<Option<Piece>> = take(&s.iter().map(|&p| Some(p)).collect::<Vec<_>>());
                    if counts_ok(&s) && text_ok(&name(&s)) {
                        emit(name(&s));
                    }
                }
            }
            "forward" => {
                let lookup = forward_lookup(self.forward_depth(depth), depth, self.starts_without_hold)?;
                for s in &sequences {
                    for (indexes, holds) in &lookup {
                        if !hold_ok(*holds) {
                            continue;
                        }
                        if indexes.iter().any(|&i| i as usize >= s.len()) {
                            return Err(TOO_SHORT.to_owned());
                        }
                        let ordered: Vec<Option<Piece>> = indexes.iter().map(|&i| Some(s[i as usize])).collect();
                        let ordered = take(&ordered);
                        if counts_ok(&ordered) && text_ok(&name(&ordered)) {
                            emit(name(&ordered));
                        }
                    }
                }
            }
            _ => {
                if depth == 0 {
                    return Err("Pattern is empty".to_owned());
                }
                let lookup = reverse_lookup(depth, self.backward_depth(depth), self.starts_without_hold);
                for s in &sequences {
                    for (indexes, holds) in &lookup {
                        if !hold_ok(*holds) {
                            continue;
                        }
                        let original: Vec<Option<Piece>> = indexes.iter().map(|&i| (i >= 0).then(|| s[i as usize])).collect();
                        let original = take(&original);
                        if !counts_ok(&original) {
                            continue;
                        }
                        let text = name(&original);
                        if !text_ok(&text) {
                            continue;
                        }
                        if self.mode == "backward" {
                            emit(text);
                        } else {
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
                        }
                    }
                }
            }
        }
        failed.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parallel way writes the same lines in the same order as one line after the other.
    #[test]
    fn same_lines_as_listed() {
        let any = |s: &str| Some(regex::Regex::new(s).unwrap());
        let sets = ["*p4", "[TIO]!,*p2", "T,I,T;*p3;TIT", "*p2,*p2", "*p1", "*p2;[SZ]!", "TIOLJSZTIOLJSZTIO,*p1"];
        for mode in ["pass", "forward", "backward", "backward-pass"] {
            for set in sets {
                let patterns = tetris_finger::pattern::parse_patterns(set.split(';')).unwrap();
                if patterns[0].len() > 8 && mode != "pass" {
                    continue;
                }
                for limit in [None, Some(1), Some(2), Some(3), Some(6)] {
                    // Every missing piece multiplies the lines by seven.
                    if limit == Some(6) && mode == "backward-pass" && patterns.iter().any(|p| p.len() < 4) {
                        continue;
                    }
                    for distinct in [true, false] {
                        for starts_without_hold in [true, false] {
                            for (num, expr, not_expr) in [(None, None, None), (Some("T=1,HOLD<=2"), None, None), (None, any("^.?[TI]"), any("Z$|\\*S"))] {
                                let equations = parse_equations(&num.map(str::to_owned).into_iter().collect::<Vec<_>>()).unwrap();
                                let request = Request { mode, limit, distinct, starts_without_hold, equations: &equations, expr: expr.as_ref(), not_expr: not_expr.as_ref() };
                                let (mut fast, mut listed) = (Vec::new(), Vec::new());
                                let got = request.write(&patterns, &mut fast);
                                let mut seen = HashSet::new();
                                let want = patterns.iter().try_for_each(|p| request.write_listed(p, &mut seen, &mut listed));
                                let what = format!("{mode} {set} {limit:?} {distinct} {starts_without_hold} {num:?}");
                                assert_eq!(got, want, "{what}");
                                assert!(fast == listed, "{what}");
                            }
                        }
                    }
                }
            }
        }
    }
}
