//! Quick upper bounds of how often a set of pieces can be stacked in two bags, from nothing but
//! which piece has to be down before which.
//!
//! Of each type there are two pieces, one from each bag. For the first and the second piece of a
//! type that goes down it is known how many pieces of every type must be down before ([`Needs`]).
//! A bag order then runs through states made of the pieces drawn and the piece in hold.

use rustc_hash::FxHashMap;

use super::ORDERS;

/// `2 * type + copy`: two bits per type, how many of that type must be down before.
pub type Needs = [u16; 14];
/// The second piece of a type that stays in hold to the end.
const NEVER: u16 = 0x3fff;
/// Nothing in hold, as a bit beside the seven types.
const EMPTY: u32 = 1 << 7;
/// Types of the mirror image.
pub const MIRROR: [usize; 7] = [0, 1, 3, 2, 5, 4, 6];

fn mirror_set(set: u32) -> u32 {
    (0..7).fold(0, |m, t| m | (set >> t & 1) << MIRROR[t])
}

/// How many of each type are in a set of the fourteen pieces.
fn numbers(set: u16) -> u16 {
    (set & 0x1555) + (set >> 1 & 0x1555)
}

fn lesser(a: u16, b: u16) -> u16 {
    (0..7).fold(0, |m, t| m | (a >> (2 * t) & 3).min(b >> (2 * t) & 3) << (2 * t))
}

/// From the pieces that must be down before each of the fourteen (`2 * type + number`). `held`:
/// a type whose second piece is not placed at all.
pub fn needs(before: &[u16; 14], held: Option<usize>) -> Needs {
    let mut needs = std::array::from_fn(|i| {
        let t = i & !1;
        if i == t { lesser(numbers(before[t]), numbers(before[t + 1])) } else { numbers((before[t] | before[t + 1]) & !(3 << t)) }
    });
    if let Some(held) = held {
        needs[2 * held + 1] = NEVER;
    }
    needs
}

/// `before` with everything that follows from it; false if a piece would have to be down before itself.
pub fn close(before: &mut [u16; 14]) -> bool {
    loop {
        let mut same = true;
        for i in 0..14 {
            let (mut all, mut left) = (before[i], before[i]);
            while left != 0 {
                all |= before[left.trailing_zeros() as usize];
                left &= left - 1;
            }
            same &= all == before[i];
            before[i] = all;
        }
        if same {
            return (0..14).all(|i| before[i] >> i & 1 == 0);
        }
    }
}

/// Counts with tables that are used again for every set of needs.
pub struct Bound {
    /// For each bag and set drawn from it: per type the pieces in hold with which it can go down
    /// (bit 7: none), and last the held pieces that can go down themselves.
    holds: Vec<[u8; 8]>,
    one: Memo,
    both: Memo,
}

/// Values of the running count only: an entry counts if it has the current stamp.
struct Memo {
    slots: Vec<(u64, u32)>,
    stamp: u64,
}

impl Memo {
    fn new() -> Memo {
        Memo { slots: vec![(0, 0); 1 << 16], stamp: 0 }
    }

    fn find(&self, key: u32) -> Result<u32, usize> {
        let mut at = (key.wrapping_mul(0x9E37_79B1) >> 16) as usize;
        while self.slots[at].0 >> 32 == self.stamp {
            if self.slots[at].0 as u32 == key {
                return Ok(self.slots[at].1);
            }
            at = (at + 1) & 0xffff;
        }
        Err(at)
    }

    fn put(&mut self, key: u32, value: u32) {
        if let Err(at) = self.find(key) {
            self.slots[at] = (self.stamp << 32 | key as u64, value);
        }
    }
}

impl Default for Bound {
    fn default() -> Self {
        Bound { holds: vec![[0; 8]; 256], one: Memo::new(), both: Memo::new() }
    }
}

impl Bound {
    /// Sets the tables for these needs. Every count below is for the needs of the last call.
    pub fn set(&mut self, needs: &Needs) {
        self.one.stamp += 1;
        self.both.stamp += 1;
        for bag in 0..2u32 {
            // per type and copy: what must be drawn in this bag and not be held, what must not be held undrawn
            let mut req = [[(0u32, 0u32, false); 2]; 7];
            for (i, &need) in needs.iter().enumerate() {
                let (drawn, unheld, never) = &mut req[i / 2][i % 2];
                for u in 0..7 {
                    let n = need as u32 >> (2 * u) & 3;
                    if n >= bag + 2 {
                        *never = true;
                    } else if n == bag + 1 {
                        *drawn |= 1 << u;
                    } else if n == bag && n > 0 {
                        *unheld |= 1 << u;
                    }
                }
            }
            for set in 0..128u32 {
                let mut entry = [0u8; 8];
                for t in 0..7usize {
                    let copies = bag + (set >> t & 1);
                    let holds = |copy: u32| -> u8 {
                        let Some(&(drawn, unheld, never)) = req[t].get(copy as usize) else { return 0 };
                        if never || drawn & !set != 0 { 0 } else { !(drawn | unheld & !set) as u8 }
                    };
                    let own = 1u8 << t;
                    // with one of its own type in hold it is the copy before
                    entry[t] = holds(copies) & !own | if copies > 0 { holds(copies - 1) & own } else { 0 };
                    entry[7] |= entry[t] & own;
                }
                self.holds[(bag * 128 + set) as usize] = entry;
            }
        }
    }

