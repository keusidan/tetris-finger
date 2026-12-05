//! `verify kicks`: one fumen per piece and rotation showing every wall-kick test position.
//!
//! Each fumen has the piece's start page, then one page per test position of every rotation
//! direction (right, left, 180) with the starting piece drawn in gray. Unlike solution-finder the
//! privilege-spin mark (` @`) follows the kick table.

use super::common::*;
use tetris_finger::colorfield::{ColorField, GRAY};
use tetris_finger::fumen::{self, Page, PageOp};
use tetris_finger::kicks::{Direction, RotationSystem};
use tetris_finger::piece::{Piece, Rotation, shape};

pub const SPEC: Spec = &[("h", "help", Kind::Flag), ("K", "kicks", Kind::Value)];

fn rotation_name(r: Rotation) -> &'static str {
    match r {
        Rotation::Spawn => "Spawn",
        Rotation::Right => "Right",
        Rotation::Reverse => "Reverse",
        Rotation::Left => "Left",
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("kicks") => kicks(&args[1..]),
        _ => Err("usage: tetris-finger verify kicks [-K kicks]".to_owned()),
    }
}

fn kicks(args: &[String]) -> Result<(), String> {
    let opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!(
            "{}",
            help_text(
                "verify kicks",
                "print fumens of the wall-kick test positions",
                SPEC
            )
        );
        return Ok(());
    }
    let system = RotationSystem::load(opts.get("kicks").unwrap_or("srs"))?;
    for piece in Piece::ALL {
        for from in Rotation::ALL {
            let s = shape(piece, from);
            let cx: i8 = if s.min_x.abs() < s.max_x.abs() { 4 } else { 5 };
            let cy: i8 = 10;
            let mut field = ColorField::new(24);
            for &(dx, dy) in &s.cells {
                field.set((cx + dx) as usize, (cy + dy) as usize, GRAY);
            }
            let page = |op: Option<PageOp>, comment: String| {
                let mut p = Page::new(field.clone());
                p.op = op;
                p.lock = false;
                p.comment = comment;
                p
            };
            let op = |rotation: Rotation, x: i8, y: i8| PageOp {
                piece,
                rotation,
                x,
                y,
            };
            let mut first = page(
                Some(op(from, cx, cy)),
                format!("from {}-{}", piece.name(), rotation_name(from)),
            );
            first.lock = true;
            let mut pages = vec![first];
            for (direction, name) in [
                (Direction::Cw, "right"),
                (Direction::Ccw, "left"),
                (Direction::Flip, "180"),
            ] {
                if direction == Direction::Flip && !system.supports_180() {
                    let mut p = page(None, "180 is not supported".to_owned());
                    p.lock = true;
                    pages.push(p);
                    continue;
                }
                let to = direction.apply(from);
                let list = system.kick_list(piece, from, direction);
                for (index, &(kx, ky)) in list.as_slice().iter().enumerate() {
                    let mark = if list.is_privilege(index) { " @" } else { "" };
                    pages.push(page(
                        Some(op(to, cx + kx, cy + ky)),
                        format!("to {name}: test {}{mark}", index + 1),
                    ));
                }
            }
            let encoded = fumen::encode(&pages);
            println!("{} (from {}):", piece.name(), rotation_name(from));
            println!(
                "https://fumen.zui.jp/?D{}",
                encoded.strip_prefix('v').unwrap_or(&encoded)
            );
        }
    }
    Ok(())
}
