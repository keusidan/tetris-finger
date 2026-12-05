//! The `cover` command: which sequences can build a given setup (fixed placements).
//!
//! The setup's placements are converted to original coordinates (like `reduce`),
//! every stacking move that keeps the set completable is enumerated, and modes that
//! restrict line clears / soft drops / require a Tetris or T-spin are applied by
//! extending each field with a small counter state. The resulting graph is evaluated
//! for all sequences at once, as in `percent`.

use crate::buildup::{BuildContext, Builder, current_placement};
use crate::colorfield::{ColorField, EMPTY};
use crate::field::{Columns, FieldDef, Grid, MAX_HEIGHT, ROW, WIDTH, bit, full_rows};
use crate::fumen::{self, Page};
use crate::pack::PackPiece;
use crate::pattern::{SeqDfa, Sequences};
use crate::percent::{Bits, StackGraph, evaluate};
use crate::piece::{Piece, Placement, Rotation, shape};
use crate::reach::{Movement, TSpin};
use rustc_hash::FxHashMap;

#[derive(Clone, Debug)]
pub struct CoverSetup {
    /// The fumen (with page range) this setup came from.
    pub name: String,
    pub field: FieldDef,
    pub pieces: Vec<PackPiece>,
    pub mirrored: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Line clears of fewer than `min` lines fail (except a perfect clear when `or_pc`).
    Lines { min: u8, or_pc: bool },
    Tetris,
    TetrisEnd,
    /// A T-spin clearing at least `min_lines` (>= 1) lines is required.
    TSpin { min_lines: u8, mini: bool },
}

