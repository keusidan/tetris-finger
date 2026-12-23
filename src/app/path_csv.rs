//! `path -f csv`: solution-finder's four CSV layouts (`--key none|solution|pattern|use`).
//!
//! The lists in these files are far larger than the solutions they come from, so nothing but the
//! solutions is kept: the sequences of a row are worked out while the row is written.

use super::common::write_rows;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::io::{self, Write};
use tetris_finger::colorfield::{ColorField, EMPTY, FUMEN_HEIGHT, piece_color};
use tetris_finger::field::{FieldDef, WIDTH};
use tetris_finger::fumen;
use tetris_finger::path::{self, PathResult, Solution};
use tetris_finger::path_hold::{HoldUniverse, Stack};
use tetris_finger::pattern::{NO_STATE, Pattern, SeqDfa, SeqState, Sequences};
use tetris_finger::percent::{Bits, evaluate_prefix, evaluate_serial, prefix_position};
use tetris_finger::piece::Piece;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// One line of operations per solution (`<name>_unique.csv`, `<name>_minimal.csv`).
    None,
    Solution,
    Pattern,
    Use,
}

impl Key {
    pub fn parse(text: &str) -> Result<Key, String> {
        Ok(match text.trim().to_ascii_lowercase().as_str() {
            "none" | "n" => Key::None,
            "solution" | "s" => Key::Solution,
            "pattern" | "p" => Key::Pattern,
            "use" | "u" => Key::Use,
            _ => return Err(format!("Unsupported CSV key: key={text}")),
        })
    }
}

/// What every layout needs.
pub struct Source<'a> {
    pub base: &'a ColorField,
    pub field: &'a FieldDef,
    pub result: &'a PathResult,
    pub patterns: &'a [Pattern],
    pub use_hold: bool,
    pub split: bool,
    pub pool: &'a rayon::ThreadPool,
}

/// `;`-separated lists.
struct List<'a> {
    text: &'a mut Vec<u8>,
    first: bool,
}

impl<'a> List<'a> {
    fn new(text: &'a mut Vec<u8>) -> List<'a> {
        List { text, first: true }
    }

    fn next(&mut self) -> &mut Vec<u8> {
        if !std::mem::take(&mut self.first) {
            self.text.push(b';');
        }
        self.text
    }

    fn sequence(&mut self, seq: &[u8]) {
        self.next().extend(seq.iter().map(|&p| Piece::from_index(p as usize).name() as u8));
    }

    fn counters<'c>(&mut self, counters: impl IntoIterator<Item = &'c Counter>) {
        for c in counters {
            self.next();
            write_counter(self.text, c);
        }
    }
}

type Counter = [u8; 7];

fn write_counter(text: &mut Vec<u8>, c: &Counter) {
    for (p, &n) in c.iter().enumerate() {
        text.extend(std::iter::repeat_n(Piece::from_index(p).name() as u8, n as usize));
    }
}

fn solution_counter(solution: &Solution) -> Counter {
    let mut c = [0u8; 7];
    for op in &solution.operations {
        c[op.piece.index()] += 1;
    }
    c
}

/// The solution's fumen: one page with every piece drawn (comment: the pieces in build order), or
/// with `split` one page per piece.
fn fumen_of(base: &ColorField, field: &FieldDef, solution: &Solution, split: bool) -> String {
    if split {
        return fumen::encode(&fumen::pages_from_ops(base, &solution.operations, ""));
    }
    let mut drawn = base.clone();
    drawn.rows.resize(FUMEN_HEIGHT, [EMPTY; WIDTH]);
    for (piece, x, y) in path::solution_cells(field, &solution.operations) {
        drawn.set(x, y, piece_color(piece));
    }
    let mut page = fumen::Page::new(drawn);
    page.comment = solution.operations.iter().map(|p| p.piece.name()).collect();
    fumen::encode(&[page])
}

fn ones(bits: &Bits) -> u64 {
    bits.words.iter().map(|w| w.count_ones() as u64).sum()
}

/// `order` sorted by `count`, most first.
fn most_first(count: &[u64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..count.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(count[i]));
    order
}

