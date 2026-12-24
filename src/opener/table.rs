//! The boards of [`super::levels`] with their exact rates, as stored in the program.

use std::time::Instant;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::boards::{BoardFile, Group};
use crate::field::Grid;
use crate::kicks::RotationSystem;
use crate::piece::Piece;
use crate::reach::{DropType, Movement};

use super::cover::{self, Target};
use super::levels::{self, Cuts};
use super::rates::{Rates, Rater};
use super::{AFTER, ORDERS, mirrored_grid};

/// Made by `lut openers`.
const STORED: &[u8] = include_bytes!("boards.tfb");
/// Least orders with a double and perfect clear of the stored boards: 48 %.
pub const LEAST: u32 = 2420;
/// The cuts of the stored boards. With a held piece there are more states of more bytes each, so
/// `five` is higher there.
pub fn cuts(held: Option<Piece>) -> Cuts {
    match held {
        None => Cuts { four: 0., five: 0.24, six: 1., result: 0.38 },
        Some(_) => Cuts { four: 0., five: 0.35, six: 0.35, result: 0.28 },
    }
}

pub struct Table {
    /// Every board listed has a double and perfect clear for at least so many orders (of 5040).
    pub least: u32,
    /// By held piece, the last without one.
    boards: Vec<FxHashMap<Grid, Rates>>,
}

/// Names of the groups: the held piece, `-` for none.
pub fn groups() -> impl Iterator<Item = (Option<Piece>, String)> {
    Piece::ALL.into_iter().map(|p| (Some(p), p.name().to_string())).chain([(None, "-".to_owned())])
}

impl Table {
    pub fn stored() -> Result<Table, String> {
        Table::from_file(&BoardFile::from_bytes(STORED)?)
    }

    fn least_of(file: &BoardFile) -> Result<u32, String> {
        file.get_info("least").and_then(|v| v.parse().ok()).ok_or_else(|| "The board file does not tell its least rate".into())
    }

    pub fn from_file(file: &BoardFile) -> Result<Table, String> {
        let least = Table::least_of(file)?;
        if file.height != AFTER || file.columns != ["double", "any"] {
            return Err("The board file is not one of openers (5 rows; double, any)".into());
        }
        let boards = groups()
            .map(|(_, name)| {
                let group = file.group(&name).ok_or_else(|| format!("The board file has no group {name}"))?;
                let rates = group.values[0].iter().zip(&group.values[1]).map(|(&double, &any)| Rates { double, any });
                Ok(group.boards.iter().copied().zip(rates).collect())
            })
            .collect::<Result<_, String>>()?;
        Ok(Table { least, boards })
    }

    pub fn get(&self, board: Grid, held: Option<Piece>) -> Option<Rates> {
        self.boards[held.map_or(7, Piece::index)].get(&board).copied()
    }

    pub fn len(&self) -> usize {
        self.boards.iter().map(FxHashMap::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = (Grid, Option<Piece>, Rates)> + '_ {
        self.boards.iter().zip(groups()).flat_map(|(boards, (held, _))| boards.iter().map(move |(&board, &rates)| (board, held, rates)))
    }
}

/// Works out one group: the boards with a rate of at least `least` orders that two bags with a
/// triple can leave at all. Most boards cannot be built, so that is looked at before the rates.
pub fn build_group(held: Option<Piece>, cuts: &Cuts, least: u32, log: &dyn Fn(String)) -> Result<Group, String> {
    let system = RotationSystem::srs();
    let boards = levels::boards(&system, held, cuts, log);
    let movement = Movement::new(system, DropType::Softdrop)?;
    let start = Instant::now();
    let boards = buildable(&movement, held, boards.into_iter().map(|b| b.0).collect());
    log(format!("{} of them can be built, {:.1} s", boards.len(), start.elapsed().as_secs_f64()));
    let start = Instant::now();
    let kept = rated(&movement, held, &boards, least)?;
    log(format!("exact rates: {} of {} boards kept, {:.1} s", kept.len(), boards.len(), start.elapsed().as_secs_f64()));
    let name = groups().find(|g| g.0 == held).expect("every piece has a group").1;
    Ok(Group::new(&name, AFTER, 2, kept))
}

/// The boards for which some set of pieces and some order of two bags may work.
fn buildable(movement: &Movement, held: Option<Piece>, boards: Vec<Grid>) -> Vec<Grid> {
    // the search has the nose of the T on one side only
    let both = |&board: &Grid| [(board, held), (mirrored_grid(board, AFTER), held.map(Piece::mirrored))];
    let mut keys: Vec<(Grid, Option<Piece>)> = boards.iter().flat_map(both).collect();
    keys.sort_unstable();
    keys.dedup();
    let targets: Vec<Target> = keys.into_iter().map(|(board, held)| Target { board, held, rate: ORDERS }).collect();
    let found: FxHashSet<(Grid, Option<Piece>)> = targets.iter().zip(cover::any(movement, &targets)).filter(|t| t.1).map(|(t, _)| (t.board, t.held)).collect();
    boards.into_iter().filter(|board| both(board).iter().any(|key| found.contains(key))).collect()
}

/// Puts groups of several files together.
pub fn merge(files: Vec<BoardFile>) -> Result<BoardFile, String> {
    let mut files = files.into_iter();
    let mut all = files.next().ok_or("No board files to merge")?;
    for file in files {
        if (&file.info, file.height, &file.columns) != (&all.info, all.height, &all.columns) {
            return Err("The board files are not of the same kind".into());
        }
        if let Some(group) = file.groups.iter().find(|g| all.group(&g.name).is_some()) {
            return Err(format!("Group {} is in more than one file", group.name));
        }
        all.groups.extend(file.groups);
    }
    all.groups.sort_by_key(|g| groups().position(|(_, name)| name == g.name));
    Ok(all)
}

/// Adds the mirror images that are missing though their rates are high enough: the lower bounds of
/// the two differ where the kicks of the I piece matter. For the groups in the file only.
pub fn with_mirror_images(mut file: BoardFile) -> Result<BoardFile, String> {
    let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop)?;
    let least = Table::least_of(&file)?;
    for (held, name) in groups() {
        let mirror = groups().find(|g| g.0 == held.map(Piece::mirrored)).expect("every piece has a group").1;
        let (Some(from), Some(at)) = (file.group(&mirror), file.groups.iter().position(|g| g.name == name)) else { continue };
        let known: FxHashSet<Grid> = file.groups[at].boards.iter().copied().collect();
        let missing: Vec<Grid> = from.boards.iter().map(|&b| mirrored_grid(b, AFTER)).filter(|b| !known.contains(b)).collect();
        let more = rated(&movement, held, &missing, least)?;
        let group = &file.groups[at];
        let entries = group.boards.iter().enumerate().map(|(i, &b)| (b, group.values.iter().map(|v| v[i]).collect())).chain(more).collect();
        file.groups[at] = Group::new(&name, AFTER, 2, entries);
    }
    Ok(file)
}

