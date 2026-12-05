//! `percent`: perfect-clear success rate over all sequences of the patterns.

use super::common::*;
use tetris_finger::percent::{self, PercentRequest, PercentResult};
use tetris_finger::piece::Piece;

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Value),
    ("P", "page", Kind::Value),
    ("p", "patterns", Kind::Value),
    ("pp", "patterns-path", Kind::Value),
    ("H", "hold", Kind::Value),
    ("K", "kicks", Kind::Value),
    ("d", "drop", Kind::Value),
    ("c", "clear-line", Kind::Value),
    ("td", "tree-depth", Kind::Value),
    ("fc", "failed-count", Kind::Value),
    ("th", "threads", Kind::Value),
    ("fp", "field-path", Kind::Value),
    ("lp", "log-path", Kind::Value),
    ("lu", "lut", Kind::Value),
];

fn seq_name(pieces: &[Piece]) -> String {
    pieces.iter().map(|p| p.name()).collect()
}

fn tree(log: &mut Log, result: &PercentResult, prefix: &mut Vec<Piece>, depth: usize) {
    if prefix.len() >= depth {
        return;
    }
    for piece in Piece::ALL {
        prefix.push(piece);
        if let Some((ok, total)) = result.prefix_rate(prefix)
            && total > 0
        {
            log.out(format!(
                "{}∟ {} -> {:.2} %",
                "  ".repeat(prefix.len() - 1),
                seq_name(prefix),
                ok as f64 * 100.0 / total as f64
            ));
            tree(log, result, prefix, depth);
        }
        prefix.pop();
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("percent", "perfect clear success rate", SPEC));
        return Ok(());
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
    let tree_depth = opts.int("tree-depth")?.unwrap_or(3).max(0) as usize;
    let failed_count = match opts.int("failed-count")?.unwrap_or(100) {
        n if n < 0 => usize::MAX,
        n => n as usize,
    };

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
    let request = PercentRequest { field: &field, patterns, use_hold: hold, movement: &movement, lut: lut.as_ref() };
    let result = match pool.install(|| percent::run(&request)) {
        Ok(r) => r,
        Err(e) => {
            log.out(e.clone());
            log.save();
            return Err(e);
        }
    };

    log.out("# Initialize / System");
    log.out(format!("Threads = {}", pool.current_num_threads()));
    log.out(format!("Version = tetris-finger {}", super::VERSION));
    log.out(format!("Necessary Pieces = {}", result.need_pieces));
    log.out("");
    log.out("# Enumerate pieces");
    log.out(format!("Piece pop count = {}", result.pop_count));
    log.out(format!("Searching pattern size (duplicate) = {}", result.dfa.count_with_duplicates));
    log.out(format!("Searching pattern size ( no dup. ) = {}", result.total()));
    log.out("");
    log.out("# Search");
    log.out(format!("Piece sets = {}, fields = {}", result.piece_sets, result.fields));
    log.out(format!("  -> time = {} ms", result.search_time.as_millis()));
    log.out("");
    log.out("# Output");
    let (ok, total) = (result.succeeded(), result.total());
    let rate = if total == 0 { 0.0 } else { ok as f64 * 100.0 / total as f64 };
    log.out(format!("success = {rate:.2}% ({ok}/{total})"));
    log.out("");
    if tree_depth > 0 {
        log.out(format!("Success pattern tree [Head {tree_depth} pieces]:"));
        log.out(format!("* -> {rate:.2} %"));
        tree(&mut log, &result, &mut Vec::new(), tree_depth);
        log.out("");
    }
    log.out("-------------------");
    let failures = result.failures(failed_count);
    log.out(format!(
        "Fail pattern (max. {})",
        if failed_count == usize::MAX { "all".to_owned() } else { failed_count.to_string() }
    ));
    for f in &failures {
        log.out(format!("[{}]", f.iter().map(|p| p.name().to_string()).collect::<Vec<_>>().join(", ")));
    }
    log.out("");
    log.out("# Finalize");
    log.out("done");
    log.save();
    Ok(())
}
