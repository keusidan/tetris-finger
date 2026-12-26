//! Piece sequence patterns (solution-finder syntax).
//!
//! Supported syntax per line: piece letters (`TIJLOSZ`), `*` (any one piece),
//! `*pN` / `*!`, `[TIJ]`, `[^TI]`, `[TIJ]pN`, `[TIJ]!`. Spaces and commas are ignored.
//!
//! A pattern is never expanded into a list of sequences: it is walked as a small
//! automaton (`SeqState`), so `*p7*p7` costs nothing to represent.

use crate::piece::Piece;
use rustc_hash::FxHashSet;

pub const ALL_PIECES: u8 = 0b111_1111;

/// Draw `count` distinct pieces (in any order) from `set`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Element {
    pub set: u8,
    pub count: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub source: String,
    pub elements: Vec<Element>,
}

impl Pattern {
    pub fn len(&self) -> usize {
        self.elements.iter().map(|e| e.count as usize).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.elements.is_empty()
    }

    pub fn parse(source: &str) -> Result<Pattern, String> {
        let chars: Vec<char> = source.chars().collect();
        let mut i = 0;
        let mut elements = Vec::new();

        let skip = |i: &mut usize| {
            while *i < chars.len() && (chars[*i] == ' ' || chars[*i] == ',') {
                *i += 1;
            }
        };

        // Parses an optional `pN` or `!` suffix directly after `*` or `]`.
        let suffix = |i: &mut usize, set_size: u8| -> Result<u8, String> {
            match chars.get(*i).map(|c| c.to_ascii_lowercase()) {
                Some('p') => {
                    *i += 1;
                    let start = *i;
                    while *i < chars.len() && chars[*i].is_ascii_digit() {
                        *i += 1;
                    }
                    let n: u8 = chars[start..*i]
                        .iter()
                        .collect::<String>()
                        .parse()
                        .map_err(|_| format!("pattern '{source}': expected number after 'p'"))?;
                    if n == 0 {
                        return Err(format!("pattern '{source}': no pop"));
                    }
                    if n > set_size {
                        return Err(format!("pattern '{source}': over pop"));
                    }
                    Ok(n)
                }
                Some('!') => {
                    *i += 1;
                    Ok(set_size)
                }
                _ => Ok(1),
            }
        };

        loop {
            skip(&mut i);
            let Some(&c) = chars.get(i) else { break };
            i += 1;
            if let Some(piece) = Piece::from_char(c) {
                elements.push(Element { set: 1 << piece.index(), count: 1 });
            } else if c == '*' {
                let count = suffix(&mut i, 7)?;
                elements.push(Element { set: ALL_PIECES, count });
            } else if c == '[' {
                let mut negate = false;
                let mut set = 0u8;
                loop {
                    let Some(&c) = chars.get(i) else {
                        return Err(format!("pattern '{source}': not found ']'"));
                    };
                    i += 1;
                    match c {
                        ']' => break,
                        ' ' => {}
                        '^' if set == 0 && !negate => negate = true,
                        _ => {
                            let piece = Piece::from_char(c)
                                .ok_or_else(|| format!("pattern '{source}': unknown piece '{c}' in []"))?;
                            let bit = 1 << piece.index();
                            if set & bit != 0 {
                                return Err(format!("pattern '{source}': duplicate '{c}' in []"));
                            }
                            set |= bit;
                        }
                    }
                }
                if negate {
                    set = ALL_PIECES & !set;
                }
                if set == 0 {
                    return Err(format!("pattern '{source}': empty []"));
                }
                let count = suffix(&mut i, set.count_ones() as u8)?;
                elements.push(Element { set, count });
            } else {
                return Err(format!("pattern '{source}': unknown block type '{c}'"));
            }
        }

        if elements.is_empty() {
            return Err(format!("pattern '{source}': empty"));
        }
        Ok(Pattern { source: source.to_owned(), elements })
    }
}

/// Parse pattern lines (from a file or from `-p` split by `;`).
pub fn parse_patterns<'a>(lines: impl IntoIterator<Item = &'a str>) -> Result<Vec<Pattern>, String> {
    let mut patterns = Vec::new();
    for line in lines {
        let mut text = line.trim();
        if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') {
            text = &text[1..text.len() - 1];
        }
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        patterns.push(Pattern::parse(text)?);
    }
    if patterns.is_empty() {
        return Err("Should specify patterns, not allow empty".to_owned());
    }
    Ok(patterns)
}

