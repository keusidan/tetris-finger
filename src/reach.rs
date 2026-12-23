//! Piece movement: which positions can a piece reach and lock at?
//!
//! solution-finder answers this per target with a recursive backward search.
//! Here the whole reachable set of a piece is computed at once with bitboard
//! flood fill: positions are stored as one `u32` per column and rotation
//! (`bit y` = axis at row `y`), so a move is a shift and a kick is a shift plus
//! a column offset. Every operation touches 10 lanes of `u32`, which the
//! compiler vectorizes.

use crate::field::{Columns, WIDTH};
use crate::kicks::{Direction, RotationSystem};
use crate::piece::{Piece, Placement, Rotation, shape};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropType {
    /// Hard drop only: the piece falls straight from above.
    Harddrop,
    /// Soft drop with left/right moves and CW/CCW rotations (solution-finder default).
    Softdrop,
    /// Soft drop with 180 rotations as well (requires kicks with 180 definitions).
    Softdrop180,
    /// T: soft drop; other pieces: hard drop.
    TSoftdrop,
}

impl DropType {
    pub fn parse(s: &str) -> Result<DropType, String> {
        match s.to_ascii_lowercase().as_str() {
            "hard" | "harddrop" => Ok(DropType::Harddrop),
            "soft" | "softdrop" => Ok(DropType::Softdrop),
            "180" | "soft180" | "softdrop180" => Ok(DropType::Softdrop180),
            "t-softdrop" | "tsoftdrop" | "t-soft" => Ok(DropType::TSoftdrop),
            other => Err(format!("Unsupported drop type: {other} (supported: harddrop, softdrop, softdrop180, t-softdrop)")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DropType::Harddrop => "harddrop",
            DropType::Softdrop => "softdrop",
            DropType::Softdrop180 => "softdrop180",
            DropType::TSoftdrop => "t-softdrop",
        }
    }
}

/// T-spin kind of a T placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TSpin {
    None,
    Mini,
    Regular,
}

/// Name of a T-spin form (solution-finder's naming).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TSpinName {
    Regular,
    Iso,
    Neo,
    Fin,
}

impl TSpinName {
    pub fn name(self) -> &'static str {
        match self {
            TSpinName::Regular => "Regular",
            TSpinName::Iso => "ISO",
            TSpinName::Neo => "NEO",
            TSpinName::Fin => "FIN",
        }
    }
}

/// Reachable axis positions for one piece: `pos[rotation][x]` bit `y`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReachMap {
    pub pos: [[u32; WIDTH]; 4],
}

impl ReachMap {
    #[inline]
    pub(crate) fn contains_exact(&self, rotation: Rotation, x: i32, y: i32) -> bool {
        (0..WIDTH as i32).contains(&x) && (0..32).contains(&y) && self.pos[rotation.index()][x as usize] & (1 << y) != 0
    }
}

/// A position a last rotation into a T slot can come from ([`Movement::tspin_sources`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TSpinSource {
    pub rotation: Rotation,
    pub x: i32,
    pub y: i32,
    /// Its cells besides the T's own: all must be empty.
    pub cells: Vec<(i32, i32)>,
    /// For each earlier kick that nothing blocks yet: its cells besides the T's and the source's.
    /// One of them must be filled, or that kick would win.
    pub earlier: Vec<Vec<(i32, i32)>>,
}

#[derive(Clone)]
pub struct Movement {
    system: RotationSystem,
    drop: DropType,
    directions: Vec<Direction>,
    max_kick_y: i32,
    /// `[piece][rotation]` -> placements with the same blocks: (rotation, dx, dy)
    equivalents: [[Vec<(Rotation, i8, i8)>; 4]; 7],
    /// See [`Movement::with_mirror_check`].
    mirror: Option<Box<MirrorCheck>>,
}

#[derive(Clone)]
struct MirrorCheck {
    /// Movement on this field that matches the movement on the field's mirror image.
    movement: Movement,
    /// Pieces that move differently with it.
    pieces: [bool; 7],
}

impl Movement {
    pub fn new(system: RotationSystem, drop: DropType) -> Result<Movement, String> {
        let mut directions = vec![Direction::Cw, Direction::Ccw];
        if drop == DropType::Softdrop180 {
            if !system.supports_180() {
                return Err(format!("Kicks '{}' have no 180 rotation definitions", system.name()));
            }
            directions.push(Direction::Flip);
        }
        let max_kick_y = system.max_abs_kick_y() as i32;
        if max_kick_y > 6 {
            return Err(format!("Kicks '{}': vertical kicks larger than 6 are not supported", system.name()));
        }
        let equivalents = std::array::from_fn(|p| {
            std::array::from_fn(|r| {
                let base = Placement { piece: Piece::from_index(p), rotation: Rotation::from_index(r), x: 0, y: 0 };
                base.equivalents().map(|e| (e.rotation, e.x, e.y)).collect()
            })
        });
        Ok(Movement { system, drop, directions, max_kick_y, equivalents, mirror: None })
    }

    /// Let build order searches notice when the answer on the field's mirror image differs
    /// ([`crate::buildup::Builder::mirror_differs`]). Kicks are not always left-right symmetric:
    /// SRS tries the I kicks of the two turns in a different order.
    pub fn with_mirror_check(mut self) -> Movement {
        let system = self.system.mirrored();
        let pieces = std::array::from_fn(|p| !self.system.same_kicks(&system, Piece::from_index(p), &self.directions));
        let movement = Movement::new(system, self.drop).expect("the same limits hold for the mirrored kicks");
        self.mirror = Some(Box::new(MirrorCheck { movement, pieces }));
        self
    }

    /// With [`Movement::with_mirror_check`]: movement on this field that matches the movement on
    /// the field's mirror image.
    pub fn mirror(&self) -> Option<&Movement> {
        self.mirror.as_ref().map(|m| &m.movement)
    }

    /// [`Movement::mirror`] when `piece` moves differently with it.
    #[inline]
    pub fn mirror_for(&self, piece: Piece) -> Option<&Movement> {
        self.mirror.as_ref().filter(|m| m.pieces[piece.index()]).map(|m| &m.movement)
    }

