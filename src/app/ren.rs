//! `ren` (alias `combo`): placements that keep the combo going the longest.

use super::common::*;
use tetris_finger::field::Columns;
use tetris_finger::fumen;
use tetris_finger::pattern::{SeqDfa, Sequences};
use tetris_finger::ren::{self, RenRequest, RenSort};

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Value),
    ("P", "page", Kind::Value),
    ("fp", "field-path", Kind::Value),
    ("p", "patterns", Kind::Value),
    ("pp", "patterns-path", Kind::Value),
    ("lp", "log-path", Kind::Value),
    ("o", "output-base", Kind::Value),
    ("H", "hold", Kind::Value),
    ("K", "kicks", Kind::Value),
    ("d", "drop", Kind::Value),
    ("rt", "routes", Kind::Value),
    ("or", "order", Kind::Value),
];

pub fn run(args: &[String]) -> Result<(), String> {
    let mut opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("ren", "placements that keep the combo going the longest", SPEC));
        return Ok(());
    }
    let mut log = Log::new(&opts);
    let loaded = load_field(&mut opts, SPEC, false)?;
    let colors = loaded.field;
    let patterns = load_patterns(&opts)?;
    let sequences = Sequences::new(patterns, 64);
    let dfa = SeqDfa::new(&sequences);
    if dfa.count[0] != 1 {
        return Err("ren needs one fixed piece sequence (no '*' or '[]')".to_owned());
    }
    let pieces = dfa.sequence_at(0, 0);
    if pieces.len() > 22 {
        return Err("ren supports at most 22 pieces".to_owned());
    }
    let hold = use_hold(&opts)?;
    let movement = load_movement(&opts)?;
    let height = colors.used_height();
    if height > 22 {
        return Err("Field is too high (max 22 rows)".to_owned());
    }
    let field = Columns::from_color_field(&colors, height);

    log.out("# Setup Field");
    log.out(colors.to_text(height).trim_end());
    log.out("");
    log.out("# Initialize / User-defined");
    log.out(format!("Using hold: {}", if hold { "use" } else { "avoid" }));
    log.out(format!("Kicks: {}", movement.rotation_system().name()));
    log.out(format!("Drop: {}", movement.drop_type().name()));
    log.out(format!("Routes per state: {}", opts.get("routes").unwrap_or("1")));
    log.out(format!("Searching pieces: {}", pieces.iter().map(|p| p.name()).collect::<String>()));
    log.out("");

    let start = std::time::Instant::now();
    let routes = opts.count_or_all("routes", Some(1))?;
    let order = match opts.get("order").unwrap_or("default").to_ascii_lowercase().as_str() {
        "default" | "java" => RenSort::Default,
        "sorted" => RenSort::Sorted,
        other => return Err(format!("Unsupported order: {other} (default, sorted)")),
    };
    let request = RenRequest { field, pieces, use_hold: hold, movement: &movement, routes, order };
    let result = ren::run(&request);

    log.out("# Search");
    log.out(format!("  -> time = {} ms", start.elapsed().as_millis()));
    log.out("");
    log.out("# Output");
    let ren_count = result.clears.saturating_sub(1);
    if result.clears == 0 {
        log.out("No line clear found");
    } else {
        log.out(format!("Found solutions = {} (Max {ren_count} Ren)", result.solutions.len()));
    }

    let mut html = String::from("<!DOCTYPE html>\n<html lang=\"ja\"><head><meta charset=\"UTF-8\"><title>tetris-finger ren</title></head><body>\n");
    html.push_str(&format!("<h1>Ren Result</h1>\n<p>{} solutions</p>\n", result.solutions.len()));
    // One section per REN count, most first (like solution-finder).
    let mut current = usize::MAX;
    for s in &result.solutions {
        let ren = s.ren();
        if ren != current {
            if current != usize::MAX {
                html.push_str("</ul></section>\n");
            }
            html.push_str(&format!("<section><h2>{ren} Ren</h2><ul>\n"));
            current = ren;
        }
        let order = s
            .operations
            .iter()
            .map(|p| format!("{}-{}", p.piece.name(), p.rotation.long_name()))
            .collect::<Vec<_>>()
            .join(" ");
        let pages = fumen::pages_from_ops(&colors, &s.operations, "");
        let data = fumen::encode(&pages);
        html.push_str(&format!("<li><a href=\"{}\" target=\"_blank\">{order}</a></li>\n", fumen::url(&data)));
    }
    if current != usize::MAX {
        html.push_str("</ul></section>\n");
    }
    html.push_str("</body></html>\n");
    let out = with_extension(opts.get("output-base").unwrap_or("output/ren.html"), "html");
    write_output(&out, &html)?;
    log.out(format!("  -> {}", out.display()));
    log.out("");
    log.out("# Finalize");
    log.out("done");
    log.save();
    Ok(())
}