/// A position inside one pattern, truncated after `limit` pieces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SeqState {
    pub pattern: u16,
    pub element: u8,
    /// Pieces still available in the current element.
    pub remaining: u8,
    /// Pieces already drawn from the current element.
    pub drawn: u8,
    /// Pieces consumed from the whole sequence.
    pub consumed: u8,
}

impl SeqState {
    #[inline]
    pub fn key(&self) -> u64 {
        (self.pattern as u64) << 32
            | (self.element as u64) << 24
            | (self.remaining as u64) << 16
            | (self.drawn as u64) << 8
            | self.consumed as u64
    }
}

/// The set of sequences described by all patterns, truncated to `limit` pieces.
#[derive(Clone, Debug)]
pub struct Sequences {
    pub patterns: Vec<Pattern>,
    pub limit: usize,
}

impl Sequences {
    pub fn new(patterns: Vec<Pattern>, limit: usize) -> Sequences {
        Sequences { patterns, limit }
    }

    pub fn roots(&self) -> impl Iterator<Item = SeqState> + '_ {
        self.patterns.iter().enumerate().map(|(index, pattern)| SeqState {
            pattern: index as u16,
            element: 0,
            remaining: pattern.elements[0].set,
            drawn: 0,
            consumed: 0,
        })
    }

    /// Next pieces that can be drawn, with the resulting state. At most 7 entries.
    #[inline]
    pub fn next(&self, state: SeqState, out: &mut [(Piece, SeqState); 7]) -> usize {
        if state.consumed as usize >= self.limit {
            return 0;
        }
        let elements = &self.patterns[state.pattern as usize].elements;
        let Some(element) = elements.get(state.element as usize) else {
            return 0;
        };
        let mut n = 0;
        let mut bits = state.remaining;
        while bits != 0 {
            let index = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let piece = Piece::from_index(index);
            let mut next = SeqState {
                remaining: state.remaining & !(1 << index),
                drawn: state.drawn + 1,
                consumed: state.consumed + 1,
                ..state
            };
            if next.drawn == element.count {
                next.element += 1;
                next.drawn = 0;
                next.remaining = elements.get(next.element as usize).map_or(0, |e| e.set);
            }
            out[n] = (piece, next);
            n += 1;
        }
        n
    }

    /// Number of distinct truncated sequences, deduplicated across patterns
    /// (counted lazily; may be large).
    pub fn count_distinct(&self) -> usize {
        let mut seen: FxHashSet<Vec<Piece>> = FxHashSet::default();
        let mut buf = Vec::new();
        for root in self.roots() {
            self.collect(root, &mut buf, &mut seen);
        }
        seen.len()
    }

    /// Every distinct truncated sequence, in no particular order.
    pub fn distinct_sequences(&self) -> Vec<Vec<Piece>> {
        let mut seen: FxHashSet<Vec<Piece>> = FxHashSet::default();
        let mut buf = Vec::new();
        for root in self.roots() {
            self.collect(root, &mut buf, &mut seen);
        }
        seen.into_iter().collect()
    }

    fn collect(&self, state: SeqState, buf: &mut Vec<Piece>, seen: &mut FxHashSet<Vec<Piece>>) {
        let mut out = [(Piece::T, state); 7];
        let n = self.next(state, &mut out);
        if n == 0 {
            seen.insert(buf.clone());
            return;
        }
        for &(piece, next) in &out[..n] {
            buf.push(piece);
            self.collect(next, buf, seen);
            buf.pop();
        }
    }

    /// Multisets of pieces of the truncated sequences, with dominated ones removed.
    pub fn maximal_counters(&self) -> Vec<PieceCounter> {
        let mut frontier: FxHashSet<(u64, PieceCounter)> = FxHashSet::default();
        let mut finals: FxHashSet<PieceCounter> = FxHashSet::default();
        let mut out = [(Piece::T, self.roots().next().unwrap()); 7];
        let mut stack: Vec<(SeqState, PieceCounter)> = self.roots().map(|s| (s, PieceCounter::EMPTY)).collect();
        while let Some((state, counter)) = stack.pop() {
            if !frontier.insert((state.key(), counter)) {
                continue;
            }
            let n = self.next(state, &mut out);
            if n == 0 {
                finals.insert(counter);
                continue;
            }
            for &(piece, next) in &out[..n] {
                stack.push((next, counter.add(piece)));
            }
        }
        let finals: Vec<PieceCounter> = finals.into_iter().collect();
        let mut maximal: Vec<PieceCounter> = finals
            .iter()
            .copied()
            .filter(|c| !finals.iter().any(|o| o != c && o.contains(*c)))
            .collect();
        maximal.sort_unstable_by_key(|c| c.0);
        maximal
    }
}