impl Source<'_> {
    fn need(&self) -> usize {
        self.result.stats.need_pieces
    }

    fn universe(&self) -> HoldUniverse {
        HoldUniverse::new(self.patterns, self.need(), self.use_hold)
    }

    fn stacks(&self) -> &[Stack] {
        &self.result.stacks
    }

    fn fumens(&self) -> Vec<String> {
        self.pool.install(|| self.result.solutions.par_iter().map(|s| fumen_of(self.base, self.field, s, self.split)).collect())
    }

    /// Solutions, those with the most sequences (hold outputs too) first.
    fn ranking(&self, universe: &HoldUniverse) -> Vec<usize> {
        most_first(&self.pool.install(|| self.stacks().par_iter().map(|s| ones(&universe.covered(s))).collect::<Vec<_>>()))
    }

    /// `--key solution`: one row per solution.
    pub fn write_solutions(&self, out: &mut dyn Write) -> io::Result<()> {
        let universe = self.universe();
        let given = SeqDfa::new(&Sequences::new(self.patterns.to_vec(), self.result.stats.pop_count));
        let count: Vec<u64> = self.pool.install(|| self.stacks().par_iter().map(|s| ones(&evaluate_serial(&s.graph(), &given, self.use_hold))).collect());
        out.write_all("テト譜,使用ミノ,対応ツモ数 (対地形&パターン),対応ツモ数 (対地形),対応ツモ数 (対パターン),ツモ (対地形&パターン),ツモ (対地形),ツモ (対パターン)\n".as_bytes())?;
        write_rows(self.pool, out, &most_first(&count), 1, |text, i| {
            let (solution, stack) = (&self.result.solutions[i], &self.stacks()[i]);
            let (mut valid, mut other) = (Vec::new(), Vec::new());
            let (mut valid_list, mut other_list) = (List::new(&mut valid), List::new(&mut other));
            let (mut valid_count, mut other_count) = (0, 0);
            stack.for_each_order(|order| {
                if universe.is_valid(order) {
                    valid_list.sequence(order);
                    valid_count += 1;
                } else {
                    other_list.sequence(order);
                    other_count += 1;
                }
            });
            let covered = universe.covered(stack);
            write!(text, "{},", fumen::url(&fumen_of(self.base, self.field, solution, self.split)))?;
            write_counter(text, &solution_counter(solution));
            write!(text, ",{valid_count},{},{},", valid_count + other_count, ones(&covered))?;
            text.extend_from_slice(&valid);
            text.push(b',');
            // Every order, those that count first.
            text.extend_from_slice(&valid);
            if valid_count > 0 && other_count > 0 {
                text.push(b';');
            }
            text.extend_from_slice(&other);
            text.push(b',');
            let mut list = List::new(text);
            universe.all.for_each_sequence(&covered, |s| list.sequence(s));
            text.push(b'\n');
            Ok(())
        })
    }

    /// `--key pattern`: one row per sequence; returns the (buildable, all) sequence counts.
    pub fn write_patterns(&self, out: &mut dyn Write) -> io::Result<(usize, usize)> {
        let need = self.need();
        let depth = if self.use_hold { need + 1 } else { need };
        let longest = self.patterns.iter().map(Pattern::len).max().unwrap_or(0);
        // solution-finder lists the sequences of each pattern line separately, so a sequence that
        // several lines produce is written once per line.
        let rows = listed_sequences(self.patterns, depth);
        // Lines shorter than the others are listed but never matched when a piece is left over.
        let matched = |p: &&Pattern| !(self.use_hold && need < longest) || p.len() > need;
        let dfa = SeqDfa::new(&Sequences::new(self.patterns.iter().filter(matched).cloned().collect(), depth));

        let rank = self.ranking(&self.universe());
        let fumens = self.fumens();
        let mut counters: Vec<Counter> = self.result.solutions.iter().map(solution_counter).collect();
        let used: Vec<Counter> = counters.clone();
        counters.sort();
        counters.dedup();
        let used: Vec<usize> = used.iter().map(|c| counters.binary_search(c).expect("listed")).collect();

        out.write_all("ツモ,対応地形数,使用ミノ,未使用ミノ,テト譜\n".as_bytes())?;
        let success = std::sync::atomic::AtomicUsize::new(0);
        // Sequences with the same first two pieces at a time: the sets of all solutions over
        // every sequence would not fit in memory.
        for part in rows.chunk_by(|a, b| a.starts_alike(b)) {
            let prefix: Vec<u8> = part[0].pieces().take(2).collect();
            let below = prefix_position(&dfa, &prefix.iter().map(|&p| Piece::from_index(p as usize)).collect::<Vec<_>>());
            let sets: Vec<Bits> = match below {
                Some(_) => self.pool.install(|| rank.par_iter().map(|&i| evaluate_prefix(&self.stacks()[i].graph(), &dfa, self.use_hold, &prefix)).collect()),
                None => Vec::new(),
            };
            let start = below.map_or(0, |(_, offset)| offset);
            let blocks: Vec<&[Row]> = part.chunks(256).collect();
            write_rows(self.pool, out, &blocks, 1, |text, block| {
                let places: Vec<Option<u64>> = block.iter().map(|r| r.place(&dfa).map(|at| at - start)).collect();
                let from = places.iter().flatten().min().copied().unwrap_or(0);
                let to = places.iter().flatten().max().map_or(0, |&at| at + 1);
                // Solutions of each sequence, in the order they are written.
                let mut lists: Vec<Vec<u32>> = vec![Vec::new(); (to - from.min(to)) as usize];
                for (&i, bits) in rank.iter().zip(&sets) {
                    bits.for_each_in(from, to, |at| lists[(at - from) as usize].push(i as u32));
                }
                for (row, place) in block.iter().zip(&places) {
                    let valid: &[u32] = place.map_or(&[], |at| &lists[(at - from) as usize]);
                    success.fetch_add(usize::from(!valid.is_empty()), std::sync::atomic::Ordering::Relaxed);
                    let mut uses: Vec<usize> = valid.iter().map(|&i| used[i as usize]).collect();
                    uses.sort_unstable();
                    uses.dedup();
                    let uses: Vec<Counter> = uses.into_iter().map(|u| counters[u]).collect();
                    let mut order = [0u8; 7];
                    row.pieces().for_each(|p| order[p as usize] += 1);
                    let mut rest: Vec<Counter> = uses.iter().map(|u| std::array::from_fn(|p| order[p].saturating_sub(u[p]))).collect();
                    rest.sort();
                    rest.dedup();
                    List::new(text).sequence(&row.pieces().collect::<Vec<_>>());
                    write!(text, ",{},", valid.len())?;
                    List::new(text).counters(&uses);
                    text.push(b',');
                    List::new(text).counters(&rest);
                    text.push(b',');
                    let mut list = List::new(text);
                    valid.iter().for_each(|&i| list.next().extend_from_slice(fumens[i as usize].as_bytes()));
                    text.push(b'\n');
                }
                Ok(())
            })?;
        }
        Ok((success.into_inner(), rows.len()))
    }

    /// `--key use`: one row per combination of pieces; returns the number of combinations.
    pub fn write_uses(&self, out: &mut dyn Write) -> io::Result<usize> {
        let need = self.need();
        // Piece sets of each pattern line; when the lines are longer than the field takes, every way of
        // choosing `need` pieces by position (so a set can appear several times, as in solution-finder).
        let longest = self.patterns.iter().map(Pattern::len).max().unwrap_or(0);
        let mut combos: std::collections::BTreeMap<Counter, usize> = std::collections::BTreeMap::new();
        for pattern in self.patterns {
            for all in pattern_counters(pattern) {
                if longest <= need {
                    *combos.entry(all).or_default() += 1;
                    continue;
                }
                let mut subs = Vec::new();
                sub_counters(&all, need, 0, &mut [0; 7], &mut subs);
                for sub in subs {
                    let ways: u64 = (0..7).map(|p| binomial(all[p] as u64, sub[p] as u64)).product();
                    *combos.entry(sub).or_default() += ways as usize;
                }
            }
        }
        let universe = self.universe();
        let fumens = self.fumens();
        let mut by_counter: FxHashMap<Counter, Vec<usize>> = FxHashMap::default();
        for (i, s) in self.result.solutions.iter().enumerate() {
            by_counter.entry(solution_counter(s)).or_default().push(i);
        }
        out.write_all("使用ミノ,対応地形数,対応ツモ数 (対パターン),テト譜,ツモ (対パターン)\n".as_bytes())?;
        for (c, &times) in &combos {
            let mut text = Vec::new();
            write_counter(&mut text, c);
            let Some(valid) = by_counter.get(c) else {
                text.extend_from_slice(b",0,0,,\n");
                for _ in 0..times {
                    out.write_all(&text)?;
                }
                continue;
            };
            // The sequences of every solution together, and how many each one has.
            let tasks: Vec<(Bits, Vec<(usize, u64)>)> = self.pool.install(|| {
                valid
                    .par_chunks(valid.len().div_ceil(self.pool.current_num_threads() * 4))
                    .map(|ids| {
                        let mut union = Bits::zeros(universe.all.count[0]);
                        let mut counts = Vec::new();
                        for &i in ids {
                            let bits = universe.covered(&self.stacks()[i]);
                            counts.push((i, ones(&bits)));
                            union.or_at(&bits, 0);
                        }
                        (union, counts)
                    })
                    .collect()
            });
            let mut union = Bits::zeros(universe.all.count[0]);
            let mut counts: Vec<(usize, u64)> = Vec::new();
            for (bits, part) in tasks {
                union.or_at(&bits, 0);
                counts.extend(part);
            }
            counts.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
            write!(text, ",{},{},", valid.len(), ones(&union))?;
            let mut list = List::new(&mut text);
            counts.iter().for_each(|&(i, _)| list.next().extend_from_slice(fumens[i].as_bytes()));
            text.push(b',');
            let mut list = List::new(&mut text);
            universe.all.for_each_sequence(&union, |s| list.sequence(s));
            text.push(b'\n');
            for _ in 0..times {
                out.write_all(&text)?;
            }
        }
        Ok(combos.values().sum())
    }
}

