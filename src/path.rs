//! The `path` command: list every perfect clear that can be built from the patterns.

use crate::buildup::{BuildContext, Builder, operations};
use crate::field::FieldDef;
use crate::lut::Lut;
use crate::pack::{PackPiece, Packer};
use crate::pattern::{CounterFilter, Pattern, Sequences};
use crate::piece::Placement;
use crate::reach::Movement;
use rayon::prelude::*;
use std::time::{Duration, Instant};

pub struct PathRequest<'a> {
    pub field: &'a FieldDef,
    pub patterns: Vec<Pattern>,
    pub use_hold: bool,
    pub movement: &'a Movement,
    /// Precomputed sets for the empty field, used when it applies.
    pub lut: Option<&'a Lut>,
}

/// One perfect clear: the piece operations in a valid build order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Solution {
    pub operations: Vec<Placement>,
}

impl Solution {
    /// `T,0,4,1;I,L,9,1;...` (solution-finder's CSV line with `--key none`).
    pub fn to_csv_line(&self) -> String {
        self.operations.iter().map(|op| op.to_string()).collect::<Vec<_>>().join(";")
    }
}

#[derive(Debug)]
pub struct PathStats {
    pub need_pieces: usize,
    pub pop_count: usize,
    pub candidates: usize,
    pub search_time: Duration,
    /// The LUT answered the tiling part of the search.
    pub used_lut: bool,
}

pub struct PathResult {
    pub solutions: Vec<Solution>,
    pub stats: PathStats,
}

/// Number of pieces needed to fill the area and how many to take from each sequence.
pub fn piece_counts(field: &FieldDef, patterns: &[Pattern], use_hold: bool) -> Result<(usize, usize), String> {
    let need = (field.empty_cells() / 4) as usize;
    if need == 0 {
        return Err("Field has no empty cells below the clear line".to_owned());
    }
    if need > 32 {
        return Err(format!("Too many pieces needed ({need}); at most 32 are supported"));
    }
    let shortest = patterns.iter().map(Pattern::len).min().unwrap_or(0);
    if shortest < need {
        return Err(format!("Should specify equal to or more than {need} pieces: CurrentPieces={shortest}"));
    }
    let longest = patterns.iter().map(Pattern::len).max().unwrap_or(0);
    let pop = if use_hold && need < longest { need + 1 } else { need };
    Ok((need, pop))
}

pub fn run(request: &PathRequest) -> Result<PathResult, String> {
    let start = Instant::now();
    let (need, pop) = piece_counts(request.field, &request.patterns, request.use_hold)?;

    let sequences = Sequences::new(request.patterns.clone(), pop);
    let counters = CounterFilter::new(sequences.maximal_counters());
    let packer = Packer::new(request.field);
    let ctx = BuildContext {
        field: request.field,
        movement: request.movement,
        sequences: &sequences,
        use_hold: request.use_hold,
        line_clear: true,
    };

    let lut = request.lut.filter(|l| l.pieces == need && l.applies(request.field, request.movement));
    if let Some(lut) = lut {
        lut.check_packer(&packer)?;
        let found: Vec<Option<Solution>> = lut
            .sets(&counters)
            .map_init(Builder::new, |builder, set| {
                let pieces: Vec<&PackPiece> = set.iter().map(|&i| &packer.pieces[i as usize]).collect();
                builder.find_order(&ctx, &pieces).map(|order| Solution { operations: operations(request.field, &pieces, &order) })
            })
            .collect();
        let candidates = found.len();
        let mut solutions: Vec<Solution> = found.into_iter().flatten().collect();
        solutions.sort();
        return Ok(PathResult {
            solutions,
            stats: PathStats { need_pieces: need, pop_count: pop, candidates, search_time: start.elapsed(), used_lut: true },
        });
    }

    let tasks = packer.split(&counters, rayon::current_num_threads() * 32);
    let results: Vec<(usize, Vec<Solution>)> = tasks
        .par_iter()
        .map_init(Builder::new, |builder, task| {
            let mut candidates = 0;
            let mut found = Vec::new();
            packer.search(task, &counters, &mut |chosen| {
                candidates += 1;
                let pieces: Vec<&PackPiece> = chosen.iter().map(|&i| &packer.pieces[i as usize]).collect();
                if let Some(order) = builder.find_order(&ctx, &pieces) {
                    found.push(Solution { operations: operations(request.field, &pieces, &order) });
                }
            });
            (candidates, found)
        })
        .collect();

    let candidates = results.iter().map(|(c, _)| c).sum();
    let mut solutions: Vec<Solution> = results.into_iter().flat_map(|(_, s)| s).collect();
    solutions.sort();

    Ok(PathResult {
        solutions,
        stats: PathStats { need_pieces: need, pop_count: pop, candidates, search_time: start.elapsed(), used_lut: false },
    })
}
