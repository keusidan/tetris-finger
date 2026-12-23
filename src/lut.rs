//! Precomputed look-up table (LUT) of perfect-clear piece sets for an empty field.
//!
//! The table holds every set of pieces that tiles the empty `height`-row field and can
//! be stacked in *some* order (soft drop, SRS, line clears allowed). `path` and
//! `percent` then skip the tiling search for an empty field and only check orders.
//!
//! Soft drop with SRS reaches every position that hard drop reaches, so the table is
//! a superset of what hard drop / T-soft drop can build and serves those too.
//!
//! File format (little endian):
//! ```text
//! magic    8 bytes  "TFLUT\0\0\x01"
//! height   u8
//! pieces   u8       pieces per set
//! table    u32      number of placements in the packer table
//! hash     u64      FNV-1a hash of the packer table (placement order check)
//! count    u64      number of sets
//! sets     count * pieces * u16   indices into the packer table, ascending per set
//! ```
//! Files ending in `.gz` (or starting with the gzip magic) are read through gzip.

use crate::buildup::{BuildContext, Builder};
use crate::field::FieldDef;
use crate::mirror::{Half, MirrorPairs};
use crate::pack::{PackPiece, Packer};
use crate::pattern::{ALL_PIECES, CounterFilter, Element, Pattern, PieceCounter, Sequences};
use crate::piece::Piece;
use crate::reach::{DropType, Movement};
use rayon::prelude::*;
use std::io::{Read, Write};

const MAGIC: &[u8; 8] = b"TFLUT\0\0\x01";

pub struct Lut {
    pub height: usize,
    pub pieces: usize,
    table_len: u32,
    table_hash: u64,
    /// `count * pieces` packer indices.
    sets: Vec<u16>,
    counters: Vec<PieceCounter>,
}

fn table_hash(packer: &Packer) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |v: u128| {
        for b in v.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for p in &packer.pieces {
        eat(p.piece.index() as u128 | (p.rotation.index() as u128) << 8 | ((p.x as u8) as u128) << 16 | (p.axis_row as u128) << 24);
        eat(p.mask);
        eat(p.using as u128 | (p.need as u128) << 16);
    }
    h
}

impl Lut {
    /// Enumerate the table for the empty field of `height` rows.
    pub fn build(height: usize) -> Result<Lut, String> {
        let field = FieldDef { height, grid: 0 };
        let pieces = field.empty_cells() as usize / 4;
        if pieces == 0 || pieces > 16 || !(height * 10).is_multiple_of(4) {
            return Err(format!("Cannot build a LUT for {height} rows"));
        }
        let movement = Movement::new(crate::kicks::RotationSystem::srs(), DropType::Softdrop)?;
        let packer = Packer::new(&field);
        if packer.pieces.len() > u16::MAX as usize {
            return Err("Packer table too large".to_owned());
        }
        let any = Pattern { source: String::new(), elements: vec![Element { set: ALL_PIECES, count: 1 }; pieces] };
        let sequences = Sequences::new(vec![any], pieces);
        let all = Piece::ALL.iter().fold(PieceCounter::EMPTY, |c, &p| (0..pieces).fold(c, |c, _| c.add(p)));
        let counters = CounterFilter::new(vec![all]);
        let ctx = BuildContext { field: &field, movement: &movement, sequences: &sequences, use_hold: false, line_clear: true };

        let tasks = packer.split(&counters, rayon::current_num_threads() * 64);
        // The empty field and "any pieces" are symmetric, so one of every mirrored pair is searched.
        let pairs = MirrorPairs::new(&packer, &movement, &counters).ok_or("The placements are not symmetric")?;
        let ctx = BuildContext { movement: &pairs.movement, ..ctx };
        let mut sets: Vec<Vec<u16>> = tasks
            .par_iter()
            .with_max_len(1)
            .map_init(Builder::new, |builder, task| {
                let mut found: Vec<Vec<u16>> = Vec::new();
                let (mut own, mut image) = (Vec::new(), Vec::new());
                let narrow = |set: &[u32]| -> Vec<u16> { set.iter().map(|&i| i as u16).collect() };
                packer.search(task, &counters, &mut |chosen| {
                    let half = pairs.half(chosen, &mut own, &mut image);
                    if half == Half::Skip {
                        return;
                    }
                    let refs: Vec<&PackPiece> = chosen.iter().map(|&i| &packer.pieces[i as usize]).collect();
                    let (order, image_order) = builder.find_order_mirrored(&ctx, &refs);
                    if order.is_some() {
                        found.push(narrow(&own));
                    }
                    if half == Half::Pair && image_order.is_some() {
                        found.push(narrow(&image));
                    }
                });
                found
            })
            .flatten()
            .collect();
        sets.par_sort_unstable();
        sets.dedup();
        Ok(Lut::from_sets(height, pieces, &packer, sets.into_iter().flatten().collect()))
    }

