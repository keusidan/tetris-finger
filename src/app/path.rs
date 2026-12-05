//! `path`: list every perfect clear buildable from the patterns.

use std::path::PathBuf;

use super::common::*;
use tetris_finger::fumen;
use tetris_finger::path::{self, PathRequest};

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Value),
    ("P", "page", Kind::Value),
    ("p", "patterns", Kind::Value),
    ("pp", "patterns-path", Kind::Value),
    ("K", "kicks", Kind::Value),
    ("d", "drop", Kind::Value),
    ("H", "hold", Kind::Value),
    ("so", "specified-only", Kind::Value),
    ("c", "clear-line", Kind::Value),
    ("L", "max-layer", Kind::Value),
    ("f", "format", Kind::Value),
    ("k", "key", Kind::Value),
    ("s", "split", Kind::Value),
    ("r", "reserved", Kind::Value),
    ("fp", "field-path", Kind::Value),
    ("lp", "log-path", Kind::Value),
    ("lu", "lut", Kind::Value),
    ("o", "output-base", Kind::Value),
    ("th", "threads", Kind::Value),
    ("cb", "cached-bit", Kind::Value),
];

/// solution-finder's rule: strip the extension; an empty name or a directory gets "path".
pub fn unique_output_path(base: &str) -> PathBuf {
    let sep = base.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let mut name = match base[sep..].rfind('.') {
        Some(dot) => base[..sep + dot].to_owned(),
        None => base.to_owned(),
    };
    if name.is_empty() || name.ends_with('/') || name.ends_with('\\') {
        name.push_str("path");
    }
    PathBuf::from(format!("{name}_unique.txt"))
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("path", "list every perfect clear buildable from the patterns", SPEC));
        return Ok(());
    }
    if opts.yes_no("reserved", false)? {
        return Err("--reserved yes is not supported".to_owned());
    }
    match opts.get("format").map(str::to_ascii_lowercase).as_deref() {
        None | Some("fumen") => {}
        Some("csv") => {
            return Err("CSV output was removed: path writes one fumen (v115@...) per solution. \
                        Use `tetris-finger util fumen -M ops` to read the operations."
                .to_owned());
        }
        Some(other) => return Err(format!("Unsupported format: {other} (only fumen)")),
    }
    if let Some(layer) = opts.get("max-layer").filter(|l| *l != "1") {
        return Err(format!("--max-layer {layer} is not supported (only 1: unique)"));
    }

    let mut log = Log::new(&opts);
    let loaded = load_field(&mut opts, SPEC, true)?;
    let height = match opts.int("clear-line")? {
        Some(h) => h as usize,
        None => loaded.file_height.unwrap_or(4),
    };
    let field = loaded.field.to_field_def(height)?;
    let patterns = load_patterns(&opts)?;
    let hold = use_hold(&opts)?;
    let movement = load_movement(&opts)?;

    log.out("# Setup Field");
    log.out(field.to_text().trim_end());
    log.out("");
    log.out("# Initialize / User-defined");
    log.out(format!("Max clear lines: {}", field.height));
    log.out(format!("Using hold: {}", if hold { "use" } else { "avoid" }));
    log.out(format!("Kicks: {}", movement.rotation_system().name()));
    log.out(format!("Drop: {}", movement.drop_type().name()));
    pattern_summary(&mut log, &patterns);
    log.out("");

    let pool = thread_pool(&opts)?;
    let lut = load_lut(&opts, &field, &mut log)?;
    let request = PathRequest { field: &field, patterns, use_hold: hold, movement: &movement, lut: lut.as_ref() };
    let result = match pool.install(|| path::run(&request)) {
        Ok(r) => r,
        Err(e) => {
            log.out(e.clone());
            log.save();
            return Err(e);
        }
    };

    log.out("# Initialize / System");
    log.out(format!("Version = tetris-finger {}", super::VERSION));
    log.out(format!("Threads = {}", pool.current_num_threads()));
    log.out(format!("Need Pieces = {}", result.stats.need_pieces));
    log.out(format!("Piece pop count = {}", result.stats.pop_count));
    log.out("");
    log.out("# Search");
    log.out(format!("Candidates = {}{}", result.stats.candidates, if result.stats.used_lut { " (from LUT)" } else { "" }));
    log.out(format!("  -> time = {} ms", result.stats.search_time.as_millis()));
    log.out("");

    let unique_path = unique_output_path(opts.get("output-base").unwrap_or("output/path.csv"));
    // One fumen per solution: the field, then one page per piece in build order
    // (pieces lock and lines clear between pages, like the game).
    let base = loaded.field.clone();
    let mut text = String::new();
    for solution in &result.solutions {
        let pages = fumen::pages_from_ops(&base, &solution.operations, "");
        text.push_str(&fumen::encode(&pages));
        text.push('\n');
    }
    write_output(&unique_path, &text)?;

    log.out("# Output file");
    log.out(format!("Found path [unique] = {}", result.solutions.len()));
    log.out(format!("  -> {}", unique_path.display()));
    log.out("");
    log.out("# Finalize");
    log.out("done");
    log.save();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_names_follow_solution_finder() {
        assert_eq!(unique_output_path("output/path.csv"), PathBuf::from("output/path_unique.txt"));
        assert_eq!(unique_output_path("dir/result"), PathBuf::from("dir/result_unique.txt"));
        assert_eq!(unique_output_path("out/"), PathBuf::from("out/path_unique.txt"));
        assert_eq!(unique_output_path("a.b/c"), PathBuf::from("a.b/c_unique.txt"));
    }

    #[test]
    fn short_and_long_options() {
        let args: Vec<String> =
            ["-pp", "x.txt", "--clear-line=4", "-H", "avoid"].iter().map(|s| s.to_string()).collect();
        let m = Opts::parse(SPEC, &args).unwrap();
        assert_eq!(m.get("patterns-path"), Some("x.txt"));
        assert_eq!(m.get("clear-line"), Some("4"));
        assert_eq!(m.get("hold"), Some("avoid"));
        assert!(Opts::parse(SPEC, &["--nope".to_owned()]).is_err());
    }
}
