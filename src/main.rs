use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tetris_finger::field::FieldDef;
use tetris_finger::kicks::RotationSystem;
use tetris_finger::path::{self, PathRequest};
use tetris_finger::pattern::parse_patterns;
use tetris_finger::reach::{DropType, Movement};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `(short, long, takes value)` — names follow solution-finder so existing scripts keep working.
const PATH_OPTIONS: &[(&str, &str, bool)] = &[
    ("h", "help", false),
    ("t", "tetfu", true),
    ("P", "page", true),
    ("p", "patterns", true),
    ("pp", "patterns-path", true),
    ("K", "kicks", true),
    ("d", "drop", true),
    ("H", "hold", true),
    ("so", "specified-only", true),
    ("c", "clear-line", true),
    ("L", "max-layer", true),
    ("f", "format", true),
    ("k", "key", true),
    ("s", "split", true),
    ("r", "reserved", true),
    ("fp", "field-path", true),
    ("lp", "log-path", true),
    ("o", "output-base", true),
    ("th", "threads", true),
    ("cb", "cached-bit", true),
];

fn usage() -> String {
    format!(
        "tetris-finger {VERSION} — perfect clear path search (solution-finder compatible)

USAGE:
    tetris-finger path [OPTIONS]

OPTIONS:
    -fp, --field-path <path>     Field file (default: input/field.txt)
    -c,  --clear-line <n>        Clear line, overrides the field file (1..=10)
    -p,  --patterns <def>        Patterns, ';' separated (e.g. 'T,*p6')
    -pp, --patterns-path <path>  Patterns file (default: input/patterns.txt)
    -H,  --hold <use|avoid>      Use hold (default: use)
    -d,  --drop <type>           softdrop (default), harddrop, softdrop180
    -K,  --kicks <name|@file>    srs (default), nokicks, or a .properties kick file
    -o,  --output-base <path>    Output base (default: output/path.csv → output/path_unique.csv)
    -f,  --format <csv>          Output format (only csv is supported)
    -k,  --key <none>            Accepted for compatibility (csv output never uses it)
    -L,  --max-layer <1>         Accepted for compatibility (only unique output: 1)
    -th, --threads <n>           Worker threads (<= 0: all cores)
    -lp, --log-path <path>       Log file (default: output/last_output.txt)
    -h,  --help                  Show this help
"
    )
}

fn parse_args(args: &[String]) -> Result<HashMap<&'static str, String>, String> {
    let mut map = HashMap::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (name, inline_value) = if let Some(long) = arg.strip_prefix("--") {
            match long.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (long, None),
            }
        } else if let Some(short) = arg.strip_prefix('-') {
            (short, None)
        } else {
            return Err(format!("Unexpected argument: {arg}"));
        };
        let &(_, long, takes_value) = PATH_OPTIONS
            .iter()
            .find(|(s, l, _)| if arg.starts_with("--") { *l == name } else { *s == name })
            .ok_or_else(|| format!("Unknown option: {arg}"))?;
        let value = if takes_value {
            match inline_value {
                Some(v) => v,
                None => {
                    i += 1;
                    args.get(i).cloned().ok_or_else(|| format!("Option {arg} needs a value"))?
                }
            }
        } else {
            String::new()
        };
        map.insert(long, value);
        i += 1;
    }
    Ok(map)
}

/// solution-finder's rule: strip the extension; an empty name or a directory gets "path".
fn unique_output_path(base: &str) -> PathBuf {
    let sep = base.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let mut name = match base[sep..].rfind('.') {
        Some(dot) => base[..sep + dot].to_owned(),
        None => base.to_owned(),
    };
    if name.is_empty() || name.ends_with('/') || name.ends_with('\\') {
        name.push_str("path");
    }
    PathBuf::from(format!("{name}_unique.csv"))
}

struct Log {
    lines: Vec<String>,
}

impl Log {
    fn out(&mut self, line: impl Into<String>) {
        let line = line.into();
        println!("{line}");
        self.lines.push(line);
    }

    fn save(&self, path: &Path) {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut file) = fs::File::create(path) {
            for line in &self.lines {
                let _ = writeln!(file, "{line}");
            }
        }
    }
}