    pub fn drop_type(&self) -> DropType {
        self.drop
    }

    /// Hard drop only for this piece?
    #[inline]
    pub fn hard_only(&self, piece: Piece) -> bool {
        match self.drop {
            DropType::Harddrop => true,
            DropType::TSoftdrop => piece != Piece::T,
            _ => false,
        }
    }

    pub fn rotation_system(&self) -> &RotationSystem {
        &self.system
    }

    /// Positions where the piece fits: `free[rotation][x]` bit `y`.
    #[inline]
    fn free_map(cols: &Columns, piece: Piece, rotation: Rotation) -> [u32; WIDTH] {
        let s = shape(piece, rotation);
        let mut free = [0u32; WIDTH];
        let lo = -(s.min_x as i32);
        let hi = WIDTH as i32 - s.max_x as i32;
        for x in lo..hi {
            let mut m = u32::MAX;
            for &(dx, dy) in &s.cells {
                let empty = !cols.0[(x + dx as i32) as usize];
                m &= if dy >= 0 { empty >> dy } else { empty << -dy };
            }
            free[x as usize] = m;
        }
        free
    }

    /// Fill downwards through `free` from `start` (Kogge-Stone occluded fill).
    #[inline(always)]
    fn fill_down(start: u32, free: u32) -> u32 {
        let mut g = start;
        let mut p = free;
        g |= p & (g >> 1);
        p &= p >> 1;
        g |= p & (g >> 2);
        p &= p >> 2;
        g |= p & (g >> 4);
        p &= p >> 4;
        g |= p & (g >> 8);
        p &= p >> 8;
        g |= p & (g >> 16);
        g
    }

    /// Positions reachable by a straight drop from above `height`.
    pub fn harddrop_map(cols: &Columns, piece: Piece, height: usize) -> ReachMap {
        let mut reach = ReachMap::default();
        for rotation in Rotation::ALL {
            let r = rotation.index();
            let free = Self::free_map(cols, piece, rotation);
            let lowest = (height as i32 - shape(piece, rotation).min_y as i32).clamp(0, 31);
            let seed = !((1u32 << lowest) - 1);
            for x in 0..WIDTH {
                reach.pos[r][x] = Self::fill_down(free[x] & seed, free[x]);
            }
        }
        reach
    }

