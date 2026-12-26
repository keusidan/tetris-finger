//! Quick sorting of piece orders by whether a 4-row perfect clear of the empty field exists
//! (hold, SRS, soft drop, the whole order known). Two checks, each wrong in one direction only:
//!
//! * A solution is looked for with a small choice of piece sets and only the most promising fields
//!   at every step. What it finds is a real solution, so every order without one is among the rest.
//! * For the rest, the order of the first six pieces is forgotten: which pieces were placed and which
//!   one is held has to fit the order of the last four. The table of these fits comes from every
//!   piece set, so an order that does not fit has no solution, and every order with one fits.
//!
//! Both need the piece sets and the table in `rough.bin`, made by `lut rough` for the pieces that
//! can come one after the other from 7-piece bags.

use crate::buildup::{BuildContext, Builder};
use crate::field::{FieldDef, Grid};
use crate::kicks::RotationSystem;
use crate::lut::Lut;
use crate::pack::{PackPiece, Packer};
use crate::pattern::{CounterFilter, NO_STATE, SeqDfa, Sequences, parse_patterns};
use crate::percent::{Bits, StackGraph};
use crate::reach::{DropType, Movement};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::io::{Read, Write};

const MAGIC: &[u8; 8] = b"TFROUGH\x01";
static DATA: &[u8] = include_bytes!("rough.bin");

const PIECES: usize = 10;
/// Pieces placed before the last four.
const FIRST: usize = PIECES - 4;
/// Stands for "no piece" after the end of an order that is all placed.
const NOTHING: usize = 7;
/// Fields kept at every step of the quick search.
const KEPT: usize = 100;
/// Piece sets of `rough.bin` for every choice of ten pieces.
pub const SETS: usize = 20;

/// A piece in hold and ten more, from anywhere in a row of bags.
const WINDOWS: [&str; 7] = ["*,*p7,*p3", "*,*,*p7,*p2", "*,*p2,*p7,*", "*,*p3,*p7", "*,*p4,*p6", "*,*p5,*p5", "*,*p6,*p4"];

/// The orders of the last four pieces that work: `[first][second]`, bit `third * 8 + fourth`.
type Four = [[u64; 7]; 7];
/// Field and held piece.
type State = (u32, u8);

fn windows() -> CounterFilter {
    let patterns = parse_patterns(WINDOWS).expect("the patterns are right");
    CounterFilter::new(Sequences::new(patterns, PIECES + 1).maximal_counters())
}

/// Pieces as one number, so that adding a piece is an addition.
fn one(piece: u8) -> u32 {
    1 << (3 * piece)
}

/// What the last pieces need, worked out from the end, for every field after 6 pieces and more.
struct Ends<'a> {
    graph: &'a StackGraph,
    /// Fields by the number of pieces placed.
    layers: Vec<Vec<u32>>,
    /// Place of every field in its layer.
    at: Vec<u32>,
    /// The last three by held piece and next piece.
    three: Vec<[[u64; 7]; 7]>,
}