fn run_path(args: &[String]) -> Result<(), String> {
    let opts = parse_args(args)?;
    if opts.contains_key("help") {
        print!("{}", usage());
        return Ok(());
    }
    if opts.contains_key("tetfu") {
        return Err("--tetfu is not supported yet; use --field-path with a text field".to_owned());
    }
    if let Some(v) = opts.get("reserved").filter(|v| matches!(v.to_ascii_lowercase().as_str(), "yes" | "true")) {
        return Err(format!("--reserved {v} is not supported yet"));
    }
    if let Some(format) = opts.get("format").filter(|f| !f.eq_ignore_ascii_case("csv")) {
        return Err(format!("Unsupported format: {format} (only csv is supported)"));
    }
    if let Some(layer) = opts.get("max-layer").filter(|l| l.as_str() != "1") {
        return Err(format!("--max-layer {layer} is not supported yet (only 1: unique)"));
    }

    let log_path = PathBuf::from(opts.get("log-path").map_or("output/last_output.txt", String::as_str));
    let mut log = Log { lines: Vec::new() };

    let clear_line = opts
        .get("clear-line")
        .map(|v| v.parse::<usize>().map_err(|_| format!("Invalid clear-line: {v}")))
        .transpose()?;
    let field_path = opts.get("field-path").map_or("input/field.txt", String::as_str);
    let field_text =
        fs::read_to_string(field_path).map_err(|e| format!("Cannot open field file {field_path}: {e}"))?;
    let field = FieldDef::parse_text(&field_text, clear_line)?;

    let patterns = match opts.get("patterns") {
        Some(p) => parse_patterns(p.split(';'))?,
        None => {
            let path = opts.get("patterns-path").map_or("input/patterns.txt", String::as_str);
            let text = fs::read_to_string(path).map_err(|e| format!("Cannot open patterns file {path}: {e}"))?;
            parse_patterns(text.lines())?
        }
    };

    let use_hold = match opts.get("hold").map(|s| s.to_ascii_lowercase()) {
        None => true,
        Some(v) if matches!(v.as_str(), "use" | "yes" | "true") => true,
        Some(v) if matches!(v.as_str(), "avoid" | "no" | "false") => false,
        Some(v) => return Err(format!("Invalid hold: {v}")),
    };
    let drop = DropType::parse(opts.get("drop").map_or("softdrop", String::as_str))?;
    let kicks = RotationSystem::load(opts.get("kicks").map_or("srs", String::as_str))?;
    let threads = match opts.get("threads") {
        Some(v) => v.parse::<i64>().map_err(|_| format!("Invalid threads: {v}"))?,
        None => -1,
    };
    let movement = Movement::new(kicks, drop)?;

    log.out("# Setup Field");
    log.out(field.to_text().trim_end());
    log.out("");
    log.out("# Initialize / User-defined");
    log.out(format!("Max clear lines: {}", field.height));
    log.out(format!("Using hold: {}", if use_hold { "use" } else { "avoid" }));
    log.out(format!("Kicks: {}", movement.rotation_system().name()));
    log.out(format!("Drop: {}", drop.name()));
    log.out("Searching patterns:");
    for p in patterns.iter().take(5) {
        log.out(format!("  {}", p.source));
    }
    if patterns.len() > 5 {
        log.out(format!("  ... and more, total {} lines", patterns.len()));
    }
    log.out("");

    let mut pool = rayon::ThreadPoolBuilder::new();
    if threads > 0 {
        pool = pool.num_threads(threads as usize);
    }
    let pool = pool.build().map_err(|e| format!("Cannot start threads: {e}"))?;

    let request = PathRequest { field: &field, patterns, use_hold, movement: &movement };
    let result = pool.install(|| path::run(&request));
    let result = match result {
        Ok(r) => r,
        Err(e) => {
            log.out(e.clone());
            log.save(&log_path);
            return Err(e);
        }
    };

    log.out("# Initialize / System");
    log.out(format!("Version = tetris-finger {VERSION}"));
    log.out(format!("Threads = {}", pool.current_num_threads()));
    log.out(format!("Need Pieces = {}", result.stats.need_pieces));
    log.out(format!("Piece pop count = {}", result.stats.pop_count));
    log.out("");
    log.out("# Search");
    log.out(format!("Candidates = {}", result.stats.candidates));
    log.out(format!("  -> time = {} ms", result.stats.search_time.as_millis()));
    log.out("");

    let output_base = opts.get("output-base").map_or("output/path.csv", String::as_str);
    let unique_path = unique_output_path(output_base);
    if let Some(parent) = unique_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    let mut text = String::new();
    for solution in &result.solutions {
        text.push_str(&solution.to_csv_line());
        text.push('\n');
    }
    fs::write(&unique_path, text).map_err(|e| format!("Failed to output file {}: {e}", unique_path.display()))?;

    log.out("# Output file");
    log.out(format!("Found path [unique] = {}", result.solutions.len()));
    log.out(format!("  -> {}", unique_path.display()));
    log.out("");
    log.out("# Finalize");
    log.out("done");
    log.save(&log_path);
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("path") => run_path(&args[1..]),
        Some("-v" | "--version" | "version") => {
            println!("tetris-finger {VERSION}");
            Ok(())
        }
        None | Some("-h" | "--help" | "help") => {
            print!("{}", usage());
            Ok(())
        }
        Some(other) => Err(format!("Unknown command: {other} (supported: path)")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_names_follow_solution_finder() {
        assert_eq!(unique_output_path("output/path.csv"), PathBuf::from("output/path_unique.csv"));
        assert_eq!(unique_output_path("dir/result"), PathBuf::from("dir/result_unique.csv"));
        assert_eq!(unique_output_path("out/"), PathBuf::from("out/path_unique.csv"));
        assert_eq!(unique_output_path("a.b/c"), PathBuf::from("a.b/c_unique.csv"));
    }

    #[test]
    fn short_and_long_options() {
        let args: Vec<String> =
            ["-pp", "x.txt", "--clear-line=4", "-H", "avoid"].iter().map(|s| s.to_string()).collect();
        let m = parse_args(&args).unwrap();
        assert_eq!(m["patterns-path"], "x.txt");
        assert_eq!(m["clear-line"], "4");
        assert_eq!(m["hold"], "avoid");
        assert!(parse_args(&["--nope".to_owned()]).is_err());
    }
}