    /// Every position where the piece can lock (on ground and reachable), one per set of
    /// blocks (canonical rotation). `height` is the top of the stack (or higher).
    pub fn locked_placements(&self, cols: &Columns, piece: Piece, height: usize) -> Vec<Placement> {
        let canon = piece.canonical_rotations();
        let mut out: Vec<Placement> =
            self.locked_raw(cols, piece, height).into_iter().map(|p| if canon.contains(&p.rotation) { p } else { p.canonical() }).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The locking positions as found per rotation (before equal block sets are merged), in the
    /// order rotation, x, y (lowest first).
    pub fn locked_raw(&self, cols: &Columns, piece: Piece, height: usize) -> Vec<Placement> {
        let map = if self.hard_only(piece) { Self::harddrop_map(cols, piece, height) } else { self.reach_map(cols, piece, height) };
        let mut out = Vec::new();
        for rotation in Rotation::ALL {
            let r = rotation.index();
            let free = Self::free_map(cols, piece, rotation);
            for x in 0..WIDTH {
                // Grounded: fits at y but not at y - 1.
                let mut bits = map.pos[r][x] & !(free[x] << 1);
                while bits != 0 {
                    let y = bits.trailing_zeros();
                    bits &= bits - 1;
                    out.push(Placement { piece, rotation, x: x as i8, y: y as i8 });
                }
            }
        }
        out
    }

    /// Every position where the piece fits and rests on the stack or the floor, whether or not
    /// it can be reached (a superset of [`Movement::locked_raw`], same order).
    pub fn resting_raw(cols: &Columns, piece: Piece) -> Vec<Placement> {
        let mut out = Vec::new();
        for rotation in Rotation::ALL {
            let free = Self::free_map(cols, piece, rotation);
            for x in 0..WIDTH {
                let mut bits = free[x] & !(free[x] << 1);
                while bits != 0 {
                    let y = bits.trailing_zeros();
                    bits &= bits - 1;
                    out.push(Placement { piece, rotation, x: x as i8, y: y as i8 });
                }
            }
        }
        out
    }

    /// All positions reachable from above `height` (the clear line) on this field.
    pub fn reach_map(&self, cols: &Columns, piece: Piece, height: usize) -> ReachMap {
        self.reach_map_kicks(cols, piece, height, false)
    }

    /// The looser map of [`Movement::tspin_possible_with_more_blocks`] (every kick that fits).
    pub fn loose_reach_map(&self, cols: &Columns, piece: Piece, height: usize) -> ReachMap {
        self.reach_map_kicks(cols, piece, height, true)
    }

    /// [`Movement::reach_map`], or with `all_kicks` a looser map where a rotation takes every
    /// kick that fits, not only the first. The looser map contains the real one, and it only
    /// shrinks when blocks are added (every move it allows stays allowed on fewer blocks).
    fn reach_map_kicks(&self, cols: &Columns, piece: Piece, height: usize, all_kicks: bool) -> ReachMap {
        if self.hard_only(piece) {
            return Self::harddrop_map(cols, piece, height);
        }
        // Fields up to about 7 rows fit in one word.
        if (height + Self::sky(self.max_kick_y)) * WIDTH <= 128 {
            self.reach_map_packed(cols, piece, height, all_kicks)
        } else {
            self.reach_map_columns(cols, piece, height, all_kicks)
        }
    }

    /// Rows tracked above the field; anything higher is in empty sky and reachable anyway.
    fn sky(max_kick_y: i32) -> usize {
        3 + max_kick_y as usize
    }

    /// The search with one word per column.
    fn reach_map_columns(&self, cols: &Columns, piece: Piece, height: usize, all_kicks: bool) -> ReachMap {
        let height = height as i32;
        // Track positions up to `band_top`; anything higher is in empty sky and reachable anyway.
        let band_top = height + 2 + self.max_kick_y;
        debug_assert!(band_top + self.max_kick_y + 2 < 32);
        let band: u32 = (1u32 << (band_top + 1)) - 1;

        let mut free = [[0u32; WIDTH]; 4];
        let mut reach = ReachMap::default();
        for rotation in Rotation::ALL {
            let r = rotation.index();
            free[r] = Self::free_map(cols, piece, rotation);
            for f in &mut free[r] {
                *f &= band;
            }
            // Seed: every position whose blocks are all above the clear line.
            let lowest = height - shape(piece, rotation).min_y as i32;
            let seed = band & !((1u32 << lowest) - 1);
            for x in 0..WIDTH {
                reach.pos[r][x] = free[r][x] & seed;
            }
        }

        let mut dirty = [true; 4];
        while let Some(r) = dirty.iter().position(|&d| d) {
            dirty[r] = false;
            let rotation = Rotation::from_index(r);

            // Shift left/right and soft drop until nothing changes.
            let pos = &mut reach.pos[r];
            let fr = &free[r];
            loop {
                let before = *pos;
                for x in 0..WIDTH {
                    pos[x] = Self::fill_down(pos[x], fr[x]);
                }
                for x in 1..WIDTH {
                    pos[x] |= pos[x - 1] & fr[x];
                }
                for x in (0..WIDTH - 1).rev() {
                    pos[x] |= pos[x + 1] & fr[x];
                }
                if *pos == before {
                    break;
                }
            }

            // Rotate: the first kick that fits is taken, later kicks are not tried.
            for &direction in &self.directions {
                let to = direction.apply(rotation);
                let t = to.index();
                let kicks = self.system.kicks(piece, rotation, direction);
                let mut grew = false;
                for x in 0..WIDTH {
                    let mut rest = reach.pos[r][x];
                    for &(kx, ky) in kicks {
                        if rest == 0 {
                            break;
                        }
                        let tx = x as i32 + kx as i32;
                        if !(0..WIDTH as i32).contains(&tx) {
                            continue;
                        }
                        let target = free[t][tx as usize];
                        let ok = rest & if ky >= 0 { target >> ky } else { target << -ky };
                        if ok == 0 {
                            continue;
                        }
                        if !all_kicks {
                            rest &= !ok;
                        }
                        let moved = (if ky >= 0 { ok << ky } else { ok >> -ky }) & band;
                        let slot = &mut reach.pos[t][tx as usize];
                        if moved & !*slot != 0 {
                            *slot |= moved;
                            grew = true;
                        }
                    }
                }
                if grew {
                    dirty[t] = true;
                }
            }
        }
        reach
    }

    /// The same search with every column in one word: column `x`, row `y` at bit `x * h + y`.
    fn reach_map_packed(&self, cols: &Columns, piece: Piece, height: usize, all_kicks: bool) -> ReachMap {
        let h = (height + Self::sky(self.max_kick_y)) as u32;
        let column: u128 = (1 << h) - 1;
        let floor = (0..WIDTH as u32).fold(0u128, |m, x| m | 1 << (x * h));
        let area = floor * column;
        let rows_from = |row: u32| -> u128 { if row >= h { 0 } else { floor * (column & !((1 << row) - 1)) } };
        // Move everything by (dx, dy); what leaves the tracked rows or the walls is dropped.
        let shift = |bits: u128, dx: i32, dy: i32| -> u128 {
            let kept = if dy >= 0 { bits & !rows_from(h - dy as u32) } else { bits & rows_from(-dy as u32) };
            let by = dx * h as i32 + dy;
            (if by >= 0 { kept << by } else { kept >> -by }) & area
        };
        let empty = (0..WIDTH).fold(0u128, |m, x| m | (!cols.0[x] as u128 & column) << (x as u32 * h));
        let mut free = [0u128; 4];
        let mut pos = [0u128; 4];
        for rotation in Rotation::ALL {
            let r = rotation.index();
            let s = shape(piece, rotation);
            free[r] = s.cells.iter().fold(area, |fits, &(dx, dy)| {
                let (dx, dy) = (dx as i32, dy as i32);
                let mut cell_empty = shift(empty, -dx, -dy);
                if dy > 0 {
                    // The cell is above the tracked rows: empty sky, but only between the walls.
                    let inside = match dx {
                        0 => area,
                        1.. => area >> (dx as u32 * h),
                        _ => area & !((1 << (-dx as u32 * h)) - 1),
                    };
                    cell_empty |= rows_from(h - dy as u32) & inside;
                }
                fits & cell_empty
            });
            // Seed: every position whose blocks are all above the clear line.
            pos[r] = free[r] & rows_from((height as i32 - s.min_y as i32).max(0) as u32);
        }

        // Falling must not cross from one column into the top of the next.
        let below_top = !(floor << (h - 1));
        let mut dirty = [true; 4];
        while let Some(r) = dirty.iter().position(|&d| d) {
            dirty[r] = false;
            // Soft drop and shift left/right until nothing changes (Kogge-Stone fills).
            let mut reached = pos[r];
            loop {
                let before = reached;
                let (mut path, mut step) = (free[r] & below_top, 1);
                while step < h {
                    reached |= path & (reached >> step);
                    path &= path >> step;
                    step *= 2;
                }
                let (mut up, mut up_path) = (reached, free[r]);
                let (mut down, mut down_path) = (reached, free[r]);
                let mut step = h;
                while step < WIDTH as u32 * h {
                    up |= up_path & (up << step);
                    up_path &= up_path << step;
                    down |= down_path & (down >> step);
                    down_path &= down_path >> step;
                    step *= 2;
                }
                reached = up | down;
                if reached == before {
                    break;
                }
            }
            pos[r] = reached;

            // Rotate: the first kick that fits is taken, later kicks are not tried.
            let rotation = Rotation::from_index(r);
            for &direction in &self.directions {
                let t = direction.apply(rotation).index();
                let mut rest = reached;
                let mut landed = 0;
                for &(kx, ky) in self.system.kicks(piece, rotation, direction) {
                    let moved = shift(rest, kx as i32, ky as i32) & free[t];
                    landed |= moved;
                    if !all_kicks {
                        rest &= !shift(moved, -(kx as i32), -(ky as i32));
                        if rest == 0 {
                            break;
                        }
                    }
                }
                if landed & !pos[t] != 0 {
                    pos[t] |= landed;
                    dirty[t] = true;
                }
            }
        }

        let mut reach = ReachMap::default();
        for r in 0..4 {
            for x in 0..WIDTH {
                reach.pos[r][x] = ((pos[r] >> (x as u32 * h)) & column) as u32;
            }
        }
        reach
    }

    /// Can the piece fall straight down from the sky into this position?
    #[inline]
    pub fn harddrop_reachable(cols: &Columns, placement: &Placement) -> bool {
        placement
            .cells()
            .iter()
            .all(|&(x, y)| (cols.0[x as usize] as u64) >> y == 0)
    }

    #[inline]
    pub fn on_ground(cols: &Columns, placement: &Placement) -> bool {
        placement.cells().iter().any(|&(x, y)| cols.is_filled(x as i32, y as i32 - 1))
    }

    /// T-spin kind when a T locks at `placement`: three corners filled and the last move
    /// can be a rotation (from a reachable position, using the first kick that fits).
    /// Both front corners filled, or the 1x2 kick, makes it a regular T-spin.
    pub fn tspin(&self, cols: &Columns, placement: &Placement, height: usize, map: &mut Option<ReachMap>) -> TSpin {
        self.tspin_forms(cols, placement, height, map).into_iter().max().map_or(TSpin::None, |f| f.0)
    }

    /// Like [`Movement::tspin`], also naming the form solution-finder's `spin` reports: the
    /// first rotation into the slot with the highest priority (regular unnamed, FIN, ISO, mini
    /// unnamed, NEO).
    pub fn tspin_named(&self, cols: &Columns, placement: &Placement, height: usize, map: &mut Option<ReachMap>) -> (TSpin, TSpinName) {
        let priority = |(kind, name): (TSpin, TSpinName)| match (kind, name) {
            (_, TSpinName::Neo) => 1,
            (TSpin::Regular, TSpinName::Regular) => 5,
            (TSpin::Regular, TSpinName::Fin) => 4,
            (TSpin::Regular, TSpinName::Iso) => 3,
            (TSpin::Mini, TSpinName::Regular) => 2,
            _ => 0,
        };
        let mut best = (TSpin::None, TSpinName::Regular);
        let mut best_priority = -1;
        for form in self.tspin_forms(cols, placement, height, map) {
            if priority(form) > best_priority {
                best = form;
                best_priority = priority(form);
            }
        }
        best
    }

    /// Every way a rotation can put the T into the slot, in the order they are tried (each
    /// direction, then each kick).
    fn tspin_forms(&self, cols: &Columns, placement: &Placement, height: usize, map: &mut Option<ReachMap>) -> Vec<(TSpin, TSpinName)> {
        let none = Vec::new();
        if placement.piece != Piece::T || self.hard_only(Piece::T) {
            return none;
        }
        let (x, y) = (placement.x as i32, placement.y as i32);
        let filled = |dx: i32, dy: i32| cols.is_filled(x + dx, y + dy);
        let corners = [(-1, 1), (1, 1), (1, -1), (-1, -1)];
        if corners.iter().filter(|&&(dx, dy)| filled(dx, dy)).count() < 3 {
            return none;
        }
        let front = match placement.rotation {
            Rotation::Spawn => [(-1, 1), (1, 1)],
            Rotation::Right => [(1, 1), (1, -1)],
            Rotation::Reverse => [(-1, -1), (1, -1)],
            Rotation::Left => [(-1, 1), (-1, -1)],
        };
        let front_filled = front.iter().all(|&(dx, dy)| filled(dx, dy));
        let map = map.get_or_insert_with(|| self.reach_map(cols, Piece::T, height));
        let target_free = Self::free_map(cols, Piece::T, placement.rotation);
        let fits = |px: i32, py: i32| {
            (0..WIDTH as i32).contains(&px) && (0..32).contains(&py) && target_free[px as usize] & (1 << py) != 0
        };
        let mut forms = Vec::new();
        for &direction in &self.directions {
            let Some(from) = Rotation::ALL.into_iter().find(|&r| direction.apply(r) == placement.rotation) else {
                continue;
            };
            let kicks = self.system.kicks(Piece::T, from, direction);
            for (k, &(kx, ky)) in kicks.iter().enumerate() {
                let (sx, sy) = (x - kx as i32, y - ky as i32);
                if !map.contains_exact(from, sx, sy) {
                    continue;
                }
                // Earlier kicks from the source must not fit.
                if kicks[..k].iter().any(|&(ex, ey)| fits(sx + ex as i32, sy + ey as i32)) {
                    continue;
                }
                let big_kick = kx.abs() == 1 && ky.abs() == 2;
                let kind = if front_filled || big_kick { TSpin::Regular } else { TSpin::Mini };
                // Named double forms: rotating out of Reverse into a vertical T.
                let name = if from == Rotation::Reverse && matches!(placement.rotation, Rotation::Left | Rotation::Right) {
                    match k {
                        3 if front_filled => TSpinName::Iso,
                        3 => TSpinName::Neo,
                        4 => TSpinName::Fin,
                        _ => TSpinName::Regular,
                    }
                } else {
                    TSpinName::Regular
                };
                forms.push((kind, name));
            }
        }
        forms
    }

    /// `false` when a T locking at `placement` cannot be a T-spin on this board, nor on any
    /// board that only adds blocks (outside the T): the T must reach the slot, and some kick
    /// source of a rotation into it must be reachable, and both only get harder with more
    /// blocks. Corners and earlier kicks are left out, as added blocks can supply them.
    pub fn tspin_possible_with_more_blocks(&self, cols: &Columns, placement: &Placement, height: usize) -> bool {
        if placement.piece != Piece::T || self.hard_only(Piece::T) {
            return false;
        }
        self.tspin_possible_in_loose_map(cols, placement, &self.reach_map_kicks(cols, Piece::T, height, true))
    }

    /// [`Movement::tspin_possible_with_more_blocks`] given the T's [`Movement::loose_reach_map`]
    /// on the same board.
    pub fn tspin_possible_in_loose_map(&self, cols: &Columns, placement: &Placement, loose: &ReachMap) -> bool {
        if placement.piece != Piece::T || self.hard_only(Piece::T) {
            return false;
        }
        let (x, y) = (placement.x as i32, placement.y as i32);
        let reached = Self::harddrop_reachable(cols, placement)
            || self.equivalents[placement.piece.index()][placement.rotation.index()]
                .iter()
                .any(|&(rotation, dx, dy)| loose.contains_exact(rotation, x + dx as i32, y + dy as i32));
        if !reached {
            return false;
        }
        self.directions.iter().any(|&direction| {
            Rotation::ALL.into_iter().filter(|&r| direction.apply(r) == placement.rotation).any(|from| {
                self.system.kicks(Piece::T, from, direction).iter().any(|&(kx, ky)| loose.contains_exact(from, x - kx as i32, y - ky as i32))
            })
        })
    }

    /// The kick sources a last rotation into `placement` can come from, given cells that stay
    /// filled whatever else is placed (`known`). Every T-spin, mini and named ones included, ends
    /// with one of these rotations; none are left when no rotation can end there. A source is
    /// dropped when it hits a known cell, or when an earlier kick of the same rotation lands only
    /// on cells that must be empty anyway (the T's and the source's), as that kick would win.
    /// Corners are not checked.
    pub fn tspin_sources(&self, placement: &Placement, known: impl Fn(i32, i32) -> bool) -> Vec<TSpinSource> {
        let mut sources = Vec::new();
        if placement.piece != Piece::T || self.hard_only(Piece::T) {
            return sources;
        }
        let cells_at = |r: Rotation, x: i32, y: i32| shape(Piece::T, r).cells.map(|(dx, dy)| (x + dx as i32, y + dy as i32));
        let (x, y) = (placement.x as i32, placement.y as i32);
        let t_cells = cells_at(placement.rotation, x, y);
        for &direction in &self.directions {
            for from in Rotation::ALL.into_iter().filter(|&r| direction.apply(r) == placement.rotation) {
                let kicks = self.system.kicks(Piece::T, from, direction);
                for (k, &(kx, ky)) in kicks.iter().enumerate() {
                    let (sx, sy) = (x - kx as i32, y - ky as i32);
                    let source = cells_at(from, sx, sy);
                    if source.iter().any(|&(cx, cy)| known(cx, cy)) {
                        continue;
                    }
                    // Earlier kicks that are not blocked for good, as the cells one of which has to be filled.
                    let earlier: Vec<Vec<(i32, i32)>> = kicks[..k]
                        .iter()
                        .map(|&(ex, ey)| cells_at(placement.rotation, sx + ex as i32, sy + ey as i32))
                        .filter(|cells| cells.iter().all(|&(cx, cy)| (0..WIDTH as i32).contains(&cx) && (0..32).contains(&cy) && !known(cx, cy)))
                        .map(|cells| cells.into_iter().filter(|c| !t_cells.contains(c) && !source.contains(c)).collect())
                        .collect();
                    if earlier.iter().any(|cells| cells.is_empty()) {
                        continue;
                    }
                    let cells = source.into_iter().filter(|c| !t_cells.contains(c)).collect();
                    sources.push(TSpinSource { rotation: from, x: sx, y: sy, cells, earlier });
                }
            }
        }
        sources
    }

    /// The cells the T passes through on one way into a T-spin at `placement`, from above the clear
    /// line to the slot (`None`: there is no way). Blocks added elsewhere never close that way: every
    /// kick it takes still fits, and the kicks tried before those stay blocked.
    pub fn tspin_way(&self, cols: &Columns, placement: &Placement, height: usize) -> Option<Vec<(i8, i8)>> {
        const UNSEEN: u16 = u16::MAX;
        let sources = self.tspin_sources(placement, |x, y| cols.is_filled(x, y));
        let is_end = |r: Rotation, x: i32, y: i32| sources.iter().any(|s| s.rotation == r && (s.x, s.y) == (x, y) && s.earlier.is_empty());
        let top = height as i32 + 2 + self.max_kick_y;
        let index = |r: Rotation, x: i32, y: i32| (r.index() * WIDTH + x as usize) * 32 + y as usize;
        let free = Rotation::ALL.map(|r| Self::free_map(cols, Piece::T, r));
        let fits = |r: Rotation, x: i32, y: i32| (0..WIDTH as i32).contains(&x) && (0..=top).contains(&y) && free[r.index()][x as usize] >> y & 1 != 0;
        // Breadth first, so the way is short; `from` holds the position before each one (itself for a start).
        let mut from = [UNSEEN; 4 * WIDTH * 32];
        let mut queue: Vec<(Rotation, i32, i32)> = Vec::with_capacity(256);
        for r in Rotation::ALL {
            let y = height as i32 - shape(Piece::T, r).min_y as i32;
            for x in (0..WIDTH as i32).filter(|&x| fits(r, x, y)) {
                from[index(r, x, y)] = index(r, x, y) as u16;
                queue.push((r, x, y));
            }
        }
        let mut next = 0;
        while next < queue.len() {
            let (r, x, y) = queue[next];
            next += 1;
            let here = index(r, x, y);
            if is_end(r, x, y) {
                let mut cells: Vec<(i8, i8)> = placement.cells().to_vec();
                let mut at = here;
                loop {
                    let p = Placement { piece: Piece::T, rotation: Rotation::from_index(at / 32 / WIDTH), x: (at / 32 % WIDTH) as i8, y: (at % 32) as i8 };
                    cells.extend(p.cells());
                    if from[at] as usize == at {
                        return Some(cells);
                    }
                    at = from[at] as usize;
                }
            }
            let mut visit = |r: Rotation, x: i32, y: i32| {
                let i = index(r, x, y);
                if from[i] == UNSEEN {
                    from[i] = here as u16;
                    queue.push((r, x, y));
                }
            };
            for (dx, dy) in [(0, -1), (-1, 0), (1, 0)] {
                if fits(r, x + dx, y + dy) {
                    visit(r, x + dx, y + dy);
                }
            }
            for &direction in &self.directions {
                let to = direction.apply(r);
                let kick = self.system.kicks(Piece::T, r, direction).iter().map(|&(kx, ky)| (x + kx as i32, y + ky as i32)).find(|&(tx, ty)| fits(to, tx, ty));
                if let Some((tx, ty)) = kick {
                    visit(to, tx, ty);
                }
            }
        }
        None
    }

    /// Is `placement` (blocks assumed empty) reachable, using `map` computed lazily?
    pub fn reachable(
        &self,
        cols: &Columns,
        placement: &Placement,
        height: usize,
        map: &mut Option<ReachMap>,
    ) -> bool {
        if Self::harddrop_reachable(cols, placement) {
            return true;
        }
        if self.hard_only(placement.piece) {
            return false;
        }
        let map = map.get_or_insert_with(|| self.reach_map(cols, placement.piece, height));
        self.equivalents[placement.piece.index()][placement.rotation.index()]
            .iter()
            .any(|&(rotation, dx, dy)| map.contains_exact(rotation, placement.x as i32 + dx as i32, placement.y as i32 + dy as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows top to bottom; no validity checks so tests can use any shape.
    fn cols(rows: &[&str]) -> (Columns, usize) {
        let mut grid = 0u128;
        for (i, row) in rows.iter().rev().enumerate() {
            for (x, ch) in row.chars().enumerate() {
                if ch != '_' {
                    grid |= crate::field::bit(x, i);
                }
            }
        }
        (Columns::from_grid(grid, rows.len(), 0), rows.len())
    }

    fn check(rows: &[&str], p: Placement, drop: DropType) -> bool {
        let (c, h) = cols(rows);
        let m = Movement::new(RotationSystem::srs(), drop).unwrap();
        m.reachable(&c, &p, h, &mut None)
    }

    #[test]
    fn tsd_slot_is_reachable_by_spin() {
        let rows = ["__________", "X_________", "___XXXXXXX", "X_XXXXXXXX"];
        let t = Placement { piece: Piece::T, rotation: Rotation::Reverse, x: 1, y: 1 };
        let (c, _) = cols(&rows);
        assert!(!Movement::harddrop_reachable(&c, &t));
        assert!(Movement::on_ground(&c, &t));
        assert!(check(&rows, t, DropType::Softdrop));
        assert!(!check(&rows, t, DropType::Harddrop));
    }

    #[test]
    fn tsd_slot_is_a_regular_tspin() {
        let (c, h) = cols(&["__________", "X_________", "___XXXXXXX", "X_XXXXXXXX"]);
        let m = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let t = Placement { piece: Piece::T, rotation: Rotation::Reverse, x: 1, y: 1 };
        assert_eq!(m.tspin(&c, &t, h, &mut None), TSpin::Regular);
        // Hard drop only: no spin.
        let hard = Movement::new(RotationSystem::srs(), DropType::Harddrop).unwrap();
        assert_eq!(hard.tspin(&c, &t, h, &mut None), TSpin::None);
        // An open slot (no corners) is not a spin.
        let (open, h2) = cols(&["__________", "__________", "___XXXXXXX", "X_XXXXXXXX"]);
        assert_eq!(m.tspin(&open, &Placement { piece: Piece::T, rotation: Rotation::Spawn, x: 1, y: 2 }, h2, &mut None), TSpin::None);
    }

    #[test]
    fn tspin_bound_with_more_blocks() {
        let m = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let t = Placement { piece: Piece::T, rotation: Rotation::Reverse, x: 1, y: 1 };
        let (c, h) = cols(&["__________", "X_________", "___XXXXXXX", "X_XXXXXXXX"]);
        assert!(m.tspin_possible_with_more_blocks(&c, &t, h));
        // A slot under a full roof cannot be reached, whatever is added.
        let (sealed, h2) = cols(&["XXXXXXXXXX", "X___XXXXXX", "XX_XXXXXXX"]);
        let t2 = Placement { piece: Piece::T, rotation: Rotation::Reverse, x: 2, y: 1 };
        assert!(!m.tspin_possible_with_more_blocks(&sealed, &t2, h2));
        assert_eq!(m.tspin(&sealed, &t2, h2, &mut None), TSpin::None);
    }

    /// The bound is sound: once it says no on a board, adding blocks keeps it no, and a board it
    /// says no to has no T-spin.
    #[test]
    fn tspin_bound_holds_when_blocks_are_added() {
        let m = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let base = ["__________", "__________", "__________", "X_________", "___XXXXXXX", "X_XXXXXXXX"];
        let t = Placement { piece: Piece::T, rotation: Rotation::Reverse, x: 1, y: 1 };
        let t_cells: Vec<(i8, i8)> = t.cells().to_vec();
        let mut seed = 0x9e37_79b9_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let (mut said_no, mut spins) = (0, 0);
        for _ in 0..3000 {
            let mut rows: Vec<Vec<u8>> = base.iter().map(|r| r.as_bytes().to_vec()).collect();
            let mut boards = Vec::new();
            for _ in 0..4 {
                let (x, y) = ((next() % 10) as usize, (next() % 4) as usize);
                if !t_cells.contains(&(x as i8, (5 - y) as i8)) {
                    rows[y][x] = b'X';
                }
                boards.push(rows.iter().map(|r| String::from_utf8(r.clone()).unwrap()).collect::<Vec<_>>());
            }
            let mut no = false;
            for b in &boards {
                let refs: Vec<&str> = b.iter().map(|r| r.as_str()).collect();
                let (c, h) = cols(&refs);
                let possible = m.tspin_possible_with_more_blocks(&c, &t, h);
                assert!(!(no && possible), "bound grew when blocks were added: {b:?}");
                no |= !possible;
                let spin = m.tspin(&c, &t, h, &mut None) != TSpin::None;
                assert!(possible || !spin, "bound said no to a T-spin: {b:?}");
                said_no += !possible as usize;
                spins += spin as usize;
            }
        }
        assert!(said_no > 0 && spins > 0);
    }

    /// A T-spin triple slot (the T's three rows full except the T): with SRS only the shelf
    /// kick (0 to R, 5th test) and the upside-down drop (2 to R, 4th test) are left, and both
    /// need the two cells above the slot's top empty. Next to the wall only the shelf is left.
    #[test]
    fn tst_slot_sources() {
        let m = Movement::new(RotationSystem::srs(), DropType::Softdrop).unwrap();
        let sources = |t: Placement| {
            let cells = t.cells();
            let known = |x: i32, y: i32| !(0..WIDTH as i32).contains(&x) || y < 0 || ((0..3).contains(&y) && !cells.contains(&(x as i8, y as i8)));
            let mut all: Vec<Vec<(i32, i32)>> = m.tspin_sources(&t, known).into_iter().map(|s| s.cells).collect();
            for s in &mut all {
                s.sort_unstable();
            }
            all.sort_unstable();
            all
        };
        let right = sources(Placement { piece: Piece::T, rotation: Rotation::Right, x: 4, y: 1 });
        assert_eq!(right, vec![vec![(3, 3), (4, 3), (5, 3)], vec![(4, 3), (5, 3), (5, 4), (6, 3)]]);
        let left = sources(Placement { piece: Piece::T, rotation: Rotation::Left, x: 4, y: 1 });
        assert_eq!(left, vec![vec![(2, 3), (3, 3), (3, 4), (4, 3)], vec![(3, 3), (4, 3), (5, 3)]]);
        let wall = sources(Placement { piece: Piece::T, rotation: Rotation::Right, x: 0, y: 1 });
        assert_eq!(wall, vec![vec![(0, 3), (1, 3), (1, 4), (2, 3)]]);
    }

    /// On random boards, a T-spin (of any kind: mini, FIN, ISO, NEO) never happens while every source that
    /// `tspin_sources` gives has a filled cell or an earlier kick that nothing blocks. Known cells: the rows the T completes.
    #[test]
    fn tspin_sources_never_rule_out_a_tspin() {
        for system in [RotationSystem::srs(), RotationSystem::tetrio_srs(), RotationSystem::jstris180()] {
            let m = Movement::new(system, DropType::Softdrop).unwrap();
            let mut seed = 0x2545_f491_u32;
            let mut next = || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed
            };
            let (mut spins, mut ruled_out) = (0, 0);
            let mut kinds = Vec::new();
            for _ in 0..300_000 {
                let rotation = Rotation::ALL[(next() % 4) as usize];
                let t = Placement { piece: Piece::T, rotation, x: (next() % 10) as i8, y: 1 + (next() % 2) as i8 };
                let cells = t.cells();
                if cells.iter().any(|&(x, y)| !(0..WIDTH as i8).contains(&x) || y < 0) {
                    continue;
                }
                // The T completes the rows it touches that are full but for its cells; the
                // other rows get random blocks.
                let t_rows: Vec<i8> = cells.iter().map(|c| c.1).collect();
                let full: Vec<i8> = t_rows.iter().copied().filter(|_| next() % 4 != 0).collect();
                let density = 2 + next() % 3;
                let mut grid = 0u128;
                for y in 0..8i8 {
                    for x in 0..WIDTH as i8 {
                        if cells.contains(&(x, y)) {
                            continue;
                        }
                        if full.contains(&y) || next() % density == 0 {
                            grid |= crate::field::bit(x as usize, y as usize);
                        }
                    }
                }
                let c = Columns::from_grid(grid, 8, 0);
                let known = |x: i32, y: i32| {
                    !(0..WIDTH as i32).contains(&x) || y < 0 || (full.contains(&(y as i8)) && !cells.contains(&(x as i8, y as i8)))
                };
                let blocked = m.tspin_sources(&t, known).iter().all(|s| {
                            s.cells.iter().any(|&(x, y)| c.is_filled(x, y)) || s.earlier.iter().any(|e| !e.iter().any(|&(x, y)| c.is_filled(x, y)))
                        });
                let kind = m.tspin_named(&c, &t, 8, &mut None);
                let spin = kind.0 != TSpin::None;
                assert!(!(blocked && spin), "ruled out a T-spin {kind:?}: t {t:?} grid {grid:x}");
                if spin && !kinds.contains(&kind) {
                    kinds.push(kind);
                }
                spins += spin as usize;
                ruled_out += blocked as usize;
            }
            assert!(spins > 0 && ruled_out > 0);
            // Mini and named T-spins were among the cases.
            for kind in [(TSpin::Mini, TSpinName::Regular), (TSpin::Mini, TSpinName::Neo), (TSpin::Regular, TSpinName::Fin), (TSpin::Regular, TSpinName::Iso)] {
                assert!(kinds.contains(&kind), "no {kind:?} among {kinds:?}");
            }
        }
    }

    #[test]
    fn sealed_hole_is_unreachable() {
        let rows = ["XXXXXXXXXX", "____XXXXXX", "XXXXXXXXXX", "XXXXXXXXXX"];
        let i = Placement { piece: Piece::I, rotation: Rotation::Spawn, x: 1, y: 2 };
        assert!(!check(&rows, i, DropType::Softdrop));
    }

    #[test]
    fn tuck_under_overhang() {
        let o = Placement { piece: Piece::O, rotation: Rotation::Spawn, x: 0, y: 0 };
        assert!(check(&["XXXX______", "__________", "__________"], o, DropType::Softdrop));
        assert!(!check(&["XXXX______", "__________", "__________"], o, DropType::Harddrop));
        assert!(!check(&["XXXX______", "__X_______", "__X_______"], o, DropType::Softdrop));
    }

    #[test]
    fn equivalent_rotation_counts() {
        // I vertical in a 1-wide well: reachable as Right or Left, either representation works.
        let rows = ["_XXXXXXXXX", "_XXXXXXXXX", "_XXXXXXXXX", "_XXXXXXXXX"];
        let left = Placement { piece: Piece::I, rotation: Rotation::Left, x: 0, y: 1 };
        let right = Placement { piece: Piece::I, rotation: Rotation::Right, x: 0, y: 2 };
        assert!(check(&rows, left, DropType::Softdrop));
        assert!(check(&rows, right, DropType::Softdrop));
    }

    fn check_with(rows: &[&str], p: Placement, system: RotationSystem, drop: DropType) -> bool {
        let (c, h) = cols(rows);
        Movement::new(system, drop).unwrap().reachable(&c, &p, h + 2, &mut None)
    }

    // Boards found by searching for differences between the tables (the kick lists themselves are
    // checked against the published tables in `kicks.rs`); kept as regression cases.

    #[test]
    fn t_needs_a_180_kick() {
        let rows = ["X_____X___", "__________", "__X_______", "__________"];
        let t = Placement { piece: Piece::T, rotation: Rotation::Spawn, x: 1, y: 0 };
        assert!(!check_with(&rows, t, RotationSystem::srs(), DropType::Softdrop));
        assert!(check_with(&rows, t, RotationSystem::tetrio_srs(), DropType::Softdrop180));
        assert!(check_with(&rows, t, RotationSystem::srs_plus(), DropType::Softdrop180));
        // The same table without 180 moves behaves like SRS here.
        assert!(!check_with(&rows, t, RotationSystem::tetrio_srs(), DropType::Softdrop));
    }

    #[test]
    fn i_needs_srs_plus_i_kicks() {
        // Reached through SRS+'s symmetric 90 I kicks, with or without 180 moves.
        let rows = ["__________", "X___X____X", "X_________", "____X_____"];
        let i = Placement { piece: Piece::I, rotation: Rotation::Spawn, x: 1, y: 0 };
        assert!(!check_with(&rows, i, RotationSystem::srs(), DropType::Softdrop));
        assert!(!check_with(&rows, i, RotationSystem::tetrio_srs(), DropType::Softdrop180));
        assert!(check_with(&rows, i, RotationSystem::srs_plus(), DropType::Softdrop180));
        assert!(check_with(&rows, i, RotationSystem::srs_plus(), DropType::Softdrop));
    }

    /// 6-row fields with random blocks, from a fixed generator.
    fn random_fields() -> Vec<Vec<String>> {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        (0..400)
            .map(|k| (0..6).map(|_| (0..WIDTH).map(|_| if next() % 100 < 35 + k % 30 { 'X' } else { '_' }).collect()).collect())
            .collect()
    }

    /// The one-word search and the column search give the same map.
    #[test]
    fn packed_search_equals_column_search() {
        use DropType::{Softdrop, Softdrop180};
        let cases = [
            (RotationSystem::srs(), Softdrop),
            (RotationSystem::srs_plus(), Softdrop),
            (RotationSystem::tetrio_srs(), Softdrop),
            (RotationSystem::tetrio_srs(), Softdrop180),
            (RotationSystem::jstris180(), Softdrop180),
        ];
        for (system, drop) in cases {
            let m = Movement::new(system, drop).unwrap();
            let mut compared = 0;
            for (i, rows) in random_fields().iter().enumerate() {
                let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
                let (c, height) = cols(&rows[i % 6..]);
                if (height + Movement::sky(m.max_kick_y)) * WIDTH > 128 {
                    continue;
                }
                for piece in Piece::ALL {
                    for all_kicks in [false, true] {
                        let expected = m.reach_map_columns(&c, piece, height, all_kicks);
                        assert_eq!(m.reach_map_packed(&c, piece, height, all_kicks), expected, "{piece:?} {all_kicks} {rows:?}");
                        compared += 1;
                    }
                }
            }
            assert!(compared > 3000);
        }
    }

    /// Moving with the mirrored kicks on a field is moving with the real kicks on its mirror image,
    /// and with 90 degree turns only the I moves differently in SRS (nothing in SRS+).
    #[test]
    fn mirrored_kicks_match_the_mirror_image() {
        use DropType::{Softdrop, Softdrop180};
        let cases = [
            (RotationSystem::srs(), Softdrop, "I"),
            (RotationSystem::tetrio_srs(), Softdrop, "I"),
            (RotationSystem::srs_plus(), Softdrop, ""),
            (RotationSystem::jstris180(), Softdrop180, "I"),
            (RotationSystem::tetrio_srs(), Softdrop180, "TILJSZ"),
        ];
        for (system, drop, asymmetric) in cases {
            let twice = system.mirrored().mirrored();
            assert!(Piece::ALL.iter().all(|&p| twice.same_kicks(&system, p, &Direction::ALL)));
            let m = Movement::new(system, drop).unwrap().with_mirror_check();
            let image = m.mirror().unwrap();
            let mut differing = 0;
            for rows in random_fields() {
                let flipped: Vec<String> = rows.iter().map(|r| r.chars().rev().collect()).collect();
                let (c, h) = cols(&rows.iter().map(String::as_str).collect::<Vec<_>>());
                let (cf, _) = cols(&flipped.iter().map(String::as_str).collect::<Vec<_>>());
                let cells = |list: Vec<Placement>, flip: bool| -> Vec<Vec<(i8, i8)>> {
                    let mut out: Vec<Vec<(i8, i8)>> = list
                        .iter()
                        .map(|p| {
                            let mut v = p.cells().map(|(x, y)| (if flip { WIDTH as i8 - 1 - x } else { x }, y)).to_vec();
                            v.sort_unstable();
                            v
                        })
                        .collect();
                    out.sort_unstable();
                    out
                };
                for piece in Piece::ALL {
                    let here = cells(m.locked_placements(&c, piece, h), false);
                    let there = cells(m.locked_placements(&cf, piece.mirrored(), h), true);
                    assert_eq!(cells(image.locked_placements(&c, piece, h), false), there, "{piece} {rows:?}");
                    if m.mirror_for(piece).is_none() {
                        assert_eq!(here, there, "{piece} {rows:?}");
                    }
                    differing += (here != there) as usize;
                }
            }
            let found: String = Piece::ALL.iter().filter(|&&p| m.mirror_for(p).is_some()).map(|p| p.name()).collect();
            assert_eq!(found, asymmetric);
            assert_eq!(differing > 0, !asymmetric.is_empty());
        }
    }
}
