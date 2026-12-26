//! `percent`: perfect-clear success rate over all sequences of the patterns.

use super::common::*;
use rustc_hash::FxHashSet;
use tetris_finger::pattern::Pattern;
use tetris_finger::percent::{self, PercentRequest, PercentResult};
use tetris_finger::piece::Piece;

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Value),
    ("P", "page", Kind::Value),
    ("p", "patterns", Kind::Value),
    ("pp", "patterns-path", Kind::Value),
    ("H", "hold", Kind::Value),
    ("n", "next", Kind::Value),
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

/// Upper bound of enumerated sequences for reproducing solution-finder's failure order.
const JAVA_ORDER_LIMIT: u128 = 6_000_000;

/// solution-finder lists failures in the iteration order of a `HashSet<LongPieces>` filled while
/// enumerating the patterns. Reproduced here: bucket of the spread hash in the final table, ties in
/// insertion order. (Not reproduced: Java's tree bins for 8+ collisions in one bucket.)
/// Returns `None` when the patterns are too large to enumerate.
fn java_order_failures(patterns: &[Pattern], result: &PercentResult, limit: usize) -> Option<Vec<Vec<Piece>>> {
    if patterns.iter().map(super::seq::sequence_count).sum::<u128>() > JAVA_ORDER_LIMIT {
        return None;
    }
    if result.succeeded() == result.total() {
        return Some(Vec::new());
    }
    let pop = result.pop_count;
    let mut seen: FxHashSet<u64> = FxHashSet::default();
    let mut entries: Vec<(u64, Vec<Piece>)> = Vec::new();
    for pattern in patterns {
        super::seq::for_each_sequence(pattern, |s| {
            let s = &s[..pop.min(s.len())];
            let key = s.iter().rev().fold(0u64, |acc, p| acc * 7 + p.index() as u64);
            if seen.insert(key) {
                entries.push((key, s.to_vec()));
            }
        });
    }
    let mut capacity = 16usize;
    while entries.len() > capacity / 4 * 3 {
        capacity *= 2;
    }
    let bucket = |key: u64| {
        let h = (key ^ (key >> 32)) as u32;
        ((h ^ (h >> 16)) as usize) & (capacity - 1)
    };
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| (bucket(entries[i].0), i));
    let mut out = Vec::new();
    for i in order {
        if out.len() >= limit {
            break;
        }
        let seq = &entries[i].1;
        let (q, offset) = percent::prefix_position(&result.dfa, seq)?;
        let _ = q;
        if !result.success.get(offset) {
            out.push(seq.clone());
        }
    }
    Some(out)
}

/// Pieces seen after the one in play unless `--next` says otherwise.
const NEXT: usize = 5;

/// `--next`: a number, or `all` (`None`) for the whole order known in advance.
fn next_pieces(opts: &Opts) -> Result<Option<usize>, String> {
    match opts.get("next").map(|v| v.trim().to_ascii_lowercase()) {
        None => Ok(Some(NEXT)),
        Some(v) if v == "all" => Ok(None),
        Some(v) => v.parse().map(Some).map_err(|_| format!("Invalid --next: {v} (a number, or 'all')")),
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
    let next = next_pieces(&opts)?;
    let movement = load_movement(&opts)?;
    let tree_depth = opts.int("tree-depth")?.unwrap_or(3);
    let failed_count = opts.int("failed-count")?.unwrap_or(100);

    log.out("# Setup Field");
    log.out(field.to_text().trim_end());
    log.out("");
    log.out("# Initialize / User-defined");
    log.out(format!("Max clear lines: {}", field.height));
    log.out(format!("Using hold: {}", if hold { "use" } else { "avoid" }));
    log.out(format!("Kicks: {}", movement.rotation_system().name()));
    log.out(format!("Drop: {}", movement.drop_type().name()));
    if let Some(next) = next {
        log.out(format!("Next: {next}"));
    }
    pattern_summary(&mut log, &patterns);
    log.out("");

    let pool = thread_pool(&opts)?;
    let lut = load_lut(&opts, &field, &mut log)?;
    let request = PercentRequest { field: &field, patterns, use_hold: hold, next, movement: &movement, lut: lut.as_ref() };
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
    if request.patterns.first().is_some_and(|p| result.pop_count < p.len()) {
        log.out("");
        log.out("####################################################################");
        log.out("WARNING: Inputted pieces is more than 'necessary blocks'.");
        log.out("         Because reduce unnecessary pieces,");
        log.out("         there is a possibility of getting no expected percentages.");
        log.out("####################################################################");
        log.out("");
    }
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
    // Like solution-finder: the depth is capped by the pieces of the patterns; a negative depth is unlimited.
    let pieces_depth = request.patterns.first().map_or(0, |p| p.len()) as i64;
    let tree_depth = if pieces_depth < tree_depth { pieces_depth } else { tree_depth };
    log.out(format!("Success pattern tree [Head {tree_depth} pieces]:"));
    let roots = Piece::ALL.iter().filter(|&&p| result.prefix_rate(&[p]).is_some_and(|(_, t)| t > 0)).count();
    if roots > 1 {
        log.out(format!("* -> {rate:.2} %"));
    }
    tree(&mut log, &result, &mut Vec::new(), if tree_depth < 0 { usize::MAX } else { tree_depth as usize });
    log.out("");
    log.out("-------------------");
    if failed_count != 0 {
        let limit = if failed_count < 0 { usize::MAX } else { failed_count as usize };
        let failures = java_order_failures(&request.patterns, &result, limit).unwrap_or_else(|| result.failures(limit));
        log.out(if failed_count < 0 { "Fail pattern (all)".to_owned() } else { format!("Fail pattern (max. {failed_count})") });
        for f in &failures {
            log.out(format!("[{}]", f.iter().map(|p| p.name().to_string()).collect::<Vec<_>>().join(", ")));
        }
        if failures.is_empty() {
            log.out("nothing");
        }
    }
    log.out("");
    log.out("# Finalize");
    log.out("done");
    log.save();
    Ok(())
}