    fn from_sets(height: usize, pieces: usize, packer: &Packer, sets: Vec<u16>) -> Lut {
        let counters = sets
            .chunks_exact(pieces)
            .map(|set| set.iter().fold(PieceCounter::EMPTY, |c, &i| c.add(packer.pieces[i as usize].piece)))
            .collect();
        Lut { height, pieces, table_len: packer.pieces.len() as u32, table_hash: table_hash(packer), sets, counters }
    }

    pub fn len(&self) -> usize {
        self.counters.len()
    }

    pub fn is_empty(&self) -> bool {
        self.counters.is_empty()
    }

    /// Does the table answer this search exactly (empty field of the same height, SRS,
    /// and a movement no stronger than soft drop)?
    pub fn applies(&self, field: &FieldDef, movement: &Movement) -> bool {
        field.grid == 0
            && field.height == self.height
            && movement.rotation_system().name().eq_ignore_ascii_case("srs")
            && movement.drop_type() != DropType::Softdrop180
    }

    /// Sets whose piece multiset is allowed, as packer indices.
    pub fn sets<'a>(&'a self, counters: &'a CounterFilter) -> impl ParallelIterator<Item = &'a [u16]> + 'a {
        self.sets
            .par_chunks_exact(self.pieces)
            .zip(self.counters.par_iter())
            .filter(move |(_, c)| counters.allows(**c))
            .map(|(s, _)| s)
    }

    /// Check that the packer for `field` uses the same placement table as this LUT.
    pub fn check_packer(&self, packer: &Packer) -> Result<(), String> {
        if packer.pieces.len() as u32 != self.table_len || table_hash(packer) != self.table_hash {
            return Err("The LUT was made by an incompatible version; rebuild it with `tetris-finger lut build`".to_owned());
        }
        Ok(())
    }

    pub fn write(&self, path: &str) -> Result<(), String> {
        let mut bytes = Vec::with_capacity(32 + self.sets.len() * 2);
        bytes.extend_from_slice(MAGIC);
        bytes.push(self.height as u8);
        bytes.push(self.pieces as u8);
        bytes.extend_from_slice(&self.table_len.to_le_bytes());
        bytes.extend_from_slice(&self.table_hash.to_le_bytes());
        bytes.extend_from_slice(&(self.len() as u64).to_le_bytes());
        for &i in &self.sets {
            bytes.extend_from_slice(&i.to_le_bytes());
        }
        if let Some(parent) = std::path::Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        }
        let file = std::fs::File::create(path).map_err(|e| format!("Cannot write {path}: {e}"))?;
        let result = if path.ends_with(".gz") {
            write_gzip(file, &bytes, 1 << 22)
        } else {
            let mut file = file;
            file.write_all(&bytes)
        };
        result.map_err(|e| format!("Cannot write {path}: {e}"))
    }

    pub fn read(path: &str) -> Result<Lut, String> {
        let raw = std::fs::read(path).map_err(|e| format!("Cannot open LUT {path}: {e}"))?;
        let bytes = if raw.starts_with(&[0x1f, 0x8b]) {
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut out).map_err(|e| format!("Broken LUT {path}: {e}"))?;
            out
        } else {
            raw
        };
        let bad = || format!("{path} is not a tetris-finger LUT");
        if bytes.len() < 30 || &bytes[..8] != MAGIC {
            return Err(bad());
        }
        let height = bytes[8] as usize;
        let pieces = bytes[9] as usize;
        let table_len = u32::from_le_bytes(bytes[10..14].try_into().unwrap());
        let table_hash = u64::from_le_bytes(bytes[14..22].try_into().unwrap());
        let count = u64::from_le_bytes(bytes[22..30].try_into().unwrap()) as usize;
        let body = &bytes[30..];
        if pieces == 0 || body.len() != count * pieces * 2 {
            return Err(bad());
        }
        let sets: Vec<u16> = body.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        if sets.iter().any(|&i| i as u32 >= table_len) {
            return Err(bad());
        }
        let packer = Packer::new(&FieldDef { height, grid: 0 });
        let lut = Lut::from_sets(height, pieces, &packer, sets);
        if lut.table_len != table_len || lut.table_hash != table_hash {
            return Err("The LUT was made by an incompatible version; rebuild it with `tetris-finger lut build`".to_owned());
        }
        Ok(lut)
    }
}