    /// The held pieces that are possible after `piece` is drawn.
    #[inline(always)]
    fn step(&self, bag: u32, set: u32, holds: u32, piece: usize) -> u32 {
        let entry = &self.holds[(bag * 128 + set) as usize];
        holds & entry[piece] as u32 | ((holds & (entry[7] as u32 | EMPTY) != 0) as u32) << piece
    }

    /// After the last piece: whether the held one can go down too (or is the one that stays).
    fn end(needs: &Needs, holds: u32) -> u32 {
        if let Some(stays) = (0..7).find(|t| needs[2 * t + 1] == NEVER) {
            return holds >> stays & 1;
        }
        let enough = |t: usize| (0..7).all(|u| needs[2 * t + 1] >> (2 * u) & 3 <= if t == u { 1 } else { 2 });
        (holds & EMPTY != 0 || (0..7).any(|t| holds >> t & 1 != 0 && enough(t))) as u32
    }

    /// Orders that work from here on in one orientation.
    fn single(&mut self, needs: &Needs, bag: u32, set: u32, holds: u32) -> u32 {
        if holds == 0 {
            return 0;
        }
        if set == 127 {
            return if bag == 1 { Self::end(needs, holds) } else { self.single(needs, 1, 0, holds) };
        }
        let key = bag << 15 | set << 8 | holds;
        if let Ok(n) = self.one.find(key) {
            return n;
        }
        let mut n = 0;
        for p in 0..7 {
            if set >> p & 1 == 0 {
                let next = self.step(bag, set, holds, p);
                n += self.single(needs, bag, set | 1 << p, next);
            }
        }
        self.one.put(key, n);
        n
    }

    fn double(&mut self, needs: &Needs, bag: u32, set: u32, holds: u32, mirrored: u32) -> u32 {
        if holds | mirrored == 0 {
            return 0;
        }
        if set == 127 {
            return if bag == 1 { Self::end(needs, holds) | Self::end(needs, mirrored) } else { self.double(needs, 1, 0, holds, mirrored) };
        }
        let key = bag << 24 | set << 16 | holds << 8 | mirrored;
        if let Ok(n) = self.both.find(key) {
            return n;
        }
        let mut n = 0;
        for p in 0..7 {
            if set >> p & 1 == 0 {
                let next = self.step(bag, set, holds, p);
                let next_mirrored = self.step(bag, mirror_set(set), mirrored, MIRROR[p]);
                n += self.double(needs, bag, set | 1 << p, next, next_mirrored);
            }
        }
        self.both.put(key, n);
        n
    }

    /// Of 5040 x 5040 orders, those that may work as drawn.
    pub fn as_drawn(&mut self, needs: &Needs) -> u32 {
        self.single(needs, 0, 0, EMPTY)
    }

    /// As drawn or as the mirror image.
    pub fn either(&mut self, needs: &Needs) -> u32 {
        self.double(needs, 0, 0, EMPTY, EMPTY)
    }

    /// The best piece in hold between the bags: orders of bag 1 that lead to it (either
    /// orientation) times orders of bag 2 after it. Pieces with fewer than `least` orders of bag 1
    /// do not count.
    pub fn best_split(&mut self, needs: &Needs, least: u32) -> u32 {
        let mut sets: Vec<FxHashMap<(u32, u32), u32>> = vec![Default::default(); 128];
        sets[0].insert((EMPTY, EMPTY), 1);
        for set in 0..127u32 {
            for ((holds, mirrored), n) in std::mem::take(&mut sets[set as usize]) {
                for p in (0..7).filter(|p| set >> p & 1 == 0) {
                    let next = (self.step(0, set, holds, p), self.step(0, mirror_set(set), mirrored, MIRROR[p]));
                    if next != (0, 0) {
                        *sets[(set | 1 << p) as usize].entry(next).or_default() += n;
                    }
                }
            }
        }
        let mut best = 0;
        for t in 0..7 {
            // the mirror image has the mirrored type in hold
            let first: u32 = sets[127].iter().filter(|((a, b), _)| (a | b) >> t & 1 != 0).map(|(_, n)| n).sum();
            if first >= least && first * ORDERS > best {
                best = best.max(first * self.single(needs, 1, 0, 1 << t));
            }
        }
        best
    }
}
