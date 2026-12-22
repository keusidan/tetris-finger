//! Rotation systems (wall kick tables).
//!
//! The built-in SRS table is derived from the classic SRS offset tables in the
//! same coordinate convention as solution-finder, so `kick = offset[from] - offset[to]`.
//! Custom tables can be loaded from solution-finder's `.properties` kick files.

use crate::piece::{Piece, Rotation, shape};
use std::fmt;

pub const MAX_KICKS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Direction {
    Cw = 0,
    Ccw = 1,
    Flip = 2,
}

impl Direction {
    pub const ALL: [Direction; 3] = [Direction::Cw, Direction::Ccw, Direction::Flip];

    pub const fn apply(self, rotation: Rotation) -> Rotation {
        match self {
            Direction::Cw => rotation.cw(),
            Direction::Ccw => rotation.ccw(),
            Direction::Flip => rotation.flip(),
        }
    }
}

/// An ordered list of kick offsets tried for one rotation transition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KickList {
    len: u8,
    /// Bit `i` set: test `i` is a "privilege spin" (`@` in kick files); shown by `verify kicks`.
    privilege: u16,
    offsets: [(i8, i8); MAX_KICKS],
}

impl KickList {
    pub fn new(offsets: &[(i8, i8)]) -> Result<KickList, String> {
        if offsets.len() > MAX_KICKS {
            return Err(format!("too many kick tests ({} > {MAX_KICKS})", offsets.len()));
        }
        let mut list = KickList::default();
        list.offsets[..offsets.len()].copy_from_slice(offsets);
        list.len = offsets.len() as u8;
        Ok(list)
    }

    /// Mark the tests whose bit is set in `mask` as privilege spins.
    pub fn with_privilege(mut self, mask: u16) -> KickList {
        self.privilege = mask;
        self
    }

    pub fn is_privilege(&self, test: usize) -> bool {
        test < 16 && self.privilege & (1 << test) != 0
    }

    #[inline]
    pub fn as_slice(&self) -> &[(i8, i8)] {
        &self.offsets[..self.len as usize]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// TETR.IO's 180 kicks for J/L/S/T/Z by starting rotation (spawn, right, reverse, left), relative
/// to the pure rotation, +y up.
const JLSTZ_180: [[(i8, i8); 6]; 4] = [
    [(0, 0), (0, 1), (1, 1), (-1, 1), (1, 0), (-1, 0)],
    [(0, 0), (1, 0), (1, 2), (1, 1), (0, 2), (0, 1)],
    [(0, 0), (0, -1), (-1, -1), (1, -1), (-1, 0), (1, 0)],
    [(0, 0), (-1, 0), (-1, 2), (-1, 1), (0, 2), (0, 1)],
];

/// SRS+ I kicks by starting rotation, `[clockwise, counterclockwise]`, relative to the pure rotation.
const SRS_PLUS_I: [[&[(i8, i8)]; 2]; 4] = [
    [&[(0, 0), (1, 0), (-2, 0), (-2, -1), (1, 2)], &[(0, 0), (-1, 0), (2, 0), (2, -1), (-1, 2)]],
    [&[(0, 0), (-1, 0), (2, 0), (-1, 2), (2, -1)], &[(0, 0), (-1, 0), (2, 0), (-1, -2), (2, 1)]],
    [&[(0, 0), (2, 0), (-1, 0), (2, 1), (-1, -2)], &[(0, 0), (-2, 0), (1, 0), (-2, 1), (1, -2)]],
    [&[(0, 0), (1, 0), (-2, 0), (1, -2), (-2, 1)], &[(0, 0), (1, 0), (-2, 0), (1, 2), (-2, -1)]],
];

/// Jstris 180 kicks for every piece but O, by starting rotation, relative to the pure rotation;
/// the same table as the `jstris180.properties` kick file. Not yet checked in the game.
const JSTRIS_180: [[(i8, i8); 2]; 4] = [[(0, 0), (0, 1)], [(0, 0), (1, 0)], [(0, 0), (0, -1)], [(0, 0), (-1, 0)]];

/// SRS+ 180 kicks for I by starting rotation.
const I_PLUS_180: [[(i8, i8); 2]; 4] = [[(0, 0), (0, 1)], [(0, 0), (1, 0)], [(0, 0), (0, -1)], [(0, 0), (-1, 0)]];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RotationSystem {
    name: String,
    /// `[piece][from rotation][direction]`
    table: [[[KickList; 3]; 4]; 7],
}

impl fmt::Display for RotationSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name)
    }
}

