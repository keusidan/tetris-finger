//! `path -f csv`: solution-finder's four CSV layouts (`--key none|solution|pattern|use`).

use rustc_hash::FxHashMap;
use tetris_finger::colorfield::{ColorField, EMPTY, FUMEN_HEIGHT, piece_color};
use tetris_finger::field::{FieldDef, WIDTH};
use tetris_finger::fumen;
use tetris_finger::path::{self, PathResult, Solution};
use tetris_finger::pattern::{Pattern, Sequences};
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

fn names(seq: &[u8]) -> String {
    seq.iter().map(|&p| Piece::from_index(p as usize).name()).collect()
}

fn join(seqs: impl IntoIterator<Item = String>) -> String {
    seqs.into_iter().collect::<Vec<_>>().join(";")
}

/// Piece names of the solution in piece order (`getUsingBlockName`).
fn using_pieces(solution: &Solution) -> String {
    let mut pieces: Vec<usize> = solution.operations.iter().map(|o| o.piece.index()).collect();
    pieces.sort_unstable();
    pieces.iter().map(|&p| Piece::from_index(p).name()).collect()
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

/// `--key solution`: one row per solution.
pub fn solution_csv(base: &ColorField, field: &FieldDef, result: &PathResult, split: bool) -> String {
    let mut order: Vec<usize> = (0..result.solutions.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(result.csv[i].specified.len()));
    let mut out = String::from("テト譜,使用ミノ,対応ツモ数 (対地形&パターン),対応ツモ数 (対地形),対応ツモ数 (対パターン),ツモ (対地形&パターン),ツモ (対地形),ツモ (対パターン)\n");
    for i in order {
        let (solution, info) = (&result.solutions[i], &result.csv[i]);
        let list = |seqs: &[Vec<u8>]| join(seqs.iter().map(|s| names(s)));
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{}\n",
            fumen::url(&fumen_of(base, field, solution, split)),
            using_pieces(solution),
            info.valid_solution.len(),
            info.solution.len(),
            info.pattern.len(),
            list(&info.valid_solution),
            list(&info.solution),
            list(&info.pattern),
        ));
    }
    out
}

fn counter(seq: impl IntoIterator<Item = usize>) -> [u8; 7] {
    let mut c = [0u8; 7];
    for p in seq {
        c[p] += 1;
    }
    c
}

fn counter_name(c: &[u8; 7]) -> String {
    (0..7).flat_map(|p| std::iter::repeat_n(Piece::from_index(p).name(), c[p] as usize)).collect()
}

fn solution_counter(solution: &Solution) -> [u8; 7] {
    counter(solution.operations.iter().map(|o| o.piece.index()))
}

/// Fumens of the solutions (indexes) with the most sequences first.
fn fumens_of(base: &ColorField, field: &FieldDef, result: &PathResult, mut valid: Vec<usize>, split: bool) -> String {
    valid.sort_by_key(|&i| std::cmp::Reverse(result.csv[i].pattern.len()));
    join(valid.iter().map(|&i| fumen_of(base, field, &result.solutions[i], split)))
}

/// `--key pattern`: one row per sequence; returns the text and (buildable, all) sequence counts.
pub fn pattern_csv(base: &ColorField, field: &FieldDef, result: &PathResult, patterns: &[Pattern], use_hold: bool, split: bool) -> (String, usize, usize) {
    let need = result.stats.need_pieces;
    let depth = if use_hold { need + 1 } else { need };
    // solution-finder lists the sequences of each pattern line separately, so a sequence that
    // several lines produce is written once per line.
    let mut sequences: Vec<Vec<u8>> = patterns
        .iter()
        .flat_map(|p| Sequences::new(vec![p.clone()], depth).distinct_sequences())
        .map(|s| s.iter().map(|p| p.index() as u8).collect())
        .collect();
    sequences.sort();
    let mut by_sequence: FxHashMap<&[u8], Vec<usize>> = FxHashMap::default();
    for (i, info) in result.csv.iter().enumerate() {
        for seq in &info.pattern {
            by_sequence.entry(seq).or_default().push(i);
        }
    }
    let mut out = String::from("ツモ,対応地形数,使用ミノ,未使用ミノ,テト譜\n");
    let mut success = 0;
    for seq in &sequences {
        let valid = by_sequence.get(seq.as_slice()).cloned().unwrap_or_default();
        success += usize::from(!valid.is_empty());
        let mut uses: Vec<[u8; 7]> = valid.iter().map(|&i| solution_counter(&result.solutions[i])).collect();
        uses.sort();
        uses.dedup();
        let order = counter(seq.iter().map(|&p| p as usize));
        let mut rest: Vec<[u8; 7]> = uses.iter().map(|u| std::array::from_fn(|p| order[p].saturating_sub(u[p]))).collect();
        rest.sort();
        rest.dedup();
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            names(seq),
            valid.len(),
            join(uses.iter().map(counter_name)),
            join(rest.iter().map(counter_name)),
            fumens_of(base, field, result, valid, split),
        ));
    }
    (out, success, sequences.len())
}

fn binomial(n: u64, k: u64) -> u64 {
    (0..k).fold(1, |acc, i| acc * (n - i) / (i + 1))
}

/// Every multiset of `n` pieces taken from `counts`.
fn sub_counters(counts: &[u8; 7], n: usize, from: usize, current: &mut [u8; 7], out: &mut Vec<[u8; 7]>) {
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

/// `--key use`: one row per combination of pieces; returns the text and the number of combinations.
pub fn use_csv(base: &ColorField, field: &FieldDef, result: &PathResult, patterns: &[Pattern], split: bool) -> (String, usize) {
    let need = result.stats.need_pieces;
    // Piece sets of each pattern line; when the lines are longer than the field takes, every way of
    // choosing `need` pieces by position (so a set can appear several times, as in solution-finder).
    let longest = patterns.iter().map(Pattern::len).max().unwrap_or(0);
    let mut combos: Vec<[u8; 7]> = Vec::new();
    for pattern in patterns {
        let mut sets: Vec<[u8; 7]> = Sequences::new(vec![pattern.clone()], usize::MAX).distinct_sequences().iter().map(|s| counter(s.iter().map(|p| p.index()))).collect();
        sets.sort();
        sets.dedup();
        for all in sets {
            if longest <= need {
                combos.push(all);
                continue;
            }
            let mut subs = Vec::new();
            sub_counters(&all, need, 0, &mut [0; 7], &mut subs);
            for sub in subs {
                let ways: u64 = (0..7).map(|p| binomial(all[p] as u64, sub[p] as u64)).product();
                combos.extend(std::iter::repeat_n(sub, ways as usize));
            }
        }
    }
    combos.sort();
    let mut by_counter: FxHashMap<[u8; 7], Vec<usize>> = FxHashMap::default();
    for (i, s) in result.solutions.iter().enumerate() {
        by_counter.entry(solution_counter(s)).or_default().push(i);
    }
    let mut out = String::from("使用ミノ,対応地形数,対応ツモ数 (対パターン),テト譜,ツモ (対パターン)\n");
    for c in &combos {
        let valid = by_counter.get(c).cloned().unwrap_or_default();
        let mut seqs: Vec<&Vec<u8>> = valid.iter().flat_map(|&i| &result.csv[i].pattern).collect();
        seqs.sort();
        seqs.dedup();
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            counter_name(c),
            valid.len(),
            seqs.len(),
            fumens_of(base, field, result, valid.clone(), split),
            join(seqs.iter().map(|s| names(s))),
        ));
    }
    (out, combos.len())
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
