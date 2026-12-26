//! tetris-finger: a Rust rewrite of solution-finder.
//!
//! Module map:
//! * [`piece`] — pieces, rotations, shapes
//! * [`kicks`] — rotation systems (SRS and `.properties` kick files)
//! * [`field`] — field parsing and bitboards
//! * [`pattern`] — piece sequence patterns (`*p7`, `[SZ]p2`, ...)
//! * [`reach`] — movement search (bitboard flood fill)
//! * [`pack`] — perfect-clear piece set enumeration
//! * [`buildup`] — build order search with hold
//! * [`pcexist`] — does a perfect clear exist, for many piece supplies on one field at once
//! * [`path`] — the `path` command
//! * [`rough`] — quick sorting of orders by whether a perfect clear of the empty field exists
//! * [`lut`] — precomputed 4-line perfect-clear table
//! * [`boards`] — the `.tfb` board file format
//! * [`opener`] — openers of two bags with a T-spin triple, a double and a perfect clear
//! * [`mirror`] — one of every mirrored pair of piece sets on a symmetric field
//! * [`spin`] — the `spin` command (T-spin setups with scaffolds and roofs)

// Grid code indexes rows and columns by coordinate on purpose.
#![allow(clippy::needless_range_loop, clippy::type_complexity)]

pub mod boards;
pub mod buildup;
pub mod colorfield;
pub mod cover;
pub mod field;
pub mod fumen;
pub mod kicks;
pub mod lut;
pub mod mirror;
pub mod nextbag;
pub mod opener;
pub mod pack;
pub mod path;
pub mod path_hold;
pub mod pcexist;
pub mod percent;
pub mod preview;
pub mod pattern;
pub mod piece;
pub mod reach;
pub mod setup;
pub mod spin;
pub mod ren;
pub mod rough;
