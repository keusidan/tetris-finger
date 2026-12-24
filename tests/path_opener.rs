//! `path '*p7*p7*p7' --tst --tsd` from the command line.

use std::path::PathBuf;
use std::process::{Command, Output};

use tetris_finger::boards::{BoardFile, Group};
use tetris_finger::opener::table::Table;
use tetris_finger::opener::{AFTER, table};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tetris-finger")).args(args).output().unwrap()
}

fn error(args: &[&str]) -> String {
    let out = run(args);
    assert!(!out.status.success(), "{args:?} should fail");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("tf-path-opener-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn only_what_the_stored_boards_are_for() {
    assert!(error(&["path", "*p7*p7*p7", "--tst"]).contains("only work together"));
    assert!(error(&["path", "*p7*p7", "--tst", "--tsd"]).contains("*p7*p7*p7"));
    assert!(error(&["path", "*p7*p7*p7", "--tst", "--tsd", "-c", "10"]).contains("8 rows"));
    assert!(error(&["path", "*p7*p7*p7", "--tst", "--tsd", "-K", "srs+"]).contains("SRS"));
    assert!(error(&["path", "*p7*p7*p7", "--tst", "--tsd", "-n", "0"]).contains("--count"));
    assert!(error(&["path", "*p7", "-n", "3"]).contains("--count"));
}

#[test]
fn pattern_without_an_option_name() {
    let folder = Folder::new("bare");
    let args = |out: &str| ["-t", "v115@9gi0whDeR4Rpg0whCeR4wwRpglwhBeBtxwilwhCeBt?wwJeAgH", "-c", "4", "-f", "csv", "-o", out].map(str::to_owned);
    let csv = |pattern: &[&str], out: String| {
        let rest = args(&out);
        let all: Vec<&str> = ["path"].iter().chain(pattern).copied().chain(rest.iter().map(String::as_str)).collect();
        let done = run(&all);
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        std::fs::read_to_string(out + "_unique.csv").unwrap()
    };
    let bare = csv(&["*p4"], folder.file("a"));
    assert!(bare.lines().count() > 2);
    assert_eq!(bare, csv(&["-p", "*p4"], folder.file("b")));
}

/// The whole way with the best boards only. The rate of the first form is the one counted order by
/// order with other code.
#[test]
fn first_of_the_forms() {
    let least = 3300;
    let all = Table::stored().unwrap();
    let groups = table::groups()
        .map(|(held, name)| {
            let entries = all.iter().filter(|(_, h, rates)| *h == held && rates.double >= least).map(|(board, _, rates)| (board, vec![rates.double, rates.any])).collect();
            Group::new(&name, AFTER, 2, entries)
        })
        .collect();
    let folder = Folder::new("forms");
    let (boards, out) = (folder.file("best.tfb"), folder.file("out"));
    let file: BoardFile = table::file(groups, least);
    std::fs::write(&boards, file.to_bytes().unwrap()).unwrap();
    let done = run(&["path", "*p7*p7*p7", "--tst", "--tsd", "-n", "1", "-lu", &boards, "-f", "csv", "-o", &out]);
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let text = std::fs::read_to_string(out + ".csv").unwrap();
    let form: Vec<&str> = text.lines().nth(1).unwrap().split(',').collect();
    assert_eq!(form[..2], ["form", "1"]);
    assert_eq!(form[4], "67.80", "{text}");
    assert_eq!(form[5], "98.99", "{text}");
    assert_eq!(form[6..9], ["66.67", "66.67", "100.00"], "{text}");
}