/// A sequence in 4 bits per piece from the top (0 = no piece), so that numbers sort like sequences.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Row(u128);

impl Row {
    fn pieces(self) -> impl Iterator<Item = u8> {
        (0..32).map(move |i| (self.0 >> (124 - 4 * i)) as u8 & 15).take_while(|&p| p != 0).map(|p| p - 1)
    }

    /// The first two pieces are the same.
    fn starts_alike(&self, other: &Row) -> bool {
        (self.0 ^ other.0) >> 120 == 0
    }

    /// Index of the sequence among those of `dfa`.
    fn place(self, dfa: &SeqDfa) -> Option<u64> {
        let (mut state, mut at) = (0u32, 0u64);
        for p in self.pieces() {
            let next = &dfa.next[state as usize];
            if next[p as usize] == NO_STATE {
                return None;
            }
            at += next[..p as usize].iter().filter(|&&t| t != NO_STATE).map(|&t| dfa.count[t as usize]).sum::<u64>();
            state = next[p as usize];
        }
        dfa.is_leaf(state).then_some(at)
    }
}

/// The sequences of every pattern line, sorted, once for each line that gives them.
fn listed_sequences(patterns: &[Pattern], depth: usize) -> Vec<Row> {
    fn walk(all: &Sequences, state: SeqState, seq: u128, len: usize, rows: &mut Vec<Row>) {
        let mut out = [(Piece::T, state); 7];
        let n = all.next(state, &mut out);
        if n == 0 {
            rows.push(Row(seq));
        }
        for &(p, next) in &out[..n] {
            walk(all, next, seq | (p.index() as u128 + 1) << (124 - 4 * len), len + 1, rows);
        }
    }
    let mut rows = Vec::new();
    for pattern in patterns {
        let one = Sequences::new(vec![pattern.clone()], depth);
        let root = one.roots().next().expect("one pattern");
        walk(&one, root, 0, 0, &mut rows);
    }
    rows.sort_unstable();
    rows
}