impl RotationSystem {
    pub fn name(&self) -> &str {
        &self.name
    }

    #[inline]
    pub fn kicks(&self, piece: Piece, from: Rotation, direction: Direction) -> &[(i8, i8)] {
        self.table[piece.index()][from.index()][direction as usize].as_slice()
    }

    pub fn kick_list(&self, piece: Piece, from: Rotation, direction: Direction) -> &KickList {
        &self.table[piece.index()][from.index()][direction as usize]
    }

    pub fn supports_180(&self) -> bool {
        self.table.iter().flatten().any(|d| !d[Direction::Flip as usize].is_empty())
    }

    /// Largest absolute vertical kick; the reachability search needs headroom for it.
    pub fn max_abs_kick_y(&self) -> i8 {
        self.table
            .iter()
            .flatten()
            .flatten()
            .flat_map(|list| list.as_slice().iter().map(|&(_, y)| y.abs()))
            .max()
            .unwrap_or(0)
    }

    /// The rotation system seen in a mirror: pieces move with it on a field exactly as the mirror
    /// pieces move with `self` on the mirror image of the field.
    pub fn mirrored(&self) -> RotationSystem {
        let mut table = [[[KickList::default(); 3]; 4]; 7];
        for piece in Piece::ALL {
            for from in Rotation::ALL {
                for direction in Direction::ALL {
                    let to = direction.apply(from);
                    let image = match direction {
                        Direction::Cw => Direction::Ccw,
                        Direction::Ccw => Direction::Cw,
                        Direction::Flip => Direction::Flip,
                    };
                    let list = self.kick_list(piece.mirrored(), from.mirrored(), image);
                    // A shape and its mirror image may have their axes on different cells: the axis
                    // at x = 0, y = 0 is the image's at (ax, ay), and (x, y) after the turn comes
                    // from the image's (tx - x, y - ty).
                    let (s, si) = (shape(piece, from), shape(piece.mirrored(), from.mirrored()));
                    let (e, ei) = (shape(piece, to), shape(piece.mirrored(), to.mirrored()));
                    let (ax, ay) = (-s.max_x - si.min_x, s.min_y - si.min_y);
                    let (tx, ty) = (-ei.max_x - e.min_x, ei.min_y - e.min_y);
                    let mut out = *list;
                    for k in &mut out.offsets[..list.len as usize] {
                        *k = (tx - (ax + k.0), ay + k.1 + ty);
                    }
                    table[piece.index()][from.index()][direction as usize] = out;
                }
            }
        }
        RotationSystem { name: format!("{} (mirrored)", self.name), table }
    }

    /// Are the kicks of `piece` for turns in `directions` the same in `other`?
    pub fn same_kicks(&self, other: &RotationSystem, piece: Piece, directions: &[Direction]) -> bool {
        Rotation::ALL.iter().all(|&from| directions.iter().all(|&d| self.kick_list(piece, from, d) == other.kick_list(piece, from, d)))
    }