impl<'a> Ends<'a> {
    fn new(graph: &'a StackGraph) -> Ends<'a> {
        let mut at = vec![u32::MAX; graph.grids.len()];
        at[graph.start as usize] = 0;
        let mut layers = vec![vec![graph.start]];
        for _ in 0..PIECES {
            let mut next = Vec::new();
            for to in layers[layers.len() - 1].iter().flat_map(|&n| (0..7).flat_map(move |p| graph.moves(n, p))) {
                if at[*to as usize] == u32::MAX {
                    at[*to as usize] = next.len() as u32;
                    next.push(*to);
                }
            }
            layers.push(next);
        }
        let place = |n: &u32| at[*n as usize] as usize;
        let one: Vec<[u8; 7]> = layers[9]
            .par_iter()
            .map(|&n| {
                let fits: Vec<bool> = (0..7).map(|p| !graph.moves(n, p).is_empty()).collect();
                std::array::from_fn(|held| (0..=NOTHING).map(|p| ((fits[held] || p != NOTHING && fits[p]) as u8) << p).sum())
            })
            .collect();
        let two: Vec<[u64; 7]> = layers[8]
            .par_iter()
            .map(|&n| {
                std::array::from_fn(|held| {
                    (0..7).fold(0, |bits, p| {
                        let placed = graph.moves(n, p as u8).iter().map(|to| one[place(to)][held]);
                        let swapped = graph.moves(n, held as u8).iter().map(|to| one[place(to)][p]);
                        bits | (placed.chain(swapped).fold(0, |a, b| a | b) as u64) << (8 * p)
                    })
                })
            })
            .collect();
        let three = layers[7]
            .par_iter()
            .map(|&n| {
                std::array::from_fn(|held| {
                    std::array::from_fn(|p| {
                        let placed = graph.moves(n, p as u8).iter().map(|to| two[place(to)][held]);
                        let swapped = graph.moves(n, held as u8).iter().map(|to| two[place(to)][p]);
                        placed.chain(swapped).fold(0, |a, b| a | b)
                    })
                })
            })
            .collect();
        Ends { graph, layers, at, three }
    }

    /// The last four from a field after six pieces, by held piece.
    fn four(&self, node: u32) -> [Four; 7] {
        std::array::from_fn(|held| {
            std::array::from_fn(|p| {
                let mut out = [0; 7];
                let mut add = |piece: u8, held: usize| {
                    for &to in self.graph.moves(node, piece) {
                        let bits = &self.three[self.at[to as usize] as usize][held];
                        out.iter_mut().zip(bits).for_each(|(a, b)| *a |= b);
                    }
                };
                add(p as u8, held);
                add(held as u8, p);
                out
            })
        })
    }
}

/// The states after `piece` came: it is placed, or the held piece is.
fn step(graph: &StackGraph, states: &[State], piece: u8) -> Vec<State> {
    let mut out = Vec::new();
    for &(node, held) in states {
        out.extend(graph.moves(node, piece).iter().map(|&to| (to, held)));
        if held != piece {
            out.extend(graph.moves(node, held).iter().map(|&to| (to, piece)));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The quick search over a few piece sets.
struct Search<'a> {
    ends: Ends<'a>,
    four: Vec<[Four; 7]>,
    /// How many ends a state has on average with best play, by layer, field and held piece.
    score: Vec<Vec<[u32; 7]>>,
}

impl<'a> Search<'a> {
    fn new(graph: &'a StackGraph) -> Search<'a> {
        let ends = Ends::new(graph);
        let four: Vec<[Four; 7]> = ends.layers[FIRST].par_iter().map(|&n| ends.four(n)).collect();
        let mut score = vec![four.par_iter().map(|t| t.map(|t| t.iter().flatten().map(|w| w.count_ones() * 100).sum())).collect::<Vec<[u32; 7]>>()];
        for layer in (0..FIRST).rev() {
            let up = &score[score.len() - 1];
            let best = |node: u32, piece: u8, held: usize| graph.moves(node, piece).iter().map(|&to| up[ends.at[to as usize] as usize][held]).max().unwrap_or(0);
            let here = ends.layers[layer]
                .par_iter()
                .map(|&n| std::array::from_fn(|held| (0..7).map(|p| best(n, p, held).max(best(n, held as u8, p as usize))).sum::<u32>() / 7))
                .collect();
            score.push(here);
        }
        score.reverse();
        Search { ends, four, score }
    }

    /// The best states after one more piece; `layer` counts it.
    fn step(&self, states: &[State], piece: u8, layer: usize) -> Vec<State> {
        let score = |&(node, held): &State| self.score[layer][self.ends.at[node as usize] as usize][held as usize];
        let mut out: Vec<(u32, State)> = step(self.ends.graph, states, piece).iter().map(|s| (score(s), *s)).filter(|s| s.0 > 0).collect();
        if out.len() > KEPT {
            out.select_nth_unstable_by(KEPT, |a, b| b.cmp(a));
            out.truncate(KEPT);
        }
        out.sort_unstable_by(|a, b| b.cmp(a));
        out.into_iter().map(|s| s.1).collect()
    }

    /// Takes the ends that work after `piece`, the last of the first six, out of `want`; true when none is left.
    fn finish(&self, states: &[State], piece: u8, want: &mut Four) -> bool {
        let graph = self.ends.graph;
        let mut take = |to: u32, held: u8| {
            let ends = &self.four[self.ends.at[to as usize] as usize][held as usize];
            let mut rest = 0;
            for (want, ends) in want.iter_mut().flatten().zip(ends.iter().flatten()) {
                *want &= !ends;
                rest |= *want;
            }
            rest == 0
        };
        states.iter().any(|&(node, held)| graph.moves(node, piece).iter().any(|&to| take(to, held)) || held != piece && graph.moves(node, held).iter().any(|&to| take(to, piece)))
    }
}

/// What `rough.bin` holds.
struct Data {
    /// Packer indices of the chosen piece sets.
    sets: Vec<u16>,
    /// By the first six placed pieces and the held one: the last four that some solution has.
    fits: FxHashMap<(u32, u8), Four>,
}

impl Data {
    fn read(bytes: &[u8]) -> Result<Data, String> {
        let damaged = || "The data of the rough check is damaged".to_owned();
        let mut body = Vec::new();
        GzDecoder::new(bytes.strip_prefix(MAGIC).ok_or_else(damaged)?).read_to_end(&mut body).map_err(|_| damaged())?;
        let (count, rest) = body.split_first_chunk::<4>().ok_or_else(damaged)?;
        let (sets, rest) = rest.split_at_checked(u32::from_le_bytes(*count) as usize * 2).ok_or_else(damaged)?;
        let sets = sets.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        let (entries, rest) = rest.as_chunks::<{ 5 + 49 * 7 }>();
        if !rest.is_empty() {
            return Err(damaged());
        }
        let word = |b: &[u8]| b.iter().rev().fold(0, |a, &b| a << 8 | b as u64);
        let four = |b: &[u8]| std::array::from_fn(|i| std::array::from_fn(|k| word(&b[(i * 7 + k) * 7..][..7])));
        let fits = entries.iter().map(|e| ((word(&e[..4]) as u32, e[4]), four(&e[5..]))).collect();
        Ok(Data { sets, fits })
    }

    fn write(&self) -> Vec<u8> {
        let mut gz = GzEncoder::new(MAGIC.to_vec(), Compression::best());
        let mut put = |b: &[u8]| gz.write_all(b).expect("writing to memory");
        put(&(self.sets.len() as u32).to_le_bytes());
        self.sets.iter().for_each(|s| put(&s.to_le_bytes()));
        let mut keys: Vec<_> = self.fits.keys().collect();
        keys.sort_unstable();
        for key in keys {
            put(&key.0.to_le_bytes());
            put(&[key.1]);
            self.fits[key].iter().flatten().for_each(|w| put(&w.to_le_bytes()[..7]));
        }
        gz.finish().expect("writing to memory")
    }
}

/// Which orders have no solution, as far as the two checks can tell; bits over the automaton's leaves.
pub struct Sorted {
    /// No solution was found: every order without one is in here.
    pub not_found: Bits,
    /// Of these, the orders that cannot have one.
    pub none: Bits,
}

/// The orders of the last four pieces below `state`: first, second and bit of a [`Four`], in the order of the leaves.
fn last_four(dfa: &SeqDfa, state: u32) -> Vec<(u8, u8, u8)> {
    let next = |q: u32| dfa.next[q as usize].into_iter().enumerate().filter(|n| n.1 != NO_STATE);
    let mut out = Vec::new();
    for (a, q) in next(state) {
        for (b, q) in next(q) {
            for (c, q) in next(q) {
                if dfa.is_leaf(q) {
                    out.push((a as u8, b as u8, (c * 8 + NOTHING) as u8));
                }
                out.extend(next(q).map(|(d, _)| (a as u8, b as u8, (c * 8 + d) as u8)));
            }
        }
    }
    out
}

/// Sorts the orders of `dfa`, ten or eleven pieces each. The first piece may be held from the start.
pub fn sort(dfa: &SeqDfa, counters: &CounterFilter) -> Result<Sorted, String> {
    let windows = windows();
    if !counters.maximal().iter().all(|&c| windows.allows(c)) {
        return Err("The rough check only knows pieces that can come one after the other from 7-piece bags".to_owned());
    }
    let field = FieldDef { height: 4, grid: 0 };
    let data = Data::read(DATA)?;
    let graph = stack(&field, data.sets.as_chunks::<PIECES>().0)?;
    let search = Search::new(&graph);

    // Automaton states after three pieces, with their pieces and first leaf.
    let mut starts: Vec<(Vec<u8>, u32, u64)> = vec![(Vec::new(), 0, 0)];
    for _ in 0..3 {
        starts = starts.iter().flat_map(|(pieces, q, at)| children(dfa, *q, *at).map(|(p, q, at)| ([&pieces[..], &[p]].concat(), q, at))).collect();
    }
    let found: Vec<(Vec<u64>, Vec<u64>)> = starts
        .into_par_iter()
        .with_max_len(1)
        .map(|(pieces, q, at)| {
            let mut run = Run { dfa, data: &data, search: &search, ends: FxHashMap::default(), not_found: Vec::new(), none: Vec::new() };
            let states = search.step(&[(graph.start, pieces[0])], pieces[1], 1);
            let states = search.step(&states, pieces[2], 2);
            run.go(&mut pieces.clone(), &states, q, at);
            (run.not_found, run.none)
        })
        .collect();
    let mut out = Sorted { not_found: Bits::zeros(dfa.count[0]), none: Bits::zeros(dfa.count[0]) };
    for (not_found, none) in found {
        not_found.into_iter().for_each(|i| out.not_found.set_range(i, 1));
        none.into_iter().for_each(|i| out.none.set_range(i, 1));
    }
    Ok(out)
}

fn children(dfa: &SeqDfa, q: u32, mut at: u64) -> impl Iterator<Item = (u8, u32, u64)> + '_ {
    dfa.next[q as usize].iter().enumerate().filter(|n| *n.1 != NO_STATE).map(move |(p, &to)| {
        let here = at;
        at += dfa.count[to as usize];
        (p as u8, to, here)
    })
}

struct Run<'a> {
    dfa: &'a SeqDfa,
    data: &'a Data,
    search: &'a Search<'a>,
    ends: FxHashMap<u32, Vec<(u8, u8, u8)>>,
    not_found: Vec<u64>,
    none: Vec<u64>,
}

impl Run<'_> {
    /// `pieces` came so far and led to `states`; `q` is the automaton state after them, `at` its first leaf.
    fn go(&mut self, pieces: &mut Vec<u8>, states: &[State], q: u32, at: u64) {
        let dfa = self.dfa;
        for (piece, to, at) in children(dfa, q, at) {
            pieces.push(piece);
            if pieces.len() <= FIRST {
                let states = self.search.step(states, piece, pieces.len() - 1);
                self.go(pieces, &states, to, at);
            } else {
                let ends = self.ends.entry(to).or_insert_with(|| last_four(dfa, to));
                let mut want = [[0; 7]; 7];
                ends.iter().for_each(|&(a, b, bit)| want[a as usize][b as usize] |= 1 << bit);
                if !self.search.finish(states, piece, &mut want) {
                    let fits = fits(self.data, pieces);
                    for (i, &(a, b, bit)) in ends.iter().enumerate() {
                        let is_in = |four: &Four| four[a as usize][b as usize] >> bit & 1 != 0;
                        if is_in(&want) {
                            self.not_found.push(at + i as u64);
                            if !is_in(&fits) {
                                self.none.push(at + i as u64);
                            }
                        }
                    }
                }
            }
            pieces.pop();
        }
    }
}

/// The last four pieces that fit after the first seven, whatever the order of these.
fn fits(data: &Data, pieces: &[u8]) -> Four {
    let all: u32 = pieces.iter().map(|&p| one(p)).sum();
    let mut out = [[0; 7]; 7];
    for held in (0..7).filter(|h| pieces.contains(h)) {
        if let Some(four) = data.fits.get(&(all - one(held), held)) {
            out.iter_mut().flatten().zip(four.iter().flatten()).for_each(|(a, b)| *a |= b);
        }
    }
    out
}

/// The moves of `sets` on `field`.
fn stack(field: &FieldDef, sets: &[[u16; PIECES]]) -> Result<StackGraph, String> {
    let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop)?;
    let packer = Packer::new(field);
    if sets.iter().flatten().any(|&i| i as usize >= packer.pieces.len()) {
        return Err("The data of the rough check is from another version".to_owned());
    }
    let none = Sequences::new(Vec::new(), 0);
    let ctx = BuildContext { field, movement: &movement, sequences: &none, use_hold: false, line_clear: true };
    let parts: Vec<(usize, Vec<(Grid, u8, Grid)>)> = sets
        .par_chunks(1024)
        .map_init(Builder::new, |builder, sets| {
            let mut edges = Vec::new();
            for set in sets {
                let pieces: Vec<&PackPiece> = set.iter().map(|&i| &packer.pieces[i as usize]).collect();
                builder.stack_graph(&ctx, &pieces, &mut |from, p, to| edges.push((from, p.piece as u8, to)));
            }
            edges.sort_unstable();
            edges.dedup();
            (sets.len(), edges)
        })
        .collect();
    Ok(StackGraph::from_parts(field, parts))
}

