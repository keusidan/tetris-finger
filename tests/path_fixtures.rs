//! End-to-end: `path` results must equal solution-finder's output on recorded inputs.
//!
//! Each fixture directory holds `field.txt`, `patterns.txt`, `options.txt`
//! (`hold=`, `drop=`) and `sfinder_unique.csv` produced by solution-finder 1.43.
//! Outputs are compared as sets of solutions, where a solution is the set of
//! pieces with their blocks in original (pre line clear) coordinates.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use tetris_finger::field::{FieldDef, WIDTH};
use tetris_finger::kicks::RotationSystem;
use tetris_finger::path::{PathRequest, run};
use tetris_finger::pattern::parse_patterns;
use tetris_finger::piece::{Piece, Placement, Rotation};
use tetris_finger::reach::{DropType, Movement};

type Solution = BTreeSet<(char, Vec<(i32, i32)>)>;

fn parse_op(op: &str) -> Placement {
    let parts: Vec<&str> = op.split(',').collect();
    let rotation = match parts[1] {
        "0" => Rotation::Spawn,
        "R" => Rotation::Right,
        "2" => Rotation::Reverse,
        "L" => Rotation::Left,
        other => panic!("bad rotation {other}"),
    };
    Placement {
        piece: Piece::from_char(parts[0].chars().next().unwrap()).unwrap(),
        rotation,
        x: parts[2].parse().unwrap(),
        y: parts[3].parse().unwrap(),
    }
}

/// Replay a build order, checking overlap and support, and return its blocks in original coordinates.
fn replay(field: &FieldDef, ops: &[Placement]) -> Solution {
    let h = field.height as i32;
    let mut filled: BTreeSet<(i32, i32)> = BTreeSet::new();
    for y in 0..h {
        for x in 0..WIDTH as i32 {
            if field.grid & tetris_finger::field::bit(x as usize, y as usize) != 0 {
                filled.insert((x, y));
            }
        }
    }
    let is_full = |filled: &BTreeSet<(i32, i32)>, y: i32| (0..WIDTH as i32).all(|x| filled.contains(&(x, y)));
    let mut rows: Vec<i32> = (0..h).filter(|&y| !is_full(&filled, y)).collect();
    let mut solution = Solution::new();
    for op in ops {
        let cells = op.cells();
        let mut original = Vec::new();
        let mut grounded = false;
        for &(x, y) in &cells {
            let (x, y) = (x as i32, y as i32);
            assert!((0..WIDTH as i32).contains(&x) && (0..rows.len() as i32).contains(&y), "out of field: {op}");
            let oy = rows[y as usize];
            assert!(!filled.contains(&(x, oy)), "overlap: {op}");
            grounded |= y == 0 || filled.contains(&(x, rows[y as usize - 1]));
            original.push((x, oy));
        }
        assert!(grounded, "floating piece: {op}");
        filled.extend(original.iter().copied());
        original.sort_unstable();
        solution.insert((op.piece.name(), original));
        rows.retain(|&y| !is_full(&filled, y));
    }
    assert_eq!(filled.len() as i32, h * WIDTH as i32, "not a perfect clear");
    solution
}

fn check_fixture(dir: &Path) {
    let field = FieldDef::parse_text(&fs::read_to_string(dir.join("field.txt")).unwrap(), None).unwrap();
    let patterns_text = fs::read_to_string(dir.join("patterns.txt")).unwrap();
    let patterns = parse_patterns(patterns_text.lines().flat_map(|l| l.split(';'))).unwrap();
    let options = fs::read_to_string(dir.join("options.txt")).unwrap();
    let option = |key: &str| {
        options
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("missing {key}"))
            .to_owned()
    };
    let movement = Movement::new(RotationSystem::srs(), DropType::parse(&option("drop")).unwrap()).unwrap();
    let request = PathRequest { field: &field, patterns, use_hold: option("hold") == "use", movement: &movement, lut: None };
    let result = run(&request).unwrap();

    let ours: BTreeSet<Solution> = result.solutions.iter().map(|s| replay(&field, &s.operations)).collect();
    assert_eq!(ours.len(), result.solutions.len(), "duplicate solutions in {}", dir.display());

    let expected: BTreeSet<Solution> = fs::read_to_string(dir.join("sfinder_unique.csv"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| replay(&field, &l.trim().split(';').map(parse_op).collect::<Vec<_>>()))
        .collect();

    assert_eq!(
        ours.difference(&expected).count() + expected.difference(&ours).count(),
        0,
        "{}: ours={} sfinder={}",
        dir.display(),
        ours.len(),
        expected.len()
    );
}

#[test]
fn matches_solution_finder_on_fixtures() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut dirs: Vec<_> = fs::read_dir(&root).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    assert!(dirs.len() >= 5);
    for dir in dirs {
        check_fixture(&dir);
    }
}