/// One gzip member whose parts are compressed in parallel: every part but the last ends on a byte
/// boundary without ending the stream, so the parts can follow each other.
fn write_gzip(mut file: impl Write, bytes: &[u8], part_size: usize) -> std::io::Result<()> {
    let parts: Vec<&[u8]> = if bytes.is_empty() { vec![bytes] } else { bytes.chunks(part_size).collect() };
    let last = parts.len() - 1;
    let packed: Vec<(Vec<u8>, flate2::Crc)> = parts
        .par_iter()
        .enumerate()
        .with_max_len(1)
        .map(|(i, part)| {
            let mut crc = flate2::Crc::new();
            crc.update(part);
            let end = if i == last { flate2::FlushCompress::Finish } else { flate2::FlushCompress::Sync };
            // Room for data that does not get smaller, so that one call takes all of it.
            let mut out = Vec::with_capacity(part.len() + part.len() / 1000 + 1024);
            let mut state = flate2::Compress::new(flate2::Compression::best(), false);
            state.compress_vec(part, &mut out, end)?;
            if state.total_in() != part.len() as u64 {
                return Err(std::io::Error::other("the data was not compressed whole"));
            }
            Ok((out, crc))
        })
        .collect::<std::io::Result<_>>()?;
    // No name and no time; "best compression", unknown system.
    file.write_all(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 255])?;
    let mut crc = flate2::Crc::new();
    for (part, own) in &packed {
        file.write_all(part)?;
        crc.combine(own);
    }
    file.write_all(&crc.sum().to_le_bytes())?;
    file.write_all(&crc.amount().to_le_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any number of parts reads back as one stream.
    #[test]
    fn gzip_parts_follow_each_other() {
        let mut x = 1u32;
        let bytes: Vec<u8> = (0..300_000)
            .map(|i| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                if i / 1000 % 2 == 0 { (x >> 29) as u8 } else { 0 }
            })
            .collect();
        for (len, part) in [(0, 10), (1, 10), (1000, 1000), (1001, 1000), (300_000, 70_000), (300_000, 1 << 22)] {
            let mut file = Vec::new();
            write_gzip(&mut file, &bytes[..len], part).unwrap();
            let mut back = Vec::new();
            flate2::read::GzDecoder::new(&file[..]).read_to_end(&mut back).unwrap();
            assert!(back == bytes[..len], "{len} {part}");
        }
    }

    #[test]
    fn two_line_table_roundtrip() {
        let lut = Lut::build(2).unwrap();
        assert!(!lut.is_empty());
        let dir = std::env::temp_dir().join(format!("tf-lut-test-{}", std::process::id()));
        for name in ["t.lut", "t.lut.gz"] {
            let path = dir.join(name);
            let path = path.to_str().unwrap();
            lut.write(path).unwrap();
            let back = Lut::read(path).unwrap();
            assert_eq!(back.sets, lut.sets);
            assert_eq!(back.height, 2);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
