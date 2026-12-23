//! `util seq` on numbers: the same lines in the same order as writing out every sequence through
//! every hold order one after the other, for lines of up to 32 pieces.
//!
//! A line is a number with four bits per piece. The input sequences are cut into parts that run in
//! parallel; a part drops its own repeats, then tables split by a hash of the line drop the lines
//! that came earlier.

use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::io::{self, Write};
use tetris_finger::piece::Piece;

/// Digit of a piece nobody asked for (`*`).
const ANY: u8 = 8;
const SHARDS: usize = 64;
/// Lines one part works out (at least one input sequence).
const PART: usize = 1 << 18;

pub trait Code: Copy + Eq + std::hash::Hash + Send + Sync + Default {
    const PIECES: usize;
    fn digit(value: u8, at: usize) -> Self;
    fn or(self, other: Self) -> Self;
    fn at(self, at: usize) -> u8;
    fn shard(self) -> usize;
}

fn shard_of(x: u64) -> usize {
    (x.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) as usize % SHARDS
}

macro_rules! code {
    ($t:ty, $fold:expr) => {
        impl Code for $t {
            const PIECES: usize = <$t>::BITS as usize / 4;
            #[inline]
            fn digit(value: u8, at: usize) -> $t {
                (value as $t) << (4 * at)
            }
            #[inline]
            fn or(self, other: $t) -> $t {
                self | other
            }
            #[inline]
            fn at(self, at: usize) -> u8 {
                (self >> (4 * at)) as u8 & 15
            }
            #[inline]
            fn shard(self) -> usize {
                shard_of($fold(self))
            }
        }
    };
}
code!(u64, |x: u64| x);
code!(u128, |x: u128| x as u64 ^ (x >> 64) as u64);

/// Lines written so far, over all patterns.
pub struct Seen<C>(Vec<FxHashSet<C>>);

impl<C> Default for Seen<C> {
    fn default() -> Seen<C> {
        Seen((0..SHARDS).map(|_| FxHashSet::default()).collect())
    }
}

/// One pattern's work.
pub struct Job<'a, F: Fn(&str) -> bool + Sync> {
    /// Options of each element, in order; a sequence is one option of each.
    pub elements: &'a [Vec<Vec<Piece>>],
    /// What each line is made of: indexes into the sequence, `-1` = any piece.
    pub orders: &'a [Vec<i32>],
    /// Lines to keep (`*` stands for any piece).
    pub keep: F,
    /// Write a line for every piece `*` can be.
    pub each_piece: bool,
    pub distinct: bool,
}

/// A line of `len` pieces; digits are piece indexes + 1 so that a shorter line is another number.
fn text<C: Code>(code: C, len: usize, out: &mut String) {
    for i in 0..len {
        let d = code.at(i);
        out.push(if d == ANY { '*' } else { Piece::from_index(d as usize - 1).name() });
    }
}

