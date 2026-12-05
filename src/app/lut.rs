//! `lut`: build or inspect the perfect-clear look-up table for an empty field.

use super::common::*;
use tetris_finger::lut::Lut;

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("c", "clear-line", Kind::Value),
    ("o", "output", Kind::Value),
    ("th", "threads", Kind::Value),
];

pub fn run(args: &[String]) -> Result<(), String> {
    let (sub, rest) = match args.first().map(String::as_str) {
        Some(s @ ("build" | "info")) => (s, &args[1..]),
        _ => {
            print!(
                "tetris-finger lut — perfect-clear look-up table for an empty field\n\n\
                 USAGE:\n    tetris-finger lut build [-c 4] [-o 4linepc.lut.gz]\n    tetris-finger lut info <file>\n\n\
                 `path` and `percent` use the table automatically for an empty field when\n\
                 4linepc.lut(.gz) is in the current directory or next to the executable,\n\
                 or when given with --lut <file> (--lut none disables it).\n"
            );
            return Ok(());
        }
    };
    if sub == "info" {
        let path = rest.first().ok_or("Specify the LUT file")?;
        let lut = Lut::read(path)?;
        println!("{path}: {} rows, {} pieces per set, {} sets", lut.height, lut.pieces, lut.len());
        return Ok(());
    }
    let opts = Opts::parse(SPEC, rest)?;
    if opts.has("help") {
        print!("{}", help_text("lut build", "build the perfect-clear table for an empty field", SPEC));
        return Ok(());
    }
    let height = opts.int("clear-line")?.unwrap_or(4);
    if !(1..=6).contains(&height) {
        return Err(format!("clear-line should be 1..=6: {height}"));
    }
    let output = opts.get("output").map(str::to_owned).unwrap_or_else(|| format!("{height}linepc.lut.gz"));
    let pool = thread_pool(&opts)?;
    let start = std::time::Instant::now();
    let lut = pool.install(|| Lut::build(height as usize))?;
    lut.write(&output)?;
    println!("{output}: {} sets ({} pieces each) in {:.1} s", lut.len(), lut.pieces, start.elapsed().as_secs_f64());
    Ok(())
}
