//! Rotation systems (wall kick tables).
//!
//! The built-in SRS table is derived from the classic SRS offset tables in the
//! same coordinate convention as solution-finder, so `kick = offset[from] - offset[to]`.
//! Custom tables can be loaded from solution-finder's `.properties` kick files.

use crate::piece::{Piece, Rotation};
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

    /// Resolve the `--kicks` option: `srs`, `nokicks`, `@path` or a file path.
    pub fn load(spec: &str) -> Result<RotationSystem, String> {
        match spec.to_ascii_lowercase().as_str() {
            "srs" | "default" => return Ok(RotationSystem::srs()),
            "nokicks" => return Ok(RotationSystem::no_kicks()),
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
}