/// Deterministic automaton over the distinct truncated sequences of all patterns.
///
/// Each state is a set of [`SeqState`]s; sequences reachable from several
/// patterns are merged, so every leaf is one distinct sequence.
#[derive(Clone, Debug)]
pub struct SeqDfa {
    /// `next[state][piece]`, `u32::MAX` = no transition.
    pub next: Vec<[u32; 7]>,
    /// Number of distinct sequences (leaves) below each state.
    pub count: Vec<u64>,
    /// Number of sequences counted with duplicates (sum over patterns).
    pub count_with_duplicates: u64,
}

pub const NO_STATE: u32 = u32::MAX;

impl SeqDfa {
    pub fn new(sequences: &Sequences) -> SeqDfa {
        let mut ids: rustc_hash::FxHashMap<Vec<u64>, u32> = rustc_hash::FxHashMap::default();
        let mut sets: Vec<Vec<SeqState>> = Vec::new();
        let mut next: Vec<[u32; 7]> = Vec::new();
        let mut root: Vec<SeqState> = sequences.roots().collect();
        root.sort_unstable_by_key(|s| s.key());
        root.dedup();
        ids.insert(root.iter().map(|s| s.key()).collect(), 0);
        sets.push(root);
        next.push([NO_STATE; 7]);
        let mut i = 0;
        let mut out = [(Piece::T, sets[0][0]); 7];
        while i < sets.len() {
            let mut children: [Vec<SeqState>; 7] = Default::default();
            for &state in &sets[i] {
                let n = sequences.next(state, &mut out);
                for &(piece, s) in &out[..n] {
                    children[piece.index()].push(s);
                }
            }
            for (p, mut child) in children.into_iter().enumerate() {
                if child.is_empty() {
                    continue;
                }
                child.sort_unstable_by_key(|s| s.key());
                child.dedup();
                let key: Vec<u64> = child.iter().map(|s| s.key()).collect();
                let id = *ids.entry(key).or_insert_with(|| {
                    sets.push(child);
                    next.push([NO_STATE; 7]);
                    (sets.len() - 1) as u32
                });
                next[i][p] = id;
            }
            i += 1;
        }
        // With duplicates: per pattern, product of falling factorials, truncated at the limit.
        let mut dup = 0u64;
        for pattern in &sequences.patterns {
            let mut left = sequences.limit;
            let mut total = 1u64;
            for e in &pattern.elements {
                let set = e.set.count_ones() as u64;
                for k in 0..(e.count as usize).min(left) {
                    total = total.saturating_mul(set - k as u64);
                }
                left = left.saturating_sub(e.count as usize);
            }
            dup = dup.saturating_add(total);
        }
        SeqDfa { count_with_duplicates: dup, ..Self::from_transitions(next) }
    }

    /// An automaton from its transitions; every state must come after the states that lead to it.
    pub fn from_transitions(next: Vec<[u32; 7]>) -> SeqDfa {
        // Children always have larger ids than their parents (BFS order), so count backwards.
        let mut count = vec![0u64; next.len()];
        for s in (0..next.len()).rev() {
            let c: u64 = next[s].iter().filter(|&&t| t != NO_STATE).map(|&t| count[t as usize]).sum();
            count[s] = if next[s].iter().all(|&t| t == NO_STATE) { 1 } else { c };
        }
        SeqDfa { count_with_duplicates: count[0], next, count }
    }

