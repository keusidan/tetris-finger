//! `nextbag`: in how many orders of the next bag can a T-spin be made from each field?

use super::common::*;
use tetris_finger::field::Columns;
use tetris_finger::fumen;
use tetris_finger::nextbag::{self, Goal, ORDERS};

pub const SPEC: Spec = &[
    ("h", "help", Kind::Flag),
    ("t", "tetfu", Kind::Multi),
    ("i", "input", Kind::Value),
    ("K", "kicks", Kind::Value),
    ("d", "drop", Kind::Value),
    ("l", "lines", Kind::Value),
    ("m", "mini", Kind::Value),
    ("ht", "height", Kind::Value),
    ("cb", "clears-before", Kind::Value),
    ("g", "gpu", Kind::Flag),
    ("gd", "gpu-device", Kind::Value),
    ("th", "threads", Kind::Value),
];

const ABOUT: &str = "bag orders (of 5040, hold, all known) that reach a T-spin from each field

    Each field is a fumen's last page with its piece placed and full rows cleared. One line per
    field on stdout: fumen, orders that succeed, 5040.
    -t / -i       fumens (several), or a file with one fumen per line
    -l            rows the T-spin clears (default 2: T-spin double)
    -m yes|no     accept T-spin minis (default no)
    -ht           the other pieces stay below this many rows (default 6)
    -cb yes|no    rows may be cleared before the T (default yes)
    -g            run on an NVIDIA GPU (build with --features gpu); fields up to 6 rows,
                  softdrop / softdrop180; -gd picks the device (default 0)";

pub fn run(args: &[String]) -> Result<(), String> {
    let opts = Opts::parse(SPEC, args)?;
    if opts.has("help") {
        print!("{}", help_text("nextbag", ABOUT, SPEC));
        return Ok(());
    }
    let mut inputs: Vec<String> = opts.all("tetfu").map(|v| v.to_vec()).unwrap_or_default();
    if let Some(path) = opts.get("input") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot open {path}: {e}"))?;
        inputs.extend(
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned),
        );
    }
    if inputs.is_empty() {
        return Err("nextbag needs fumens (-t) or a file of fumens (-i)".to_owned());
    }
    let movement = load_movement(&opts)?;
    let goal = Goal {
        lines: opts.int("lines")?.unwrap_or(2).clamp(1, 4) as u32,
        mini: opts.yes_no("mini", false)?,
        height: opts.int("height")?.unwrap_or(6).clamp(1, 24) as usize,
        clears_before: opts.yes_no("clears-before", true)?,
    };
    let fields: Vec<Columns> = inputs
        .iter()
        .map(|f| {
            let pages = fumen::decode(f.split('?').next().unwrap_or(f))?;
            let page = pages.last().ok_or("empty fumen")?;
            Ok(nextbag::field_after(
                &page.field,
                page.op.map(|o| o.placement()),
            ))
        })
        .collect::<Result<_, String>>()?;
    let print = |f: &str, bits: &[u64]| {
        println!(
            "{f}\t{}\t{ORDERS}",
            bits.iter().map(|w| w.count_ones()).sum::<u32>()
        );
    };
    if opts.has("gpu") {
        return run_gpu(&opts, &movement, &goal, &inputs, &fields, print);
    }
    let pool = thread_pool(&opts)?;
    pool.install(|| {
        use rayon::prelude::*;
        let done: Vec<(usize, Vec<u64>)> = fields
            .par_iter()
            .enumerate()
            .map(|(i, f)| {
                let bits = nextbag::orders(&movement, f, &goal);
                print(&inputs[i], &bits);
                (i, bits)
            })
            .collect();
        std::mem::drop(done);
    });
    Ok(())
}

#[cfg(feature = "gpu")]
fn run_gpu(
    opts: &Opts,
    movement: &tetris_finger::reach::Movement,
    goal: &Goal,
    inputs: &[String],
    fields: &[Columns],
    print: impl Fn(&str, &[u64]),
) -> Result<(), String> {
    use tetris_finger::nextbag::gpu::{Runner, cuda::Cuda};
    let ordinal = opts.int("gpu-device")?.unwrap_or(0).max(0) as usize;
    eprintln!("GPU {ordinal}: {}", Cuda::device_name(ordinal)?);
    let mut runner = Runner::new(Cuda::new(ordinal)?, movement, goal)?;
    for (f, field) in inputs.iter().zip(fields) {
        let bits = runner.orders(field)?;
        print(f, &bits);
    }
    Ok(())
}

#[cfg(not(feature = "gpu"))]
fn run_gpu(
    _: &Opts,
    _: &tetris_finger::reach::Movement,
    _: &Goal,
    _: &[String],
    _: &[Columns],
    _: impl Fn(&str, &[u64]),
) -> Result<(), String> {
    Err("this build has no GPU support (cargo build --release --features gpu)".to_owned())
}
