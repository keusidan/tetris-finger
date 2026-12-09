//! `path --specified-only no`: which sequences a solution covers when the sequences
//! reachable by hold from the given patterns count too (solution-finder's `ValidPiecesPool`).

use crate::percent::Bits;
use crate::piece::Piece;
use rustc_hash::{FxHashMap, FxHashSet};

pub type Seq = Vec<u8>;

fn key(seq: &[u8]) -> u64 {
    seq.iter().fold(0u64, |acc, &p| acc << 4 | (p as u64 + 1))
}

/// Orders in which `blocks[..to_depth]` can come out of the hold (the first `to_depth` pieces
/// are drawn; with `to_depth < blocks.len()` one more piece may replace the held one).
pub fn forward_blocks(blocks: &[u8], to_depth: usize) -> Vec<Seq> {
    if to_depth == 0 {
        return Vec::new();
    }
    if blocks.len() == 1 {
        return vec![vec![blocks[0]]];
    }
    let mut c: Vec<Seq> = vec![vec![blocks[0], blocks[1]], vec![blocks[1], blocks[0]]];
    for &piece in blocks.iter().take(to_depth).skip(2) {
        for i in 0..c.len() {
            let mut held = c[i].clone();
            let n = c[i].len();
            c[i].insert(n - 1, piece);
            held.push(piece);
            c.push(held);
        }
    }
    if to_depth < blocks.len() {
        let piece = blocks[to_depth];
        for i in 0..c.len() {
            let kept = c[i].clone();
            let n = c[i].len();
            c[i][n - 1] = piece;
            c.push(kept);
        }
    }
    c
}

/// Input orders (as indexes into the output order, `-1` = a piece nobody asked for) that the hold
/// can turn into an output of `to_depth` pieces.
fn reverse_indexes(to_depth: usize, from_depth: usize) -> Vec<Vec<i32>> {
    if to_depth == 0 {
        return vec![vec![-1; from_depth]];
    }
    #[derive(Clone)]
    struct Order {
        blocks: Vec<i32>,
        stock: usize,
    }
    let stock = |o: &mut Order, n: i32| {
        o.blocks.insert(o.stock, n);
        o.stock = o.blocks.len();
    };
    let mut candidates = vec![Order { blocks: Vec::new(), stock: 0 }];
    for depth in 0..from_depth {
        let number = if depth < to_depth { depth as i32 } else { -1 };
        if depth < from_depth - 1 {
            for i in 0..candidates.len() {
                let mut held = candidates[i].clone();
                candidates[i].blocks.push(number);
                stock(&mut held, number);
                candidates.push(held);
            }
        } else {
            for o in &mut candidates {
                stock(o, number);
            }
        }
    }
    candidates.into_iter().map(|o| o.blocks).collect()
}

pub struct HoldUniverse {
    use_hold: bool,
    need: usize,
    reduced: bool,
    valid: FxHashSet<u64>,
    /// Every sequence that may be reported, with its index in the bitsets.
    all: FxHashMap<u64, u32>,
    reverse: Vec<Vec<i32>>,
}

impl HoldUniverse {
    /// `sequences`: every sequence of the patterns; `need`: pieces the field takes.
    pub fn new(sequences: &[Vec<Piece>], need: usize, use_hold: bool) -> HoldUniverse {
        let seqs: Vec<Seq> = sequences.iter().map(|s| s.iter().map(|p| p.index() as u8).collect()).collect();
        let depth = seqs.iter().map(Vec::len).max().unwrap_or(0);
        let reduced = use_hold && need < depth;
        let with_hold = |d: usize| -> FxHashSet<Seq> {
            let mut out = FxHashSet::default();
            for s in &seqs {
                let d = d.min(s.len());
                for mut o in forward_blocks(s, d) {
                    o.truncate(d);
                    out.insert(o);
                }
            }
            out
        };
        let prefixed = |d: usize| -> FxHashSet<Seq> { seqs.iter().map(|s| s[..d.min(s.len())].to_vec()).collect() };
        let all_pieces: FxHashSet<Seq> = if use_hold {
            with_hold(if need < depth { need + 1 } else { need })
        } else if need < depth {
            prefixed(need)
        } else {
            seqs.iter().cloned().collect()
        };
        let valid: FxHashSet<Seq> = if reduced { with_hold(need) } else { all_pieces.clone() };
        let mut ordered: Vec<&Seq> = all_pieces.iter().collect();
        ordered.sort();
        let all = ordered.iter().enumerate().map(|(i, s)| (key(s), i as u32)).collect();
        let reverse = if reduced {
            reverse_indexes(need, need + 1)
        } else if use_hold {
            reverse_indexes(need, need)
        } else {
            Vec::new()
        };
        HoldUniverse { use_hold, need, reduced, valid: valid.iter().map(|s| key(s)).collect(), all, reverse }
    }

    pub fn len(&self) -> u64 {
        self.all.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Sequences covered by a solution that can be stacked in each of `orders` (hold ignored).
    pub fn covered(&self, orders: &FxHashSet<Seq>) -> Bits {
        let mut bits = Bits::zeros(self.len());
        self.for_each_covered(orders, |seq| {
            if let Some(&i) = self.all.get(&key(seq)) {
                bits.words[(i / 64) as usize] |= 1 << (i % 64);
            }
        });
        bits
    }

    /// The same sequences as [`covered`](Self::covered), listed (solution-finder's `piecesPattern`).
    pub fn covered_sequences(&self, orders: &FxHashSet<Seq>) -> FxHashSet<Seq> {
        let mut out = FxHashSet::default();
        self.for_each_covered(orders, |seq| {
            if self.all.contains_key(&key(seq)) {
                out.insert(seq.to_vec());
            }
        });
        out
    }

    /// Whether `order` is one of the stack orders that count (solution-finder's `validPieces`).
    pub fn is_valid(&self, order: &[u8]) -> bool {
        self.valid.contains(&key(order))
    }

    fn for_each_covered(&self, orders: &FxHashSet<Seq>, mut set: impl FnMut(&[u8])) {
        for order in orders {
            if !self.is_valid(order) {
                continue;
            }
            if !self.use_hold {
                set(order);
                continue;
            }
            for indexes in &self.reverse {
                let mut seq: Seq = indexes.iter().map(|&i| if i < 0 { u8::MAX } else { order[i as usize] }).collect();
                match seq.iter().position(|&p| p == u8::MAX) {
                    None => set(&seq),
                    Some(null) => {
                        for piece in 0..7 {
                            seq[null] = piece;
                            set(&seq);
                        }
                    }
                }
            }
        }
        let _ = (self.need, self.reduced);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_two_pieces_swap() {
        assert_eq!(forward_blocks(&[1, 2], 2), vec![vec![1, 2], vec![2, 1]]);
    }

    #[test]
    fn forward_three_pieces() {
        let mut got = forward_blocks(&[1, 2, 3], 3);
        got.sort();
        assert_eq!(got, vec![vec![1, 2, 3], vec![1, 3, 2], vec![2, 1, 3], vec![2, 3, 1]]);
    }

    #[test]
    fn reverse_of_one_piece_without_spare() {
        assert_eq!(reverse_indexes(1, 1), vec![vec![0]]);
    }
}