/// The exact rates of the boards that reach `least`.
fn rated(movement: &Movement, held: Option<Piece>, boards: &[Grid], least: u32) -> Result<Vec<(Grid, Vec<u32>)>, String> {
    let rater = Rater::new(held, AFTER)?;
    let rated: Vec<(Grid, Rates)> = boards.par_iter().with_max_len(16).map(|&board| Ok((board, rater.rates(movement, board)?))).collect::<Result<_, String>>()?;
    Ok(rated.into_iter().filter(|(_, r)| r.double >= least).map(|(b, r)| (b, vec![r.double, r.any])).collect())
}

/// The file for these groups (all eight are needed to read it as a [`Table`]).
pub fn file(groups: Vec<Group>, least: u32) -> BoardFile {
    let info = [
        ("content", "boards that a T-spin triple at the end of bag 2 can leave, before a T-spin double and a perfect clear with one bag"),
        ("groups", "piece held when the bag begins (- for none)"),
        ("kicks", "srs"),
        ("drop", "softdrop"),
        ("orders", &ORDERS.to_string()),
        ("least", &least.to_string()),
    ];
    BoardFile { info: info.map(|(k, v)| (k.to_owned(), v.to_owned())).into(), height: AFTER, columns: vec!["double".into(), "any".into()], groups }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opener::samples::srs;

    #[test]
    fn stored_rates_are_exact() {
        let table = Table::stored().unwrap();
        assert_eq!(table.least, LEAST);
        let mut entries: Vec<_> = table.iter().collect();
        assert!(entries.iter().all(|e| e.2.double >= LEAST && e.2.any >= e.2.double));
        entries.sort_unstable_by_key(|e| (e.1, e.0));
        let movement = srs();
        for (board, held, rates) in entries.iter().step_by(entries.len() / 40 + 1) {
            assert_eq!(Rater::new(*held, AFTER).unwrap().rates(&movement, *board).unwrap(), *rates);
        }
    }

    /// One board is taken out of a group; its mirror image brings it back.
    #[test]
    fn mirror_images_come_back() {
        let stored = BoardFile::from_bytes(STORED).unwrap();
        let group = stored.group("O").unwrap();
        let known = |b: Grid| group.boards.contains(&b);
        let pairs: Vec<usize> = (0..group.boards.len()).filter(|&i| known(mirrored_grid(group.boards[i], AFTER)) && group.boards[i] != mirrored_grid(group.boards[i], AFTER)).take(1).collect();
        let entry = |i: usize| (group.boards[i], vec![group.values[0][i], group.values[1][i]]);
        let all: Vec<_> = (0..group.boards.len()).map(entry).collect();
        let less: Vec<_> = all.iter().filter(|e| e.0 != group.boards[pairs[0]]).cloned().collect();
        assert_eq!(less.len() + 1, all.len());
        let back = with_mirror_images(file(vec![Group::new("O", AFTER, 2, less)], LEAST)).unwrap();
        assert_eq!(back.group("O").unwrap(), group);
    }

    #[test]
    fn groups_come_together() {
        let part = |name: &str| file(vec![Group::new(name, AFTER, 2, vec![(1, vec![3000, 4000])])], LEAST);
        let whole = merge(vec![part("-"), part("T")]).unwrap();
        assert_eq!(whole.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["T", "-"]);
        assert!(merge(vec![part("O"), part("O")]).is_err());
        assert!(Table::from_file(&whole).is_err(), "six groups are missing");
    }
}
