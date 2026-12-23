//! Left-right symmetric perfect-clear searches: when the field and the allowed pieces are their
//! own mirror images, the mirror image of every piece set is a piece set too, so one of each
//! pair is enough.

use crate::field::{Grid, WIDTH, area_mask};
use crate::pack::Packer;
use crate::pattern::CounterFilter;
use crate::reach::Movement;

/// The mirror image of the lowest `height` rows.
pub fn mirror_grid(grid: Grid, height: usize) -> Grid {
    let column = (0..height).fold(0, |m: Grid, y| m | 1 << (y * WIDTH));
    (0..WIDTH).fold(0, |m, x| m | ((grid >> x) & column) << (WIDTH - 1 - x))
}

/// Pairs the piece sets of a symmetric search with their mirror images.
pub struct MirrorPairs {
    /// The movement of the search with [`Movement::with_mirror_check`]: kicks are not always
    /// symmetric, so a set and its image can still have different answers.
    pub movement: Movement,
    /// `image[i]`: the packer index of the mirror image of piece `i`.
    image: Vec<u32>,
}

/// One set of a search over [`MirrorPairs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    /// The mirror image stands for this set.
    Skip,
    /// The set is its own mirror image.
    Single,
    /// This set stands for its mirror image too.
    Pair,
}

impl MirrorPairs {
    /// `None` when the field or the allowed pieces are not symmetric.
    pub fn new(packer: &Packer, movement: &Movement, counters: &CounterFilter) -> Option<MirrorPairs> {
        if mirror_grid(packer.field & area_mask(packer.height), packer.height) != packer.field || !counters.is_symmetric() {
            return None;
        }
        let index: rustc_hash::FxHashMap<(u8, Grid), u32> =
            packer.pieces.iter().enumerate().map(|(i, p)| ((p.piece as u8, p.mask), i as u32)).collect();
        if index.len() != packer.pieces.len() {
            return None;
        }
        let image: Option<Vec<u32>> =
            packer.pieces.iter().map(|p| index.get(&(p.piece.mirrored() as u8, mirror_grid(p.mask, packer.height))).copied()).collect();
        Some(MirrorPairs { movement: movement.clone().with_mirror_check(), image: image? })
    }

    /// Which part `chosen` plays. `set` and `image` receive the set and its mirror image, sorted.
    pub fn half(&self, chosen: &[u32], set: &mut Vec<u32>, image: &mut Vec<u32>) -> Half {
        set.clear();
        set.extend_from_slice(chosen);
        set.sort_unstable();
        image.clear();
        image.extend(chosen.iter().map(|&i| self.image[i as usize]));
        image.sort_unstable();
        match (*image).cmp(set) {
            std::cmp::Ordering::Less => Half::Skip,
            std::cmp::Ordering::Equal => Half::Single,
            std::cmp::Ordering::Greater => Half::Pair,
        }
    }
}