/// Makes `rough.bin` from the table of all piece sets: `per` sets for every choice of ten pieces.
pub fn build(lut: &Lut, per: usize, log: &(dyn Fn(String) + Sync)) -> Result<Vec<u8>, String> {
    let field = FieldDef { height: 4, grid: 0 };
    let movement = Movement::new(RotationSystem::srs(), DropType::Softdrop)?;
    if !lut.applies(&field, &movement) {
        return Err("The rough check needs the table of the empty 4-row field".to_owned());
    }
    let packer = Packer::new(&field);
    lut.check_packer(&packer)?;
    let counters = windows();
    // Any choice will do; mixing the numbers spreads it over the table.
    let mix = |set: &[u16]| set.iter().fold(7u64, |h, &i| (h ^ i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29));
    let mut by: FxHashMap<u32, Vec<(u64, &[u16])>> = FxHashMap::default();
    for set in lut.sets(&counters).collect::<Vec<_>>() {
        by.entry(set.iter().map(|&i| one(packer.pieces[i as usize].piece as u8)).sum()).or_default().push((mix(set), set));
    }
    let mut chosen: Vec<&[u16]> = Vec::new();
    for sets in by.values_mut() {
        sets.sort_unstable();
        chosen.extend(sets.iter().take(per).map(|s| s.1));
    }
    chosen.sort_unstable();
    log(format!("{} choices of ten pieces, {} sets kept", by.len(), chosen.len()));
    drop(by);

    let graph = StackGraph::build(&field, &movement, &counters, Some(lut))?;
    let ends = Ends::new(&graph);
    log(format!("{} fields", graph.grids.len()));
    // The pieces that lead to each field, layer by layer.
    let mut used: Vec<Vec<u32>> = vec![vec![0]];
    for layer in 0..FIRST {
        let mut next: Vec<Vec<u32>> = vec![Vec::new(); ends.layers[layer + 1].len()];
        for (&node, used) in ends.layers[layer].iter().zip(&used) {
            for piece in 0..7 {
                for &to in graph.moves(node, piece) {
                    let list = &mut next[ends.at[to as usize] as usize];
                    for pieces in used.iter().map(|u| u + one(piece)) {
                        if !list.contains(&pieces) {
                            list.push(pieces);
                        }
                    }
                }
            }
        }
        used = next;
    }
    let mut fits: FxHashMap<(u32, u8), Four> = FxHashMap::default();
    for (&node, used) in ends.layers[FIRST].iter().zip(&used) {
        let four = ends.four(node);
        for &pieces in used {
            for (held, four) in four.iter().enumerate() {
                let entry = fits.entry((pieces, held as u8)).or_insert([[0; 7]; 7]);
                entry.iter_mut().flatten().zip(four.iter().flatten()).for_each(|(a, b)| *a |= b);
            }
        }
    }
    fits.retain(|_, four| four.iter().flatten().any(|&w| w != 0));
    log(format!("{} entries for the last four pieces", fits.len()));
    Ok(Data { sets: chosen.concat(), fits }.write())
}
