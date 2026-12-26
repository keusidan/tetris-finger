//! `lut`: build or inspect the perfect-clear look-up table for an empty field, and the board
//! files (`.tfb`) of `path --tst --tsd`.

use super::common::*;
use tetris_finger::boards::BoardFile;
use tetris_finger::lut::Lut;
use tetris_finger::opener::table;
use tetris_finger::rough;

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("c", "clear-line", Kind::Value),
    ("o", "output", Kind::Value),
    ("th", "threads", Kind::Value),
];

const OPENER_SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("g", "group", Kind::Value),
    ("m", "merge", Kind::Multi),
    ("o", "output", Kind::Value),
    ("th", "threads", Kind::Value),
];

/// Boards after the triple with their rates, one group per held piece (`-`: none). A group takes
/// up to 5 minutes on 4 cores and 12 GB, so each can be built alone and merged afterwards.
fn openers(args: &[String]) -> Result<(), String> {
    let opts = Opts::parse(OPENER_SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("lut openers", "build the board table of path --tst --tsd (-g T,I,O,-: only these held pieces; -m a.tfb b.tfb: put files together)", OPENER_SPEC));
        return Ok(());
    }
    let output = opts.get("output").unwrap_or("boards.tfb").to_owned();
    let pool = thread_pool(&opts)?;
    let file = if let Some(parts) = opts.all("merge") {
        table::merge(parts.iter().map(|p| read_boards(p)).collect::<Result<_, _>>()?)?
    } else {
        let wanted: Option<Vec<&str>> = opts.get("group").map(|g| g.split(',').collect());
        if let Some(unknown) = wanted.iter().flatten().find(|w| !table::groups().any(|g| g.1 == **w)) {
            return Err(format!("Unknown group: {unknown} (T, I, L, J, S, Z, O or -)"));
        }
        let mut groups = Vec::new();
        for (held, name) in table::groups().filter(|g| wanted.as_ref().is_none_or(|w| w.contains(&g.1.as_str()))) {
            println!("# {name}");
            groups.push(pool.install(|| table::build_group(held, &table::cuts(held), table::LEAST, &|line| println!("{line}")))?);
        }
        table::file(groups, table::LEAST)
    };
    let file = pool.install(|| table::with_mirror_images(file))?;
    let bytes = file.to_bytes()?;
    std::fs::write(&output, &bytes).map_err(|e| format!("Failed to output file {output}: {e}"))?;
    println!("{output}: {} boards, {} bytes", file.groups.iter().map(|g| g.boards.len()).sum::<usize>(), bytes.len());
    Ok(())
}

const ROUGH_SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("lu", "lut", Kind::Value),
    ("s", "sets", Kind::Value),
    ("o", "output", Kind::Value),
    ("th", "threads", Kind::Value),
];

/// The data of `percent --rough` from the 4-row table (about 5 minutes on 4 cores).
fn rough(args: &[String]) -> Result<(), String> {
    let opts = Opts::parse(ROUGH_SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("lut rough", "build the data of percent --rough from 4linepc.lut.gz (--sets: piece sets kept for each choice of ten pieces)", ROUGH_SPEC));
        return Ok(());
    }
    let output = opts.get("output").unwrap_or("rough.bin");
    let sets = opts.int("sets")?.map_or(rough::SETS, |n| n.max(1) as usize);
    let lut = Lut::read(opts.get("lut").unwrap_or("4linepc.lut.gz"))?;
    let bytes = thread_pool(&opts)?.install(|| rough::build(&lut, sets, &|line| println!("{line}")))?;
    std::fs::write(output, &bytes).map_err(|e| format!("Failed to output file {output}: {e}"))?;
    println!("{output}: {} bytes", bytes.len());
    Ok(())
}

pub fn read_boards(path: &str) -> Result<BoardFile, String> {
    BoardFile::from_bytes(&std::fs::read(path).map_err(|e| format!("Cannot open {path}: {e}"))?).map_err(|e| format!("{path}: {e}"))
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (sub, rest) = match args.first().map(String::as_str) {
        Some("openers") => return openers(&args[1..]),
        Some("rough") => return rough(&args[1..]),
        Some(s @ ("build" | "info")) => (s, &args[1..]),
        _ => {
            print!(
                "tetris-finger lut — perfect-clear look-up table for an empty field\n\n\
                 USAGE:\n    tetris-finger lut build [-c 4] [-o 4linepc.lut.gz]\n    tetris-finger lut info <file>\n    \
                 tetris-finger lut openers [-g O,-] [-o boards.tfb]\n    \
                 tetris-finger lut rough [--lut 4linepc.lut.gz] [-o rough.bin]\n\n\
                 `path` and `percent` use the table automatically for an empty field when\n\
                 4linepc.lut(.gz) is in the current directory or next to the executable,\n\
                 or when given with --lut <file> (--lut none disables it).\n"
            );
            return Ok(());
        }
    };
    if sub == "info" {
        let path = rest.first().ok_or("Specify the LUT file")?;
        if path.ends_with(".tfb") {
            let file = read_boards(path)?;
            file.info.iter().for_each(|(k, v)| println!("{k}: {v}"));
            println!("{} rows, numbers: {}", file.height, file.columns.join(", "));
            for g in &file.groups {
                let most = g.values.iter().map(|v| v.iter().max().unwrap_or(&0).to_string()).collect::<Vec<_>>().join(", ");
                println!("  {}: {} boards, highest {most}", g.name, g.boards.len());
            }
            return Ok(());
        }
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