    /// The sequences whose bit is set, in order, as piece indexes.
    pub fn for_each_sequence(&self, bits: &crate::percent::Bits, mut f: impl FnMut(&[u8])) {
        fn walk(dfa: &SeqDfa, bits: &crate::percent::Bits, state: u32, mut at: u64, seq: &mut Vec<u8>, f: &mut impl FnMut(&[u8])) {
            if dfa.is_leaf(state) {
                if bits.get(at) {
                    f(seq);
                }
                return;
            }
            for (p, &t) in dfa.next[state as usize].iter().enumerate() {
                if t == NO_STATE {
                    continue;
                }
                let n = dfa.count[t as usize];
                if bits.any_in(at, n) {
                    seq.push(p as u8);
                    walk(dfa, bits, t, at, seq, f);
                    seq.pop();
                }
                at += n;
            }
        }
        walk(self, bits, 0, 0, &mut Vec::new(), &mut f);
    }

    pub fn is_leaf(&self, state: u32) -> bool {
        self.next[state as usize].iter().all(|&t| t == NO_STATE)
    }

    /// The `index`-th sequence (in piece order T, I, L, J, S, Z, O) below `state`.
    pub fn sequence_at(&self, mut state: u32, mut index: u64) -> Vec<Piece> {
        let mut out = Vec::new();
        while !self.is_leaf(state) {
            for p in 0..7 {
                let t = self.next[state as usize][p];
                if t == NO_STATE {
                    continue;
                }
                let c = self.count[t as usize];
                if index < c {
                    out.push(Piece::from_index(p));
                    state = t;
                    break;
                }
                index -= c;
            }
        }
        out
    }
}

/// A multiset of pieces packed in 8 bits per piece (top bit of each lane is a guard).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct PieceCounter(pub u64);

impl PieceCounter {
    pub const EMPTY: PieceCounter = PieceCounter(0);
    const GUARD: u64 = 0x0080_8080_8080_8080;

    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, piece: Piece) -> PieceCounter {
        PieceCounter(self.0 + (1u64 << (piece.index() * 8)))
    }

    #[inline]
    pub fn get(self, piece: Piece) -> u8 {
        (self.0 >> (piece.index() * 8)) as u8
    }

    /// True when `self` has at least as many of every piece as `other` (SWAR compare).
    #[inline]
    pub fn contains(self, other: PieceCounter) -> bool {
        ((self.0 | Self::GUARD) - other.0) & Self::GUARD == Self::GUARD
    }

    pub fn total(self) -> u32 {
        Piece::ALL.iter().map(|&p| self.get(p) as u32).sum()
    }
}

/// Fast "is this piece multiset still usable?" test for the packing search.
///
/// When the key space is small, every multiset below some maximal counter is
/// precomputed into a bit table indexed in mixed radix; otherwise the maximal
/// counters are scanned.
pub struct CounterFilter {
    maximal: Vec<PieceCounter>,
    max: [u8; 7],
    stride: [u32; 7],
    table: Option<Vec<u64>>,
}

impl CounterFilter {
    const TABLE_LIMIT: u64 = 1 << 26;

    pub fn new(maximal: Vec<PieceCounter>) -> CounterFilter {
        let mut max = [0u8; 7];
        for c in &maximal {
            for p in Piece::ALL {
                max[p.index()] = max[p.index()].max(c.get(p));
            }
        }
        let mut stride = [0u32; 7];
        let mut size: u64 = 1;
        for i in 0..7 {
            stride[i] = size.min(u32::MAX as u64) as u32;
            size = size.saturating_mul(max[i] as u64 + 1);
        }
        let mut filter = CounterFilter { maximal, max, stride, table: None };
        if size <= Self::TABLE_LIMIT && size.saturating_mul(filter.maximal.len() as u64) <= 1 << 30 {
            let mut table = vec![0u64; size.div_ceil(64) as usize];
            let mut lanes = [0u8; 7];
            for index in 0..size {
                let mut rest = index;
                for i in 0..7 {
                    let radix = max[i] as u64 + 1;
                    lanes[i] = (rest % radix) as u8;
                    rest /= radix;
                }
                let counter = PieceCounter(lanes.iter().enumerate().fold(0u64, |acc, (i, &v)| acc | (v as u64) << (8 * i)));
                if filter.maximal.iter().any(|m| m.contains(counter)) {
                    table[(index / 64) as usize] |= 1 << (index % 64);
                }
            }
            filter.table = Some(table);
        }
        filter
    }

    /// The largest allowed multisets.
    pub fn maximal(&self) -> &[PieceCounter] {
        &self.maximal
    }

