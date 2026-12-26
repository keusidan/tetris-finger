//! `percent --rough`: what it says for sure has to be right, and nothing may be missed.
//!
//! `fixtures/no_solution_orders.txt.gz` has the 62,834 orders (held piece and ten more from 7-piece bags,
//! 99,736,560 in all) without a 4-row perfect clear: every solution was looked for with all piece sets.

use std::collections::BTreeSet;
use std::io::Read;
use std::process::Command;
use tetris_finger::pattern::{CounterFilter, SeqDfa, Sequences, parse_patterns};
use tetris_finger::percent::Bits;
use tetris_finger::piece::Piece;
use tetris_finger::rough;

fn without_solution() -> BTreeSet<String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/no_solution_orders.txt.gz");
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap()).read_to_string(&mut text).unwrap();
    text.lines().map(str::to_owned).collect()
}

/// Orders in all, orders without a solution found, orders said to have none.
fn sorted(patterns: &[&str], limit: usize) -> (u64, BTreeSet<String>, BTreeSet<String>) {
    let sequences = Sequences::new(parse_patterns(patterns.iter().copied()).unwrap(), limit);
    let dfa = SeqDfa::new(&sequences);
    let sorted = rough::sort(&dfa, &CounterFilter::new(sequences.maximal_counters())).unwrap();
    let names = |bits: &Bits| {
        let mut out = BTreeSet::new();
        dfa.for_each_sequence(bits, |s| {
            out.insert(s.iter().map(|&p| Piece::from_index(p as usize).name()).collect::<String>());
        });
        out
    };
    (dfa.count[0], names(&sorted.not_found), names(&sorted.none))
}

#[test]
fn nothing_is_missed_in_part_of_the_orders() {
    let known = without_solution();
    let (total, not_found, none) = sorted(&["S,*p4,*p6"], 11);
    let here: BTreeSet<String> = known.iter().filter(|s| s.starts_with('S')).cloned().collect();
    assert_eq!(total, 840 * 5040);
    // The pattern is one of the ways to cut the orders into bags.
    let fits = |s: &str| [&s[1..5], &s[5..]].iter().all(|bag| bag.chars().collect::<BTreeSet<_>>().len() == bag.len());
    let here: BTreeSet<String> = here.into_iter().filter(|s| fits(s)).collect();
    assert!(here.len() > 1000, "{}", here.len());
    assert!(here.is_subset(&not_found));
    assert!(none.is_subset(&here));
    assert!((not_found.len() as u64) < total / 20);
}

/// Every order that can come up, about 10 seconds in release builds.
#[test]
#[ignore]
fn nothing_is_missed_in_any_order() {
    let known = without_solution();
    let (total, not_found, none) = sorted(&["*,*p7,*p3", "*,*,*p7,*p2", "*,*p2,*p7,*", "*,*p3,*p7", "*,*p4,*p6", "*,*p5,*p5", "*,*p6,*p4"], 11);
    assert_eq!((total, known.len()), (99_736_560, 62_834));
    assert!(known.is_subset(&not_found));
    assert!(none.is_subset(&known));
    assert_eq!(none.len(), 59_208);
    assert!((not_found.len() as u64) < total / 100, "{}", not_found.len());
}

/// The first perfect clear always exists, so none of its orders may be refused.
#[test]
fn first_perfect_clear() {
    let (total, not_found, none) = sorted(&["*p7,*p3"], 10);
    assert_eq!(total, 1_058_400);
    assert!(none.is_empty(), "{:?}", none.iter().next());
    assert!((not_found.len() as u64) < total / 20, "{}", not_found.len());
}

#[test]
fn command() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_tetris-finger")).args(["percent", "--rough", "-t", "v115@vhAAgH", "-c", "4", "-lp"]).arg(if cfg!(windows) { "NUL" } else { "/dev/null" }).args(args).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let (ok, text) = run(&["-p", "[SZ]p2,OJLSOZJIS"]);
    assert!(ok, "{text}");
    assert!(text.contains("Orders = 2\n"), "{text}");
    // One of the 26 orders whose mirror image has a solution.
    let (ok, text) = run(&["-p", "ZZOJLSOZJIS"]);
    assert!(ok && text.contains("solution       = 0 "), "{text}");
    assert!(!run(&["-p", "*p7,*p3", "-n", "5"]).0);
    assert!(!run(&["-p", "*p7,*p3", "-H", "avoid"]).0);
    assert!(!run(&["-p", "TTTTTTTTTTT"]).0);
}