impl Mode {
    pub fn parse(s: &str) -> Result<Mode, String> {
        let s = s.to_ascii_lowercase();
        let lines = |t: &str| -> Option<u8> {
            let n = t.strip_suffix("lines").or_else(|| t.strip_suffix("line")).or_else(|| t.strip_suffix('l'))?;
            n.parse().ok().filter(|n| (1..=4).contains(n))
        };
        if s == "normal" {
            return Ok(Mode::Lines { min: 1, or_pc: false });
        }
        if let Some(rest) = s.strip_suffix("-or-pc")
            && let Some(min) = lines(rest)
        {
            return Ok(Mode::Lines { min, or_pc: true });
        }
        if let Some(min) = lines(&s) {
            return Ok(Mode::Lines { min, or_pc: false });
        }
        Ok(match s.as_str() {
            "tetris" => Mode::Tetris,
            "tetris-end" => Mode::TetrisEnd,
            "tsm" | "tspinm" | "any-tspin" | "any" => Mode::TSpin { min_lines: 1, mini: true },
            "tss" | "tspin1" => Mode::TSpin { min_lines: 1, mini: false },
            "tsd" | "tspin2" => Mode::TSpin { min_lines: 2, mini: false },
            "tst" | "tspin3" => Mode::TSpin { min_lines: 3, mini: false },
            other => return Err(format!("Unsupported mode: {other}")),
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CoverOptions {
    pub mode: Mode,
    pub max_softdrop: Option<u8>,
    pub max_clearline: Option<u8>,
    /// Soft drops are only allowed for the last `n` pieces (0 = no limit).
    pub last_sd: u8,
    pub use_hold: bool,
    /// T-spin modes (`-M tsm`…): how many T-spins / tetrises must be chained right from the start.
    pub starting_b2b: u8,
    /// T-spin drop (`tsz`/`tsm`/`tss`/`tsd`/`tst`): T must spin, other pieces hard drop.
    pub tspin_drop: Option<TSpinDrop>,
}

#[derive(Clone, Copy, Debug)]
pub struct TSpinDrop {
    pub min_lines: u8,
    pub mini: bool,
}

impl TSpinDrop {
    pub fn parse(s: &str) -> Option<TSpinDrop> {
        Some(match s.to_ascii_lowercase().as_str() {
            "tsz" | "tspin0" => TSpinDrop { min_lines: 0, mini: true },
            "tsm" | "tspinm" => TSpinDrop { min_lines: 1, mini: true },
            "tss" | "tspin1" => TSpinDrop { min_lines: 1, mini: false },
            "tsd" | "tspin2" => TSpinDrop { min_lines: 2, mini: false },
            "tst" | "tspin3" => TSpinDrop { min_lines: 3, mini: false },
            _ => return None,
        })
    }
}

fn mirror_placement(p: &Placement) -> Placement {
    let piece = match p.piece {
        Piece::L => Piece::J,
        Piece::J => Piece::L,
        Piece::S => Piece::Z,
        Piece::Z => Piece::S,
        other => other,
    };
    let mut cells: Vec<(i8, i8)> = p.cells().iter().map(|&(x, y)| (9 - x, y)).collect();
    cells.sort_unstable();
    for rotation in Rotation::ALL {
        let s = shape(piece, rotation);
        let (ax, ay) = s.cells[0];
        // Try every block as the anchor.
        for &(cx, cy) in &cells {
            let x = cx - ax;
            let y = cy - ay;
            let candidate = Placement { piece, rotation, x, y };
            let mut c = candidate.cells().to_vec();
            c.sort_unstable();
            if c == cells {
                return candidate;
            }
        }
    }
    unreachable!("mirrored piece always exists")
}

/// Read a setup from fumen (`data#start:end` selects pages, 1-based, inclusive).
pub fn setup_from_fumen(input: &str, mirror: bool) -> Result<CoverSetup, String> {
    let (data, range) = fumen::split_page_range(input);
    let pages = fumen::decode(data)?;
    let (start, end) = match range {
        None => (1, pages.len()),
        Some((a, b)) => (a.unwrap_or(1), b.unwrap_or(pages.len())),
    };
    if start < 1 || end > pages.len() || start > end {
        return Err(format!("Invalid page range {start}:{end} for {data}"));
    }
    let pages: &[Page] = &pages[start - 1..end];
    let mut base: ColorField = pages[0].field.clone();
    if mirror {
        base = base.mirrored();
    }
    // Original coordinates: visible row -> original row.
    let mut grid_rows: Vec<[bool; WIDTH]> = (0..64)
        .map(|y| std::array::from_fn(|x| base.get(x, y) != EMPTY))
        .collect();
    let mut rows: Vec<usize> = (0..64).collect();
    let mut placements_orig: Vec<(Placement, Vec<(usize, usize)>)> = Vec::new();
    for page in pages {
        let Some(op) = page.op.filter(|_| page.lock) else {
            continue;
        };
        let mut p = op.placement();
        if mirror {
            p = mirror_placement(&p);
        }
        let mut cells = Vec::new();
        for (x, y) in p.cells() {
            if y < 0 || x < 0 || x >= WIDTH as i8 {
                return Err(format!("Piece out of field in {data}"));
            }
            let oy = rows[y as usize];
            if grid_rows[oy][x as usize] {
                return Err(format!("Overlapping piece in {data}"));
            }
            grid_rows[oy][x as usize] = true;
            cells.push((x as usize, oy));
        }
        placements_orig.push((p, cells));
        rows.retain(|&oy| !grid_rows[oy].iter().all(|&b| b));
    }
    let used = grid_rows.iter().rposition(|r| r.iter().any(|&b| b)).map_or(0, |y| y + 1);
    if used > MAX_HEIGHT {
        return Err(format!("Setup is higher than {MAX_HEIGHT} rows: {data}"));
    }
    let height = used.max(1);
    let mut field_grid: Grid = 0;
    for y in 0..height {
        for x in 0..WIDTH {
            if base.get(x, y) != EMPTY {
                field_grid |= bit(x, y);
            }
        }
    }
    let mut pieces = Vec::new();
    for (p, cells) in placements_orig {
        let mut mask: Grid = 0;
        let mut using = 0u16;
        for &(x, y) in &cells {
            mask |= bit(x, y);
            using |= 1 << y;
        }
        let lo = using.trailing_zeros();
        let hi = 15 - using.leading_zeros();
        let span: u16 = (((1u32 << (hi + 1)) - (1u32 << lo)) & 0xffff) as u16;
        // The axis block's original row: the axis is at offset (0, 0) of the shape.
        let s = shape(p.piece, p.rotation);
        let k = (0 - s.min_y) as usize; // index of the axis row among the piece's rows
        let piece_rows: Vec<u8> = (0..16).filter(|&y| using & (1 << y) != 0).collect();
        pieces.push(PackPiece {
            piece: p.piece,
            rotation: p.rotation,
            x: p.x,
            axis_row: piece_rows[k],
            mask,
            using,
            need: span & !using,
        });
    }
    let name = if mirror { format!("{input} (mirror)") } else { input.to_owned() };
    Ok(CoverSetup { name, field: FieldDef { height, grid: field_grid }, pieces, mirrored: mirror })
}

#[derive(Clone, Copy)]
struct EdgeInfo {
    lines: u8,
    softdrop: bool,
    pc: bool,
    tspin: TSpin,
}

/// Successful sequences for one setup.
pub fn cover_bits(setup: &CoverSetup, movement: &Movement, dfa: &SeqDfa, options: &CoverOptions) -> Bits {
    let field = &setup.field;
    let dummy = Sequences::new(Vec::new(), 0);
    let ctx = BuildContext { field, movement, sequences: &dummy, use_hold: false, line_clear: true };
    let refs: Vec<&PackPiece> = setup.pieces.iter().collect();
    let mut builder = Builder::new();
    let mut raw: Vec<(Grid, PackPiece, Grid)> = Vec::new();
    let full: Grid = refs.iter().fold(field.grid, |g, p| g | p.mask);
    if refs.is_empty() || !builder.stack_graph(&ctx, &refs, &mut |from, p, to| raw.push((from, *p, to))) {
        return Bits::zeros(dfa.count[0]);
    }
    let total = refs.len();
    let height = field.height;
    // Soft drop / clear line limits only apply to the line modes (as in solution-finder).
    let limits = matches!(options.mode, Mode::Lines { .. });
    let max_softdrop = options.max_softdrop.filter(|_| limits);
    let max_clearline = options.max_clearline.filter(|_| limits);

    // Edge attributes.
    let mut by_from: FxHashMap<Grid, Vec<(u8, Grid, EdgeInfo)>> = FxHashMap::default();
    for (from, p, to) in raw {
        let cleared_before = full_rows(from, height);
        let cleared_after = full_rows(to, height);
        let lines = (cleared_after & !cleared_before).count_ones() as u8;
        let cols = Columns::from_grid(from, height, cleared_before);
        let placement = current_placement(&p, cleared_before);
        let softdrop = !Movement::harddrop_reachable(&cols, &placement);
        let pc = (0..height).all(|y| {
            let row = (to >> (y * WIDTH)) & ROW;
            row == 0 || row == ROW
        });
        let tspin = if p.piece == Piece::T { movement.tspin(&cols, &placement, height, &mut None) } else { TSpin::None };
        by_from.entry(from).or_default().push((p.piece as u8, to, EdgeInfo { lines, softdrop, pc, tspin }));
    }

    // Product graph: (grid, soft drops, clears, flag).
    type State = (Grid, u8, u8, bool, u8);
    let mut ids: FxHashMap<State, u32> = FxHashMap::default();
    let sink = 0u32;
    let mut count = 1u32;
    let b2b_start = if matches!(options.mode, Mode::TSpin { .. }) {
        options.starting_b2b
    } else {
        0
    };
    let start: State = (field.grid, 0, 0, false, b2b_start);
    ids.insert(start, count);
    count += 1;
    let mut queue = vec![start];
    let mut edges: Vec<(u32, u8, u32)> = Vec::new();
    while let Some(state) = queue.pop() {
        let (grid, sd, cl, flag, b2b) = state;
        let id = ids[&state];
        let placed = (grid & !field.grid).count_ones() as usize / 4;
        let Some(list) = by_from.get(&grid) else { continue };
        for &(piece, to, info) in list {
            if let Some(td) = options.tspin_drop {
                if piece == Piece::T as u8 {
                    let spin_ok = match info.tspin {
                        TSpin::Regular => true,
                        TSpin::Mini => td.mini,
                        TSpin::None => false,
                    };
                    if !spin_ok || info.lines < td.min_lines {
                        continue;
                    }
                } else if info.softdrop {
                    continue;
                }
            }
            let mut sd2 = sd;
            let mut cl2 = cl;
            if info.softdrop {
                if options.last_sd > 0 && total - placed > options.last_sd as usize {
                    continue;
                }
                sd2 += 1;
                if max_softdrop.is_some_and(|m| sd2 > m) {
                    continue;
                }
            }
            if info.lines > 0 {
                cl2 += 1;
                if max_clearline.is_some_and(|m| cl2 > m) {
                    continue;
                }
            }
            let mut flag2 = flag;
            let mut b2b2 = b2b;
            if b2b_start > 0 && info.lines > 0 {
                // Must keep back-to-back from the start: every clear is a T-spin or a tetris
                // until `starting_b2b` of them have happened (solution-finder's TSpinGuard).
                if info.tspin != TSpin::None || info.lines >= 4 {
                    b2b2 = b2b.saturating_sub(1);
                } else if b2b > 0 {
                    continue;
                }
            }
            match options.mode {
                Mode::Lines { min, or_pc } => {
                    if info.lines > 0 && info.lines < min && !(or_pc && info.pc) {
                        continue;
                    }
                    flag2 = true;
                }
                Mode::Tetris => flag2 |= info.lines == 4,
                Mode::TetrisEnd => flag2 = info.lines == 4,
                Mode::TSpin { min_lines, mini } => {
                    let ok = match info.tspin {
                        TSpin::Regular => true,
                        TSpin::Mini => mini,
                        TSpin::None => false,
                    };
                    flag2 |= ok && info.lines >= min_lines.max(1);
                }
            }
            if to == full {
                if flag2 && b2b2 == 0 {
                    edges.push((id, piece, sink));
                }
                continue;
            }
            let next: State = (to, sd2, cl2, flag2, b2b2);
            let nid = *ids.entry(next).or_insert_with(|| {
                queue.push(next);
                count += 1;
                count - 1
            });
            edges.push((id, piece, nid));
        }
    }
    let graph = StackGraph::from_edges(count as usize, ids[&start], sink, edges);
    evaluate(&graph, dfa, options.use_hold)
}

/// The automaton over all (untruncated) sequences of the patterns.
pub fn sequence_dfa(patterns: &[crate::pattern::Pattern]) -> SeqDfa {
    let longest = patterns.iter().map(|p| p.len()).max().unwrap_or(0);
    SeqDfa::new(&Sequences::new(patterns.to_vec(), longest))
}