impl<F: Fn(&str) -> bool + Sync> Job<'_, F> {
    pub fn run<C: Code>(&self, seen: &mut Seen<C>, out: &mut impl Write) -> io::Result<()> {
        let sequences: usize = self.elements.iter().map(Vec::len).product();
        if sequences == 0 || self.orders.is_empty() {
            return Ok(());
        }
        let per_part = (PART / self.orders.len()).max(1);
        let parts = sequences.div_ceil(per_part);
        // Only one group of parts is in memory at a time.
        let group = rayon::current_num_threads() * 8;
        for from in (0..parts).step_by(group) {
            let lines: Vec<Vec<(C, u8)>> = (from..parts.min(from + group))
                .into_par_iter()
                .with_max_len(1)
                .map(|k| self.part(k * per_part, sequences.min((k + 1) * per_part)))
                .collect();
            let blocks: Vec<String> = if self.distinct {
                let split: Vec<Vec<Vec<(C, u32)>>> = lines
                    .par_iter()
                    .with_max_len(1)
                    .map(|lines| {
                        let mut to = vec![Vec::new(); SHARDS];
                        for (i, &(c, _)) in lines.iter().enumerate() {
                            to[c.shard()].push((c, i as u32));
                        }
                        to
                    })
                    .collect();
                // Which lines of each part are new, shard by shard.
                let new: Vec<Vec<Vec<u32>>> = seen
                    .0
                    .par_iter_mut()
                    .enumerate()
                    .with_max_len(1)
                    .map(|(s, seen)| split.iter().map(|part| part[s].iter().filter(|&&(c, _)| seen.insert(c)).map(|&(_, i)| i).collect()).collect())
                    .collect();
                lines
                    .par_iter()
                    .enumerate()
                    .with_max_len(1)
                    .map(|(k, lines)| {
                        let mut is_new = vec![false; lines.len()];
                        new.iter().flat_map(|shard| &shard[k]).for_each(|&i| is_new[i as usize] = true);
                        self.write(lines.iter().zip(is_new).filter(|(_, n)| *n).map(|(l, _)| *l))
                    })
                    .collect()
            } else {
                lines.par_iter().with_max_len(1).map(|lines| self.write(lines.iter().copied())).collect()
            };
            for block in blocks {
                out.write_all(block.as_bytes())?;
            }
        }
        Ok(())
    }

    fn write<C: Code>(&self, lines: impl Iterator<Item = (C, u8)>) -> String {
        let mut out = String::new();
        for (code, len) in lines {
            let start = out.len();
            text(code, len as usize, &mut out);
            // With `each_piece` the lines were looked at before the pieces were filled in.
            if self.each_piece || (self.keep)(&out[start..]) {
                out.push('\n');
            } else {
                out.truncate(start);
            }
        }
        out
    }

    /// Lines of the input sequences `from..to`, without repeats among them (when asked for).
    fn part<C: Code>(&self, from: usize, to: usize) -> Vec<(C, u8)> {
        let n = self.elements.len();
        let count = self.orders.len();
        // Where each piece of the sequence goes in each line (one table more for every time a line
        // takes the same piece again).
        let depth: usize = self.elements.iter().map(|e| e[0].len()).sum();
        let mut places: Vec<Vec<Vec<Option<u8>>>> = vec![Vec::new(); depth];
        let mut fixed: Vec<C> = vec![C::default(); count];
        for (o, order) in self.orders.iter().enumerate() {
            for (at, &i) in order.iter().enumerate() {
                if i < 0 {
                    fixed[o] = fixed[o].or(C::digit(ANY, at));
                } else {
                    let tables = &mut places[i as usize];
                    let free = tables.iter().position(|t| t[o].is_none()).unwrap_or_else(|| {
                        tables.push(vec![None; count]);
                        tables.len() - 1
                    });
                    tables[free][o] = Some(at as u8);
                }
            }
        }
        let first: Vec<usize> = self.elements.iter().scan(0, |at, e| Some(std::mem::replace(at, *at + e[0].len()))).collect();
        // Lines with the pieces of the first `e` elements filled in.
        let mut filled: Vec<Vec<C>> = vec![fixed; n + 1];
        let mut now: Vec<usize> = vec![usize::MAX; n];
        let mut out: Vec<(C, u8)> = Vec::new();
        let mut own: FxHashSet<(C, u8)> = FxHashSet::default();
        for index in from..to {
            let mut rest = index;
            let mut choice = vec![0; n];
            for e in (0..n).rev() {
                choice[e] = rest % self.elements[e].len();
                rest /= self.elements[e].len();
            }
            let changed = (0..n).find(|&e| choice[e] != now[e]).unwrap_or(n);
            for e in changed..n {
                let (before, after) = filled.split_at_mut(e + 1);
                after[0].copy_from_slice(&before[e]);
                for (i, piece) in self.elements[e][choice[e]].iter().enumerate() {
                    let digit = piece.index() as u8 + 1;
                    for table in &places[first[e] + i] {
                        for (line, place) in after[0].iter_mut().zip(table) {
                            *line = line.or(place.map_or(C::default(), |at| C::digit(digit, at as usize)));
                        }
                    }
                }
            }
            now = choice;
            for (&code, order) in filled[n].iter().zip(self.orders) {
                let line = (code, order.len() as u8);
                if !self.distinct || own.insert(line) {
                    out.push(line);
                }
            }
        }
        if self.each_piece { self.fill_in(&out) } else { out }
    }

    /// Every line that `*` can stand for, for the lines to keep.
    fn fill_in<C: Code>(&self, lines: &[(C, u8)]) -> Vec<(C, u8)> {
        let mut out = Vec::new();
        let mut name = String::new();
        for &(code, len) in lines {
            name.clear();
            text(code, len as usize, &mut name);
            if !(self.keep)(&name) {
                continue;
            }
            let mut all = vec![C::default()];
            for at in 0..len as usize {
                let d = code.at(at);
                all = if d == ANY {
                    all.iter().flat_map(|&c| (1..=7).map(move |q| c.or(C::digit(q, at)))).collect()
                } else {
                    all.into_iter().map(|c| c.or(C::digit(d, at))).collect()
                };
            }
            out.extend(all.into_iter().map(|c| (c, len)));
        }
        out
    }
}