    /// Most pieces in any allowed multiset.
    pub fn max_total(&self) -> u32 {
        self.maximal.iter().map(|c| c.total() as u32).max().unwrap_or(0)
    }

    /// Does mirroring every piece (L and J, S and Z swapped) keep the allowed multisets?
    /// May say no for a list that holds multisets inside other ones.
    pub fn is_symmetric(&self) -> bool {
        let sorted = |mirrored: bool| {
            let mut list: Vec<u64> = self
                .maximal
                .iter()
                .map(|c| if mirrored { Piece::ALL.iter().fold(0, |m, &p| m | (c.get(p) as u64) << (p.mirrored().index() * 8)) } else { c.0 })
                .collect();
            list.sort_unstable();
            list.dedup();
            list
        };
        sorted(false) == sorted(true)
    }

    /// Largest count of each piece over all allowed multisets.
    #[inline]
    pub fn max_counts(&self) -> &[u8; 7] {
        &self.max
    }

    #[inline]
    pub fn allows(&self, counter: PieceCounter) -> bool {
        match &self.table {
            Some(table) => {
                let mut index = 0u64;
                for i in 0..7 {
                    let v = (counter.0 >> (8 * i)) as u8;
                    if v > self.max[i] {
                        return false;
                    }
                    index += v as u64 * self.stride[i] as u64;
                }
                table[(index / 64) as usize] & (1 << (index % 64)) != 0
            }
            None => self.maximal.iter().any(|m| m.contains(counter)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(patterns: &[&str], limit: usize) -> Vec<String> {
        let seq = Sequences::new(parse_patterns(patterns.iter().copied()).unwrap(), limit);
        let mut seen = FxHashSet::default();
        let mut buf = Vec::new();
        for root in seq.roots() {
            seq.collect(root, &mut buf, &mut seen);
        }
        let mut v: Vec<String> = seen.into_iter().map(|s| s.iter().map(|p| p.name()).collect()).collect();
        v.sort();
        v
    }

    #[test]
    fn simple_sequence() {
        assert_eq!(expand(&["LJITZ"], 10), vec!["LJITZ"]);
        assert_eq!(expand(&["L,J, I"], 10), vec!["LJI"]);
        assert_eq!(expand(&["LJITZ"], 3), vec!["LJI"]);
    }

    #[test]
    fn bags() {
        assert_eq!(expand(&["*p7"], 7).len(), 5040);
        assert_eq!(expand(&["*!"], 7).len(), 5040);
        assert_eq!(expand(&["T*"], 7).len(), 7);
        assert_eq!(expand(&["[SZ]p2"], 7), vec!["SZ", "ZS"]);
        assert_eq!(expand(&["[^TIJLO]"], 7), vec!["S", "Z"]);
        assert_eq!(expand(&["*p7*p4"], 8).len(), 5040 * 7);
        assert_eq!(expand(&["[tij]P2"], 8).len(), 6);
    }

    #[test]
    fn errors() {
        assert!(Pattern::parse("X").is_err());
        assert!(Pattern::parse("[TT]").is_err());
        assert!(Pattern::parse("[TI]p3").is_err());
        assert!(Pattern::parse("*p0").is_err());
        assert!(Pattern::parse("[TI").is_err());
    }

    #[test]
    fn counters() {
        let seq = Sequences::new(parse_patterns(["*p7"]).unwrap(), 4);
        let max = seq.maximal_counters();
        assert_eq!(max.len(), 35);
        let mut c = PieceCounter::EMPTY.add(Piece::T).add(Piece::I);
        assert!(max.iter().any(|m| m.contains(c)));
        c = c.add(Piece::T);
        assert!(!max.iter().any(|m| m.contains(c)));

        let filter = CounterFilter::new(max.clone());
        assert!(filter.table.is_some());
        assert!(!filter.allows(c));
        assert!(filter.allows(PieceCounter::EMPTY.add(Piece::S).add(Piece::Z).add(Piece::O)));
        assert!(!filter.allows(PieceCounter::EMPTY.add(Piece::S).add(Piece::Z).add(Piece::O).add(Piece::I).add(Piece::J)));
        let list = CounterFilter { table: None, ..CounterFilter::new(max) };
        assert!(!list.allows(c));
    }
}
