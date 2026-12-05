//! Command-line front end.

pub mod common;
pub mod path;
pub mod percent;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn usage() -> String {
    format!(
        "tetris-finger {VERSION} — fast solution-finder in Rust

USAGE:
    tetris-finger <command> [OPTIONS]

COMMANDS:
    path      List every perfect clear buildable from the patterns
    percent   Perfect clear success rate over all sequences
    help      Show this help (use `<command> --help` for options)
"
    )
}

pub fn dispatch(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("path") => path::run(&args[1..]),
        Some("percent") => percent::run(&args[1..]),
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
