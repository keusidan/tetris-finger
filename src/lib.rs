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
//! * [`path`] — the `path` command

pub mod buildup;
pub mod colorfield;
pub mod cover;
pub mod field;
pub mod fumen;
pub mod kicks;
pub mod pack;
pub mod path;
pub mod percent;
pub mod pattern;
pub mod piece;
pub mod reach;
pub mod setup;
pub mod ren;