/// The piece sets of a pattern, each once.
fn pattern_counters(pattern: &Pattern) -> Vec<Counter> {
    let mut sets: Vec<Counter> = vec![[0; 7]];
    for e in &pattern.elements {
        let from: Counter = std::array::from_fn(|p| e.set >> p & 1);
        let mut choices = Vec::new();
        sub_counters(&from, e.count as usize, 0, &mut [0; 7], &mut choices);
        sets = sets.iter().flat_map(|s| choices.iter().map(|c| std::array::from_fn(|p| s[p] + c[p]))).collect();
        sets.sort();
        sets.dedup();
    }
    sets
}

fn binomial(n: u64, k: u64) -> u64 {
    (0..k).fold(1, |acc, i| acc * (n - i) / (i + 1))
}

/// Every multiset of `n` pieces taken from `counts`.
fn sub_counters(counts: &Counter, n: usize, from: usize, current: &mut Counter, out: &mut Vec<Counter>) {
    let taken: usize = current.iter().map(|&c| c as usize).sum();
    if taken == n {
        out.push(*current);
        return;
    }
    if from >= 7 {
        return;
    }
    for c in 0..=counts[from].min((n - taken) as u8) {
        current[from] = c;
        sub_counters(counts, n, from + 1, current, out);
    }
    current[from] = 0;
}

/// `--key none`: the operations of each listed solution.
pub fn operations_csv(solutions: impl IntoIterator<Item = Solution>) -> String {
    let mut out = String::new();
    for s in solutions {
        out.push_str(&s.to_csv_line());
        out.push('\n');
    }
    out
}
