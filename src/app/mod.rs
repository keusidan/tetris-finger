//! Command-line front end.

pub mod common;
pub mod cover;
pub mod fig;
pub mod fig_style;
pub mod lut;
pub mod nextbag;
pub mod path;
pub mod path_csv;
pub mod path_opener;
pub mod percent;
pub mod ren;
pub mod setup;
pub mod spin;
pub mod seq;
mod seq_fast;
pub mod util;
pub mod verify;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn usage() -> String {
    format!(
        "tetris-finger {VERSION} — fast solution-finder in Rust

USAGE:
    tetris-finger <command> [OPTIONS]

COMMANDS:
    path      List every perfect clear buildable from the patterns
    percent   Perfect clear success rate over all sequences
    cover     Which sequences can build each given setup (fumen)
    ren       Placements that keep the combo (REN) going the longest
    setup     Every way to fill the given cells (fill / margin / free)
    spin      Piece sets that complete a T-spin (with roof search)
    nextbag   Bag orders that reach a T-spin from each field
    verify    verify kicks: fumens of the wall-kick test positions
    lut       Build / inspect the 4-line perfect-clear table (speeds up path / percent)
    util      util seq (expand patterns / hold orders), util fumen (reduce, filter, ...)
    help      Show this help (use `<command> --help` for options)
"
    )
}

pub fn dispatch(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("path") => path::run(&args[1..]),
        Some("percent") => percent::run(&args[1..]),
        Some("cover") => cover::run(&args[1..]),
        Some("ren" | "combo") => ren::run(&args[1..]),
        Some("setup") => setup::run(&args[1..]),
        Some("spin") => spin::run(&args[1..]),
        Some("nextbag") => nextbag::run(&args[1..]),
        Some("util") => util::run(&args[1..]),
        Some("lut") => lut::run(&args[1..]),
        Some("verify") => verify::run(&args[1..]),
        Some("-v" | "--version" | "version") => {
            println!("tetris-finger {VERSION}");
            Ok(())
        }
        None | Some("-h" | "--help" | "help") => {
            print!("{}", usage());
            Ok(())
        }
        Some(other) => Err(format!("Unknown command: {other}")),
    }
}
