//! `cover`: which sequences can build each given setup, and how much they cover together.

use super::common::*;
use tetris_finger::cover::{self, CoverOptions, CoverSetup, Mode};
use tetris_finger::fumen;
use tetris_finger::percent::Bits;
use tetris_finger::piece::Piece;

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Multi),
    ("p", "patterns", Kind::Value),
    ("pp", "patterns-path", Kind::Value),
    ("H", "hold", Kind::Value),
    ("K", "kicks", Kind::Value),
    ("d", "drop", Kind::Value),
    ("m", "mirror", Kind::Value),
    ("M", "mode", Kind::Value),
    ("s", "sort", Kind::Value),
    ("a", "accum", Kind::Value),
    ("sb", "starting-b2b", Kind::Value),
    ("P", "priority", Kind::Value),
    ("l", "last-sd", Kind::Value),
    ("ms", "max-softdrop", Kind::Value),
    ("mc", "max-clearline", Kind::Value),
    ("fp", "field-path", Kind::Value),
    ("lp", "log-path", Kind::Value),
    ("o", "output-base", Kind::Value),
    ("th", "threads", Kind::Value),
];

fn pct(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { a as f64 * 100.0 / b as f64 }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("cover", "sequences that can build each setup", SPEC));
        return Ok(());
    }
    let mut log = Log::new(&opts);
    let inputs: Vec<String> = match opts.all("tetfu") {
        Some(v) => v.to_vec(),
        None => {
            let path = opts.get("field-path").unwrap_or("input/field.txt");
            std::fs::read_to_string(path)
                .map_err(|e| format!("Cannot open {path}: {e}"))?
                .split_whitespace()
                .filter(|s| s.contains("115@"))
                .map(str::to_owned)
                .collect()
        }
    };
    if inputs.is_empty() {
        return Err("Specify setups with --tetfu".to_owned());
    }
    let mirror = opts.yes_no("mirror", false)?;
    let mut setups: Vec<CoverSetup> = Vec::new();
    for input in &inputs {
        setups.push(cover::setup_from_fumen(input, false)?);
        if mirror {
            setups.push(cover::setup_from_fumen(input, true)?);
        }
    }
    let patterns = load_patterns(&opts)?;
    let hold = use_hold(&opts)?;
    let tspin_drop = opts.get("drop").and_then(cover::TSpinDrop::parse);
    let movement = if tspin_drop.is_some() {
        tetris_finger::reach::Movement::new(
            tetris_finger::kicks::RotationSystem::load(opts.get("kicks").unwrap_or("srs"))?,
            tetris_finger::reach::DropType::Softdrop,
        )?
    } else {
        load_movement(&opts)?
    };
    let mode = Mode::parse(opts.get("mode").unwrap_or("normal"))?;
    let starting_b2b = opts.int("starting-b2b")?.unwrap_or(0).clamp(0, 255) as u8;
    let options = CoverOptions {
        mode,
        max_softdrop: opts.int("max-softdrop")?.filter(|&v| v >= 0).map(|v| v.min(255) as u8),
        max_clearline: opts.int("max-clearline")?.filter(|&v| v >= 0).map(|v| v.min(255) as u8),
        last_sd: opts.int("last-sd")?.unwrap_or(0).clamp(0, 255) as u8,
        use_hold: hold,
        starting_b2b,
        tspin_drop,
    };
    let priority = opts.yes_no("priority", false)?;

    log.out("# Setup");
    log.out(format!("Using hold: {}", if hold { "use" } else { "avoid" }));
    log.out(format!("Drop: {}", movement.drop_type().name()));
    log.out(format!("Mode: {}", opts.get("mode").unwrap_or("normal")));
    log.out(format!("StartingB2B: {starting_b2b}"));
    log.out(format!("Priority: {}", if priority { "yes" } else { "no" }));
    pattern_summary(&mut log, &patterns);
    log.out("");

    let pool = thread_pool(&opts)?;
    let start = std::time::Instant::now();
    let dfa = cover::sequence_dfa(&patterns);
    let total = dfa.count[0];
    let mut results: Vec<Bits> = pool.install(|| setups.iter().map(|s| cover::cover_bits(s, &movement, &dfa, &options)).collect());
    if priority {
        // Only the first setup (in input order, a mirror right after its original) that builds a sequence counts.
        let mut taken = vec![0u64; total.div_ceil(64) as usize];
        for bits in &mut results {
            for (w, t) in bits.words.iter_mut().zip(taken.iter_mut()) {
                let own = *w;
                *w = own & !*t;
                *t |= own;
            }
        }
    }
    let counts: Vec<u64> = results.iter().map(|b| b.count_range(0, total)).collect();

    let mut order: Vec<usize> = (0..setups.len()).collect();
    match opts.get("sort").unwrap_or("input").to_ascii_lowercase().as_str() {
        "input" => {}
        "success" | "success-desc" => order.sort_by(|&a, &b| counts[b].cmp(&counts[a])),
        "success-asc" => order.sort_by(|&a, &b| counts[a].cmp(&counts[b])),
        other => return Err(format!("Unsupported sort: {other}")),
    }
    let accum = opts.yes_no("accum", false)?;

    log.out("# Search");
    log.out(format!("  -> time = {} ms", start.elapsed().as_millis()));
    log.out("");
    log.out("# Output");
    log.out("success:");
    let words = total.div_ceil(64) as usize;
    let mut or = vec![0u64; words];
    let mut and = vec![u64::MAX; words];
    let ones = |v: &[u64]| -> u64 { Bits { words: v.to_vec(), len: total }.count_range(0, total) };
    for &i in &order {
        for (k, w) in results[i].words.iter().enumerate() {
            or[k] |= w;
            and[k] &= w;
        }
        let name = if setups[i].mirrored { format!("{} (mirror)", fumen::url(&inputs[i / 2])) } else { fumen::url(&inputs[if mirror { i / 2 } else { i }]) };
        let acc = if accum { format!(" (accum. OR={}, AND={})", ones(&or), ones(&and)) } else { String::new() };
        log.out(format!("{:.2} % [{}/{}]{acc}: {name}", pct(counts[i], total), counts[i], total));
    }
    let (o, a) = (ones(&or), ones(&and));
    log.out(">>>");
    log.out(format!("OR  = {:.2} % [{o}/{total}]", pct(o, total)));
    log.out(format!("AND = {:.2} % [{a}/{total}]", pct(a, total)));
    log.out("");

    // CSV: one row per sequence.
    let mut csv = String::from("sequence");
    for &i in &order {
        csv.push(',');
        let data = inputs[if mirror { i / 2 } else { i }].split("115@").nth(1).unwrap_or("");
        csv.push_str(data);
        if setups[i].mirrored {
            csv.push_str(" (mirror)");
        }
    }
    csv.push('\n');
    for index in 0..total {
        let seq: String = dfa.sequence_at(0, index).iter().map(|p: &Piece| p.name()).collect();
        csv.push_str(&seq);
        for &i in &order {
            csv.push_str(if results[i].get(index) { ",O" } else { ",X" });
        }
        csv.push('\n');
    }
    let out = with_extension(opts.get("output-base").unwrap_or("output/cover.csv"), "csv");
    write_output(&out, &csv)?;
    log.out(format!("  -> {}", out.display()));
    log.out("");
    log.out("# Finalize");
    log.out("done");
    log.save();
    Ok(())
}
