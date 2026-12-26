//! `percent` against known perfect clear rates, without running solution-finder.
//!
//! The template cases are rates published from solution-finder 0.502 runs
//! (`percent -fc 1 -td 1`, 4 lines, hold, soft drop, SRS): the overall rate and the
//! rate per first piece. The first perfect clear from an empty field with hold is
//! 100% for every sequence of the first bag plus three pieces of the second.
//! These rates know the whole order in advance (`--next all`); one more test has the default of five.

use std::collections::BTreeMap;
use std::fs;
use std::process::Command;

struct Rates {
    total: String,
    by_first: BTreeMap<char, String>,
}

/// Run `percent` with the given extra arguments and read the rates from its log.
fn percent(name: &str, args: &[&str]) -> (Rates, String) {
    let tmp = std::env::temp_dir().join(format!("tf-percent-known-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let log = tmp.join("log.txt");
    let out = Command::new(env!("CARGO_BIN_EXE_tetris-finger"))
        .arg("percent")
        .args(args)
        .args(["-fc", "1", "-td", "1", "-lp"])
        .arg(&log)
        .output()
        .unwrap();
    assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
    let text = fs::read_to_string(&log).unwrap();
    let _ = fs::remove_dir_all(&tmp);

    let success = text.lines().find_map(|l| l.strip_prefix("success = ")).unwrap_or_else(|| panic!("{name}: no success line"));
    let mut by_first = BTreeMap::new();
    let mut total = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("* -> ") {
            total = rest.trim().to_owned();
        } else if let Some(rest) = line.strip_prefix("∟ ") {
            let (piece, rate) = rest.split_once(" -> ").unwrap();
            by_first.insert(piece.chars().next().unwrap(), rate.trim().to_owned());
        }
    }
    (Rates { total, by_first }, success.to_owned())
}

/// (name, fumen, pattern, overall, [T, I, L, J, S, Z, O] per first piece)
const TEMPLATES: &[(&str, &str, &str, &str, [&str; 7])] = &[
    (
        "template_3_empty_p4",
        "v115@9gi0whDeR4Rpg0whCeR4wwRpglwhBeBtxwilwhCeBt?wwJeAgH",
        "*p4",
        "61.19",
        ["85.83", "73.33", "43.33", "67.50", "52.50", "58.33", "47.50"],
    ),
    (
        "template_3_empty_hold_p3",
        "v115@9gi0whDeR4Rpg0whCeR4wwRpglwhBeBtxwilwhCeBt?wwJeAgH",
        "*,*p3",
        "52.24",
        ["72.38", "62.38", "39.05", "65.71", "43.33", "40.00", "42.86"],
    ),
    (
        "template_4_empty_p5",
        "v115@9gi0EeR4Rpg0DeR4wwRpglCeBtxwilDeBtwwJeAgH",
        "*p5",
        "66.35",
        ["78.33", "84.17", "64.72", "56.67", "74.44", "56.11", "50.00"],
    ),
    (
        "template_4_empty_hold_p4",
        "v115@9gi0EeR4Rpg0DeR4wwRpglCeBtxwilDeBtwwJeAgH",
        "*,*p4",
        "64.78",
        ["84.52", "84.64", "70.12", "66.19", "67.26", "35.71", "45.00"],
    ),
    (
        "square_4_empty_p5",
        "v115@9gili0DeglAtRpQ4g0DeBtRpR4DeAtzhQ4NeAgH",
        "*p5",
        "70.48",
        ["83.33", "68.89", "81.39", "81.39", "61.11", "61.11", "56.11"],
    ),
    (
        "square_4_empty_hold_p4",
        "v115@9gili0DeglAtRpQ4g0DeBtRpR4DeAtzhQ4NeAgH",
        "*,*p4",
        "64.83",
        ["88.57", "53.33", "89.05", "89.05", "43.45", "43.45", "46.90"],
    ),
    (
        "square_5_empty_p6",
        "v115@9gQ4BthlEeR4BtglEeg0Q4BtglEei0BtOeAgH",
        "*p6",
        "89.52",
        ["90.83", "93.06", "93.19", "93.19", "86.25", "86.25", "83.89"],
    ),
    (
        "square_5_empty_hold_p5",
        "v115@9gQ4BthlEeR4BtglEeg0Q4BtglEei0BtOeAgH",
        "*,*p5",
        "81.12",
        ["95.87", "77.78", "94.17", "94.17", "67.50", "67.50", "70.87"],
    ),
    (
        "third_row_4_empty_p5",
        "v115@9gzhR4DeglRpR4EeglRpwwBtDehlywBtMeAgWGAa9K?WCpOBAA",
        "*p5",
        "76.51",
        ["98.33", "85.00", "67.78", "69.17", "67.50", "78.61", "69.17"],
    ),
    (
        "third_row_4_empty_hold_p4",
        "v115@9gzhR4DeglRpR4EeglRpwwBtDehlywBtMeAgWGAa9K?WCpOBAA",
        "*,*p4",
        "70.37",
        ["92.62", "82.38", "68.81", "66.79", "53.57", "70.12", "58.33"],
    ),
    (
        "third_row_5_empty_p6",
        "v115@9gh0ywEeg0RpwwFeg0RpBtEezhBtNeAgWFAan3LC0A?AAA",
        "*p6",
        "90.95",
        ["100.00", "95.28", "87.08", "85.14", "88.06", "91.25", "89.86"],
    ),
    (
        "third_row_5_empty_hold_p5",
        "v115@9gh0ywEeg0RpwwFeg0RpBtEezhBtNeAgWFAan3LC0A?AAA",
        "*,*p5",
        "87.15",
        ["97.70", "91.79", "90.44", "89.56", "74.09", "84.13", "82.34"],
    ),
    (
        "sj_5_empty_p6",
        "v115@9gh0AtDej0BtEeQ4h0AtglEeR4ilFeQ4JeAgH",
        "*p6",
        "76.03",
        ["83.61", "84.86", "80.97", "62.08", "66.53", "82.50", "71.67"],
    ),
    (
        "sj_5_empty_hold_p5",
        "v115@9gh0AtDej0BtEeQ4h0AtglEeR4ilFeQ4JeAgH",
        "*,*p5",
        "72.04",
        ["92.30", "84.29", "88.57", "71.03", "44.76", "69.29", "54.01"],
    ),
];

#[test]
fn template_rates_match_known_values() {
    let mut failures = Vec::new();
    for &(name, fumen, pattern, total, by_first) in TEMPLATES {
        let (rates, success) = percent(name, &["-t", fumen, "-p", pattern, "--next", "all"]);
        let expected: BTreeMap<char, String> =
            "TILJSZO".chars().zip(by_first).map(|(p, r)| (p, format!("{r} %"))).collect();
        if rates.total != format!("{total} %") || !success.starts_with(&format!("{total}%")) || rates.by_first != expected {
            failures.push(format!(
                "{name}: expected {total} % {expected:?}, got {} ({success}) {:?}",
                rates.total, rates.by_first
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// About a minute in release builds: `cargo test --release --test percent_known -- --ignored`.
#[test]
#[ignore]
fn first_perfect_clear_with_hold_is_always_possible() {
    let (rates, success) = percent("first_pc", &["-t", "v115@vhAAgH", "-c", "4", "-p", "*p7,*p3", "--next", "all"]);
    assert_eq!(success, "100.00% (1058400/1058400)");
    assert_eq!(rates.total, "100.00 %");
}

/// Without hold some sequences fail (the count is this tool's own result, kept as a regression value).
#[test]
#[ignore]
fn first_perfect_clear_without_hold() {
    let (_, success) = percent("first_pc_no_hold", &["-t", "v115@vhAAgH", "-c", "4", "-p", "*p7,*p3", "-H", "avoid", "--next", "all"]);
    assert_eq!(success, "97.27% (1029547/1058400)");
}

/// With five next pieces the last three pieces are not seen at the first decisions.
#[test]
#[ignore]
fn first_perfect_clear_with_five_next_pieces() {
    let (rates, success) = percent("first_pc_next_5", &["-t", "v115@vhAAgH", "-c", "4", "-p", "*p7,*p3"]);
    assert_eq!(success, "97.31% (1029939/1058400)");
    assert_eq!(rates.total, "97.31 %");
}

/// Up to six pieces are all in view at the start, so nothing changes for them.
#[test]
fn five_next_pieces_see_all_of_six() {
    for &(name, fumen, pattern, total, _) in TEMPLATES {
        let (rates, _) = percent(&format!("{name}_next"), &["-t", fumen, "-p", pattern]);
        assert_eq!(rates.total, format!("{total} %"), "{name}");
    }
}