    /// Standard SRS (no 180 rotation).
    pub fn srs() -> RotationSystem {
        const I: [[(i8, i8); 5]; 4] = [
            [(0, 0), (-1, 0), (2, 0), (-1, 0), (2, 0)],
            [(-1, 0), (0, 0), (0, 0), (0, 1), (0, -2)],
            [(-1, 1), (1, 1), (-2, 1), (1, 0), (-2, 0)],
            [(0, 1), (0, 1), (0, 1), (0, -1), (0, 2)],
        ];
        const O: [[(i8, i8); 1]; 4] = [[(0, 0)], [(0, -1)], [(-1, -1)], [(-1, 0)]];
        const OTHER: [[(i8, i8); 5]; 4] = [
            [(0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
            [(0, 0), (1, 0), (1, -1), (0, 2), (1, 2)],
            [(0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
            [(0, 0), (-1, 0), (-1, -1), (0, 2), (-1, 2)],
        ];

        fn derive(piece: Piece, offsets: &[&[(i8, i8)]; 4], from: Rotation, to: Rotation) -> KickList {
            let a = offsets[from.index()];
            let b = offsets[to.index()];
            let kicks: Vec<(i8, i8)> = a.iter().zip(b).map(|(&(ax, ay), &(bx, by))| (ax - bx, ay - by)).collect();
            let list = KickList::new(&kicks).expect("SRS kick lists are short");
            // As in solution-finder, the last test of a T rotation into a vertical orientation
            // (the TST kick) counts as a regular T-spin.
            if piece == Piece::T && matches!(to, Rotation::Right | Rotation::Left) { list.with_privilege(1 << 4) } else { list }
        }

        let mut table = [[[KickList::default(); 3]; 4]; 7];
        for piece in Piece::ALL {
            let offsets: [&[(i8, i8)]; 4] = match piece {
                Piece::I => [&I[0], &I[1], &I[2], &I[3]],
                Piece::O => [&O[0], &O[1], &O[2], &O[3]],
                _ => [&OTHER[0], &OTHER[1], &OTHER[2], &OTHER[3]],
            };
            for from in Rotation::ALL {
                for direction in [Direction::Cw, Direction::Ccw] {
                    table[piece.index()][from.index()][direction as usize] =
                        derive(piece, &offsets, from, direction.apply(from));
                }
            }
        }
        RotationSystem { name: "srs".to_owned(), table }
    }

    /// TETR.IO's SRS: standard SRS, plus 180 kicks for J/L/S/T/Z. I and O turn 180 without kicks.
    pub fn tetrio_srs() -> RotationSystem {
        let mut system = RotationSystem::srs();
        system.name = "tetrio-srs".to_owned();
        system.set_flip_kicks(&JLSTZ_180, &[[(0, 0)]; 4]);
        system
    }

    /// TETR.IO's SRS+: TETR.IO's SRS with left-right symmetric I kicks and 180 kicks for I.
    pub fn srs_plus() -> RotationSystem {
        let mut system = RotationSystem::srs();
        system.name = "srs+".to_owned();
        for from in Rotation::ALL {
            for direction in [Direction::Cw, Direction::Ccw] {
                let to = direction.apply(from);
                let true_kicks = SRS_PLUS_I[from.index()][if direction == Direction::Cw { 0 } else { 1 }];
                system.table[Piece::I.index()][from.index()][direction as usize] =
                    system.shifted(Piece::I, from, to, true_kicks);
            }
        }
        system.set_flip_kicks(&JLSTZ_180, &I_PLUS_180);
        system
    }

    /// Jstris: standard SRS, plus one 180 kick (a one-cell shift) for every piece but O.
    pub fn jstris180() -> RotationSystem {
        let mut system = RotationSystem::srs();
        system.name = "jstris180".to_owned();
        system.set_flip_kicks(&JSTRIS_180, &JSTRIS_180);
        system
    }

    /// Kicks given relative to the pure rotation (as games list them), in this table's coordinates.
    fn shifted(&self, piece: Piece, from: Rotation, to: Rotation, true_kicks: &[(i8, i8)]) -> KickList {
        // The first SRS test of each 90 turn is the pure rotation; a 180 turn is two of them.
        let (sx, sy) = if to == from.flip() {
            let a = self.kicks(piece, from, Direction::Cw)[0];
            let b = self.kicks(piece, from.cw(), Direction::Cw)[0];
            (a.0 + b.0, a.1 + b.1)
        } else {
            self.kicks(piece, from, if to == from.cw() { Direction::Cw } else { Direction::Ccw })[0]
        };
        let kicks: Vec<(i8, i8)> = true_kicks.iter().map(|&(x, y)| (x + sx, y + sy)).collect();
        KickList::new(&kicks).expect("TETR.IO kick lists are short")
    }

    /// Set the 180 kicks: `jlstz` for J/L/S/T/Z and `i` for I (by starting rotation); O never kicks.
    fn set_flip_kicks<const A: usize, const B: usize>(&mut self, jlstz: &[[(i8, i8); A]; 4], i: &[[(i8, i8); B]; 4]) {
        for piece in Piece::ALL {
            for from in Rotation::ALL {
                let list = match piece {
                    Piece::I => self.shifted(piece, from, from.flip(), &i[from.index()]),
                    Piece::O => self.shifted(piece, from, from.flip(), &[(0, 0)]),
                    _ => self.shifted(piece, from, from.flip(), &jlstz[from.index()]),
                };
                self.table[piece.index()][from.index()][Direction::Flip as usize] = list;
            }
        }
    }

    /// Rotation is allowed only without any kick.
    pub fn no_kicks() -> RotationSystem {
        let mut table = [[[KickList::default(); 3]; 4]; 7];
        let srs = RotationSystem::srs();
        for piece in Piece::ALL {
            for from in Rotation::ALL {
                for direction in [Direction::Cw, Direction::Ccw] {
                    // Keep the first test only: it is the pure rotation in this coordinate system.
                    let first = srs.kicks(piece, from, direction)[0];
                    table[piece.index()][from.index()][direction as usize] = KickList::new(&[first]).unwrap();
                }
            }
        }
        RotationSystem { name: "nokicks".to_owned(), table }
    }

    /// Parse solution-finder's kick `.properties` format, e.g.
    /// `T.NE=(0,0)(-1,0)(-1,+1)(0,-2)(@-1,-2)` or `J.NE=&L.NE`.
    pub fn parse_properties(name: &str, text: &str) -> Result<RotationSystem, String> {
        use std::collections::HashMap;

        let mut raw: HashMap<String, String> = HashMap::new();
        for (line_no, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| format!("kicks line {}: missing '='", line_no + 1))?;
            raw.insert(key.trim().to_ascii_uppercase(), value.trim().to_owned());
        }

        fn resolve<'a>(raw: &'a HashMap<String, String>, key: &str, depth: usize) -> Result<Option<&'a str>, String> {
            if depth > 16 {
                return Err(format!("kicks: reference loop at {key}"));
            }
            match raw.get(key) {
                None => Ok(None),
                Some(value) => match value.strip_prefix('&') {
                    Some(target) => resolve(raw, &target.trim().to_ascii_uppercase(), depth + 1),
                    None => Ok(Some(value)),
                },
            }
        }

        fn parse_list(key: &str, value: &str) -> Result<KickList, String> {
            let mut kicks = Vec::new();
            let mut privilege = 0u16;
            let mut rest = value.trim();
            while !rest.is_empty() {
                let open = rest.strip_prefix('(').ok_or_else(|| format!("kicks {key}: expected '('"))?;
                let close = open.find(')').ok_or_else(|| format!("kicks {key}: expected ')'"))?;
                if open[..close].contains('@') && kicks.len() < 16 {
                    privilege |= 1 << kicks.len();
                }
                let body = open[..close].replace(['@', ' ', '+'], "");
                let (x, y) = body.split_once(',').ok_or_else(|| format!("kicks {key}: expected 'x,y'"))?;
                let x: i8 = x.parse().map_err(|_| format!("kicks {key}: bad number '{x}'"))?;
                let y: i8 = y.parse().map_err(|_| format!("kicks {key}: bad number '{y}'"))?;
                kicks.push((x, y));
                rest = open[close + 1..].trim_start();
            }
            KickList::new(&kicks).map(|l| l.with_privilege(privilege)).map_err(|e| format!("kicks {key}: {e}"))
        }

        let mut table = [[[KickList::default(); 3]; 4]; 7];
        for piece in Piece::ALL {
            for from in Rotation::ALL {
                for direction in Direction::ALL {
                    let to = direction.apply(from);
                    let key = format!("{}.{}{}", piece.name(), from.compass(), to.compass());
                    match resolve(&raw, &key, 0)? {
                        Some(value) => {
                            table[piece.index()][from.index()][direction as usize] = parse_list(&key, value)?;
                        }
                        None if direction == Direction::Flip => {}
                        None => return Err(format!("kicks: missing definition {key}")),
                    }
                }
            }
        }
        Ok(RotationSystem { name: name.to_owned(), table })
    }

    /// Resolve the `--kicks` option: `srs`, `nokicks`, `srs+`, `tetrio-srs`, `jstris180`, `@path` or a file path.
    pub fn load(spec: &str) -> Result<RotationSystem, String> {
        match spec.to_ascii_lowercase().as_str() {
            "srs" | "default" => return Ok(RotationSystem::srs()),
            "nokicks" => return Ok(RotationSystem::no_kicks()),
            "srs+" => return Ok(RotationSystem::srs_plus()),
            "tetrio-srs" => return Ok(RotationSystem::tetrio_srs()),
            "jstris180" => return Ok(RotationSystem::jstris180()),
            _ => {}
        }
        let path = spec.strip_prefix('@').unwrap_or(spec);
        let mut candidates = vec![std::path::PathBuf::from(path)];
        if !path.ends_with(".properties") {
            candidates.push(std::path::PathBuf::from(format!("kicks/{path}.properties")));
        }
        for candidate in &candidates {
            if let Ok(text) = std::fs::read_to_string(candidate) {
                return RotationSystem::parse_properties(spec, &text);
            }
        }
        Err(format!("Cannot load kicks '{spec}'"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRS_PROPERTIES: &str = "
T.NE=(0,0)(-1,0)(-1,+1)(0,-2)(@-1,-2)
T.ES=(0,0)(+1,0)(+1,-1)(0,+2)( +1,+2)
T.SW=(0,0)(+1,0)(+1,+1)(0,-2)(@+1,-2)
T.WN=(0,0)(-1,0)(-1,-1)(0,+2)( -1,+2)
T.NW=(0,0)(+1,0)(+1,+1)(0,-2)(@+1,-2)
T.WS=(0,0)(-1,0)(-1,-1)(0,+2)( -1,+2)
T.SE=(0,0)(-1,0)(-1,+1)(0,-2)(@-1,-2)
T.EN=(0,0)(+1,0)(+1,-1)(0,+2)( +1,+2)
L.NE=&T.NE
L.ES=&T.ES
L.SW=&T.SW
L.WN=&T.WN
L.NW=&T.NW
L.WS=&T.WS
L.SE=&T.SE
L.EN=&T.EN
J.NE=&L.NE
J.ES=&L.ES
J.SW=&L.SW
J.WN=&L.WN
J.NW=&L.NW
J.WS=&L.WS
J.SE=&L.SE
J.EN=&L.EN
S.NE=&L.NE
S.ES=&L.ES
S.SW=&L.SW
S.WN=&L.WN
S.NW=&L.NW
S.WS=&L.WS
S.SE=&L.SE
S.EN=&L.EN
Z.NE=&L.NE
Z.ES=&L.ES
Z.SW=&L.SW
Z.WN=&L.WN
Z.NW=&L.NW
Z.WS=&L.WS
Z.SE=&L.SE
Z.EN=&L.EN
I.NE=(+1, 0)(-1, 0)(+2, 0)(-1,-1)(+2,+2)
I.ES=( 0,-1)(-1,-1)(+2,-1)(-1,+1)(+2,-2)
I.SW=(-1, 0)(+1, 0)(-2, 0)(+1,+1)(-2,-2)
I.WN=( 0,+1)(+1,+1)(-2,+1)(+1,-1)(-2,+2)
I.NW=( 0,-1)(-1,-1)(+2,-1)(-1,+1)(+2,-2)
I.WS=(+1, 0)(-1, 0)(+2, 0)(-1,-1)(+2,+2)
I.SE=( 0,+1)(+1,+1)(-2,+1)(+1,-1)(-2,+2)
I.EN=(-1, 0)(+1, 0)(-2, 0)(+1,+1)(-2,-2)
O.NE=( 0,+1)
O.ES=(+1, 0)
O.SW=( 0,-1)
O.WN=(-1, 0)
O.NW=(+1, 0)
O.WS=( 0,+1)
O.SE=(-1, 0)
O.EN=( 0,-1)
";

    #[test]
    fn derived_srs_matches_solution_finder_properties() {
        let parsed = RotationSystem::parse_properties("srs", SRS_PROPERTIES).unwrap();
        let built = RotationSystem::srs();
        for piece in Piece::ALL {
            for from in Rotation::ALL {
                for direction in [Direction::Cw, Direction::Ccw] {
                    assert_eq!(
                        parsed.kicks(piece, from, direction),
                        built.kicks(piece, from, direction),
                        "{piece:?} {from:?} {direction:?}"
                    );
                }
            }
        }
        assert!(!built.supports_180());
    }

    /// Piece cells in the guideline box (+y up): J/L/S/T/Z in 3x3, I in 4x4, O in 2x2. Other
    /// rotations turn clockwise about the box centre, as in guideline SRS without offsets.
    fn true_cells(piece: Piece, rotation: Rotation) -> Vec<(i8, i8)> {
        let (spawn, size): (&[(i8, i8)], i8) = match piece {
            Piece::T => (&[(1, 2), (0, 1), (1, 1), (2, 1)], 3),
            Piece::J => (&[(0, 2), (0, 1), (1, 1), (2, 1)], 3),
            Piece::L => (&[(2, 2), (0, 1), (1, 1), (2, 1)], 3),
            Piece::S => (&[(1, 2), (2, 2), (0, 1), (1, 1)], 3),
            Piece::Z => (&[(0, 2), (1, 2), (1, 1), (2, 1)], 3),
            Piece::I => (&[(0, 2), (1, 2), (2, 2), (3, 2)], 4),
            Piece::O => (&[(0, 0), (1, 0), (0, 1), (1, 1)], 2),
        };
        let mut cells = spawn.to_vec();
        for _ in 0..rotation.index() {
            cells = cells.iter().map(|&(x, y)| (y, size - 1 - x)).collect();
        }
        cells.sort();
        cells
    }

    fn sorted(mut cells: Vec<(i8, i8)>) -> Vec<(i8, i8)> {
        cells.sort();
        cells
    }

    /// Check every test position of `system` against kicks listed relative to the pure rotation.
    fn check_against_true_kicks(system: &RotationSystem, true_kicks: impl Fn(Piece, Rotation, Direction) -> Vec<(i8, i8)>) {
        use crate::piece::Placement;
        for piece in Piece::ALL {
            for from in Rotation::ALL {
                let start = sorted(Placement { piece, rotation: from, x: 0, y: 0 }.cells().to_vec());
                let reference = true_cells(piece, from);
                let d = (start[0].0 - reference[0].0, start[0].1 - reference[0].1);
                for direction in Direction::ALL {
                    let to = direction.apply(from);
                    let expected: Vec<Vec<(i8, i8)>> = true_kicks(piece, from, direction)
                        .iter()
                        .map(|&(kx, ky)| sorted(true_cells(piece, to).iter().map(|&(x, y)| (x + kx + d.0, y + ky + d.1)).collect()))
                        .collect();
                    let got: Vec<Vec<(i8, i8)>> = system
                        .kicks(piece, from, direction)
                        .iter()
                        .map(|&(kx, ky)| sorted(Placement { piece, rotation: to, x: kx, y: ky }.cells().to_vec()))
                        .collect();
                    assert_eq!(got, expected, "{} {piece:?} {from:?} {direction:?}", system.name());
                }
            }
        }
    }

    /// Guideline SRS 90 kicks (J/L/S/T/Z and I), relative to the pure rotation.
    fn guideline_90(piece: Piece, from: Rotation, direction: Direction) -> Vec<(i8, i8)> {
        let to = direction.apply(from);
        let jlstz = match (from, to) {
            (Rotation::Spawn, Rotation::Right) | (Rotation::Reverse, Rotation::Right) => [(0, 0), (-1, 0), (-1, 1), (0, -2), (-1, -2)],
            (Rotation::Right, Rotation::Spawn) | (Rotation::Right, Rotation::Reverse) => [(0, 0), (1, 0), (1, -1), (0, 2), (1, 2)],
            (Rotation::Reverse, Rotation::Left) | (Rotation::Spawn, Rotation::Left) => [(0, 0), (1, 0), (1, 1), (0, -2), (1, -2)],
            (Rotation::Left, Rotation::Reverse) | (Rotation::Left, Rotation::Spawn) => [(0, 0), (-1, 0), (-1, -1), (0, 2), (-1, 2)],
            _ => unreachable!(),
        };
        let i = match (from, to) {
            (Rotation::Spawn, Rotation::Right) => [(0, 0), (-2, 0), (1, 0), (-2, -1), (1, 2)],
            (Rotation::Right, Rotation::Spawn) => [(0, 0), (2, 0), (-1, 0), (2, 1), (-1, -2)],
            (Rotation::Right, Rotation::Reverse) => [(0, 0), (-1, 0), (2, 0), (-1, 2), (2, -1)],
            (Rotation::Reverse, Rotation::Right) => [(0, 0), (1, 0), (-2, 0), (1, -2), (-2, 1)],
            (Rotation::Reverse, Rotation::Left) => [(0, 0), (2, 0), (-1, 0), (2, 1), (-1, -2)],
            (Rotation::Left, Rotation::Reverse) => [(0, 0), (-2, 0), (1, 0), (-2, -1), (1, 2)],
            (Rotation::Left, Rotation::Spawn) => [(0, 0), (1, 0), (-2, 0), (1, -2), (-2, 1)],
            (Rotation::Spawn, Rotation::Left) => [(0, 0), (-1, 0), (2, 0), (-1, 2), (2, -1)],
            _ => unreachable!(),
        };
        match piece {
            Piece::O => vec![(0, 0)],
            Piece::I => i.to_vec(),
            _ => jlstz.to_vec(),
        }
    }

    /// TETR.IO's 180 table (the same for J/L/S/T/Z), written as published: start rotation -> tests.
    fn tetrio_180(from: Rotation) -> Vec<(i8, i8)> {
        match from {
            Rotation::Spawn => vec![(0, 0), (0, 1), (1, 1), (-1, 1), (1, 0), (-1, 0)],
            Rotation::Reverse => vec![(0, 0), (0, -1), (-1, -1), (1, -1), (-1, 0), (1, 0)],
            Rotation::Right => vec![(0, 0), (1, 0), (1, 2), (1, 1), (0, 2), (0, 1)],
            Rotation::Left => vec![(0, 0), (-1, 0), (-1, 2), (-1, 1), (0, 2), (0, 1)],
        }
    }

    #[test]
    fn srs_matches_guideline_kicks() {
        let srs = RotationSystem::srs();
        check_against_true_kicks(&srs, |piece, from, direction| match direction {
            Direction::Flip => Vec::new(),
            _ => guideline_90(piece, from, direction),
        });
    }

    #[test]
    fn tetrio_srs_adds_180_kicks() {
        let system = RotationSystem::tetrio_srs();
        check_against_true_kicks(&system, |piece, from, direction| match (piece, direction) {
            (Piece::I | Piece::O, Direction::Flip) => vec![(0, 0)],
            (_, Direction::Flip) => tetrio_180(from),
            _ => guideline_90(piece, from, direction),
        });
        assert!(system.supports_180());
        assert_eq!(RotationSystem::load("tetrio-srs").unwrap(), system);
    }

    #[test]
    fn jstris180_matches_its_kick_file() {
        const FLIPS: &str = "
L.NS=(0,0)(0,+1)
L.EW=(0,0)(+1,0)
L.SN=(0,0)(0,-1)
L.WE=(0,0)(-1,0)
J.NS=&L.NS
J.EW=&L.EW
J.SN=&L.SN
J.WE=&L.WE
S.NS=&L.NS
S.EW=&L.EW
S.SN=&L.SN
S.WE=&L.WE
Z.NS=&L.NS
Z.EW=&L.EW
Z.SN=&L.SN
Z.WE=&L.WE
T.NS=&L.NS
T.EW=&L.EW
T.SN=&L.SN
T.WE=&L.WE
I.NS=(+1,-1)(+1,0)
I.EW=(-1,-1)(0,-1)
I.SN=(-1,+1)(-1,0)
I.WE=(+1,+1)(0,+1)
O.NS=(+1,+1)
O.EW=(+1,-1)
O.SN=(-1,-1)
O.WE=(-1,+1)
";
        let parsed = RotationSystem::parse_properties("jstris180", &format!("{SRS_PROPERTIES}{FLIPS}")).unwrap();
        let built = RotationSystem::jstris180();
        // Compare offsets only: `L.NE=&T.NE` above also copies T's privilege marks onto L.
        for piece in Piece::ALL {
            for from in Rotation::ALL {
                for direction in Direction::ALL {
                    assert_eq!(
                        parsed.kicks(piece, from, direction),
                        built.kicks(piece, from, direction),
                        "{piece:?} {from:?} {direction:?}"
                    );
                }
            }
        }
        assert_eq!(RotationSystem::load("jstris180").unwrap(), built);
        check_against_true_kicks(&built, |piece, from, direction| match (piece, direction) {
            (Piece::O, Direction::Flip) => vec![(0, 0)],
            (_, Direction::Flip) => match from {
                Rotation::Spawn => vec![(0, 0), (0, 1)],
                Rotation::Right => vec![(0, 0), (1, 0)],
                Rotation::Reverse => vec![(0, 0), (0, -1)],
                Rotation::Left => vec![(0, 0), (-1, 0)],
            },
            _ => guideline_90(piece, from, direction),
        });
    }

    #[test]
    fn srs_plus_has_symmetric_i_kicks_and_i_180() {
        let system = RotationSystem::srs_plus();
        check_against_true_kicks(&system, |piece, from, direction| {
            let to = direction.apply(from);
            match (piece, direction) {
                (Piece::O, Direction::Flip) => vec![(0, 0)],
                (Piece::I, Direction::Flip) => match from {
                    Rotation::Spawn => vec![(0, 0), (0, 1)],
                    Rotation::Right => vec![(0, 0), (1, 0)],
                    Rotation::Reverse => vec![(0, 0), (0, -1)],
                    Rotation::Left => vec![(0, 0), (-1, 0)],
                },
                (Piece::I, _) => match (from, to) {
                    (Rotation::Spawn, Rotation::Right) => vec![(0, 0), (1, 0), (-2, 0), (-2, -1), (1, 2)],
                    (Rotation::Right, Rotation::Spawn) => vec![(0, 0), (-1, 0), (2, 0), (-1, -2), (2, 1)],
                    (Rotation::Right, Rotation::Reverse) => vec![(0, 0), (-1, 0), (2, 0), (-1, 2), (2, -1)],
                    (Rotation::Reverse, Rotation::Right) => vec![(0, 0), (-2, 0), (1, 0), (-2, 1), (1, -2)],
                    (Rotation::Reverse, Rotation::Left) => vec![(0, 0), (2, 0), (-1, 0), (2, 1), (-1, -2)],
                    (Rotation::Left, Rotation::Reverse) => vec![(0, 0), (1, 0), (-2, 0), (1, 2), (-2, -1)],
                    (Rotation::Left, Rotation::Spawn) => vec![(0, 0), (1, 0), (-2, 0), (1, -2), (-2, 1)],
                    (Rotation::Spawn, Rotation::Left) => vec![(0, 0), (-1, 0), (2, 0), (2, -1), (-1, 2)],
                    _ => unreachable!(),
                },
                (_, Direction::Flip) => tetrio_180(from),
                _ => guideline_90(piece, from, direction),
            }
        });
        assert_eq!(RotationSystem::load("srs+").unwrap(), system);
        // The T-spin triple / fin kick stays a regular T-spin, as in SRS.
        let srs = RotationSystem::srs();
        for from in Rotation::ALL {
            for direction in Direction::ALL {
                assert_eq!(system.kick_list(Piece::T, from, direction).privilege, srs.kick_list(Piece::T, from, direction).privilege);
            }
        }
    }

    /// Turn by 180 on an empty field with only the floor: the first test that keeps the piece
    /// inside the 10-wide field and above the floor, or `None` when none does.
    fn flip_on_floor(system: &RotationSystem, p: crate::piece::Placement) -> Option<crate::piece::Placement> {
        system.kicks(p.piece, p.rotation, Direction::Flip).iter().find_map(|&(kx, ky)| {
            let q = crate::piece::Placement { rotation: p.rotation.flip(), x: p.x + kx, y: p.y + ky, ..p };
            q.cells().iter().all(|&(x, y)| (0..10).contains(&x) && y >= 0).then_some(q)
        })
    }

    /// A horizontal I lying on the floor, 180 pressed twice: in TETR.IO's "SRS" setting it does not
    /// move, in "SRS+" the second press lifts it one row (both checked in the game, 2026-12-10).
    #[test]
    fn i_on_the_floor_turned_180_twice() {
        use crate::piece::Placement;
        let start = Placement { piece: Piece::I, rotation: Rotation::Spawn, x: 4, y: 0 };
        assert_eq!(flip_on_floor(&RotationSystem::tetrio_srs(), start), None);

        let plus = RotationSystem::srs_plus();
        let once = flip_on_floor(&plus, start).unwrap();
        assert_eq!(sorted(once.cells().to_vec()), sorted(start.cells().to_vec()));
        let twice = flip_on_floor(&plus, once).unwrap();
        assert_eq!(sorted(twice.cells().to_vec()), sorted(start.cells().iter().map(|&(x, y)| (x, y + 1)).collect()));
    }
}
