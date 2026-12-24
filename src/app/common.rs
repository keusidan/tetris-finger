//! Shared command-line handling: options, field / pattern loading, logging.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use tetris_finger::colorfield::{ColorField, FUMEN_HEIGHT};
use tetris_finger::fumen;
use tetris_finger::kicks::RotationSystem;
use tetris_finger::pattern::{Pattern, parse_patterns};
use tetris_finger::reach::{DropType, Movement};

/// `(short, long, kind)`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Flag,
    Value,
    /// Takes every following argument that does not look like an option.
    Multi,
}

pub type Spec = &'static [(&'static str, &'static str, Kind)];

pub struct Opts {
    values: HashMap<&'static str, Vec<String>>,
    /// Options read from a fumen comment; command-line options take priority.
    fallback: HashMap<&'static str, Vec<String>>,
}

fn looks_like_option(arg: &str) -> bool {
    let mut chars = arg.chars();
    chars.next() == Some('-') && chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '-')
}

/// `bare`: the option that takes arguments without a name.
fn parse_into(spec: Spec, args: &[String], bare: Option<&'static str>) -> Result<HashMap<&'static str, Vec<String>>, String> {
    let mut map: HashMap<&'static str, Vec<String>> = HashMap::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (name, inline_value, long) = if let Some(long) = arg.strip_prefix("--") {
            match long.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned()), true),
                None => (long, None, true),
            }
        } else if let Some(short) = arg.strip_prefix('-') {
            (short, None, false)
        } else if let Some(bare) = bare {
            map.entry(bare).or_default().push(arg.clone());
            i += 1;
            continue;
        } else {
            return Err(format!("Unexpected argument: {arg}"));
        };
        let &(_, long_name, kind) = spec
            .iter()
            .find(|(s, l, _)| if long { *l == name } else { *s == name })
            .ok_or_else(|| format!("Unknown option: {arg}"))?;
        let mut values = Vec::new();
        match (kind, inline_value) {
            (Kind::Flag, _) => {}
            (_, Some(v)) => values.push(v),
            (Kind::Value, None) => {
                i += 1;
                values.push(args.get(i).cloned().ok_or_else(|| format!("Option {arg} needs a value"))?);
            }
            (Kind::Multi, None) => {
                while i + 1 < args.len() && !looks_like_option(&args[i + 1]) {
                    i += 1;
                    values.push(args[i].clone());
                }
                if values.is_empty() {
                    return Err(format!("Option {arg} needs a value"));
                }
            }
        }
        map.entry(long_name).or_default().extend(values);
        i += 1;
    }
    Ok(map)
}

impl Opts {
    pub fn parse(spec: Spec, args: &[String]) -> Result<Opts, String> {
        Ok(Opts { values: parse_into(spec, args, None)?, fallback: HashMap::new() })
    }

    /// Like `parse`, with arguments that have no option name as values of `bare`.
    pub fn parse_with_bare(spec: Spec, args: &[String], bare: &'static str) -> Result<Opts, String> {
        Ok(Opts { values: parse_into(spec, args, Some(bare))?, fallback: HashMap::new() })
    }

    /// Add options from a fumen comment (ignored if they do not parse).
    pub fn add_fallback(&mut self, spec: Spec, args: &[String]) {
        if let Ok(map) = parse_into(spec, args, None) {
            for (k, v) in map {
                self.fallback.entry(k).or_insert(v);
            }
        }
    }

    pub fn has(&self, long: &str) -> bool {
        self.values.contains_key(long) || self.fallback.contains_key(long)
    }

    pub fn all(&self, long: &str) -> Option<&[String]> {
        self.values.get(long).or_else(|| self.fallback.get(long)).map(|v| v.as_slice())
    }

    pub fn get(&self, long: &str) -> Option<&str> {
        self.all(long).and_then(|v| v.last()).map(String::as_str)
    }

    pub fn int(&self, long: &str) -> Result<Option<i64>, String> {
        self.get(long).map(|v| v.trim().parse::<i64>().map_err(|_| format!("Invalid --{long}: {v}"))).transpose()
    }

    /// A count option: a positive number, or `all` / `0` for no limit. `default` applies when the
    /// option is absent.
    pub fn count_or_all(&self, long: &str, default: Option<usize>) -> Result<Option<usize>, String> {
        match self.get(long).map(|s| s.trim().to_ascii_lowercase()) {
            None => Ok(default),
            Some(v) if v == "all" || v == "0" => Ok(None),
            Some(v) => match v.parse::<usize>() {
                Ok(n) => Ok(Some(n)),
                Err(_) => Err(format!("Invalid --{long}: {v} (a number, or 'all')")),
            },
        }
    }

    pub fn yes_no(&self, long: &str, default: bool) -> Result<bool, String> {
        match self.get(long).map(|s| s.to_ascii_lowercase()) {
            None => Ok(default),
            Some(v) if matches!(v.as_str(), "yes" | "true" | "use" | "on" | "1") => Ok(true),
            Some(v) if matches!(v.as_str(), "no" | "false" | "avoid" | "off" | "0") => Ok(false),
            Some(v) => Err(format!("Invalid --{long}: {v}")),
        }
    }
}

/// A field loaded from `--tetfu` or `--field-path`.
pub struct LoadedField {
    pub field: ColorField,
    /// Clear line / height from the first line of a field file, if any.
    pub file_height: Option<usize>,
}

/// Load the field, merging options from the fumen comment into `opts`.
pub fn load_field(opts: &mut Opts, spec: Spec, require_height_line: bool) -> Result<LoadedField, String> {
    if let Some(data) = opts.get("tetfu").map(str::to_owned) {
        let pages = fumen::decode(&data)?;
        let page = opts.int("page")?.unwrap_or(1);
        if page < 1 || page as usize > pages.len() {
            return Err(format!("Page of fumen is out of range: page={page}, pages={}", pages.len()));
        }
        let page = &pages[page as usize - 1];
        let comment = page.comment.trim();
        let comment_args: Vec<String> = if let Some(rest) = comment.strip_prefix("#Q=") {
            let pieces: String = rest
                .to_ascii_uppercase()
                .chars()
                .filter(|c| "TIOSZLJ*".contains(*c))
                .collect();
            vec!["--patterns".to_owned(), pieces]
        } else if comment.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            let mut v = vec!["--clear-line".to_owned()];
            v.extend(comment.split_whitespace().map(str::to_owned));
            v
        } else {
            comment.split_whitespace().map(str::to_owned).collect()
        };
        opts.add_fallback(spec, &comment_args);
        let mut field = page.field_with_piece();
        field.rows.truncate(FUMEN_HEIGHT);
        return Ok(LoadedField { field, file_height: None });
    }

    let path = opts.get("field-path").unwrap_or("input/field.txt").to_owned();
    let text = fs::read_to_string(&path).map_err(|e| format!("Cannot open field file {path}: {e}"))?;
    let mut lines: Vec<&str> =
        text.lines().map(|l| l.split('#').next().unwrap_or("").trim_end()).filter(|l| !l.trim().is_empty()).collect();
    let first = lines.first().copied().unwrap_or("").trim();
    if first.starts_with("v115@") || first.contains("115@") {
        // A fumen in the field file.
        let mut sub = Opts { values: HashMap::new(), fallback: HashMap::new() };
        sub.values.insert("tetfu", vec![first.to_owned()]);
        if let Some(p) = opts.get("page") {
            sub.values.insert("page", vec![p.to_owned()]);
        }
        let loaded = load_field(&mut sub, spec, require_height_line)?;
        for (k, v) in sub.fallback {
            opts.fallback.entry(k).or_insert(v);
        }
        return Ok(loaded);
    }
    let mut file_height = None;
    if let Ok(h) = first.parse::<usize>() {
        file_height = Some(h);
        lines.remove(0);
    } else if require_height_line {
        return Err("Cannot read clear-line from field file".to_owned());
    }
    let field = ColorField::from_text_rows(&lines)?;
    Ok(LoadedField { field, file_height })
}

pub fn load_patterns(opts: &Opts) -> Result<Vec<Pattern>, String> {
    match opts.all("patterns") {
        Some(values) => parse_patterns(values.iter().flat_map(|v| v.split(';'))),
        None => {
            let path = opts.get("patterns-path").unwrap_or("input/patterns.txt");
            let text = fs::read_to_string(path).map_err(|e| format!("Cannot open patterns file {path}: {e}"))?;
            parse_patterns(text.lines())
        }
    }
}

pub fn load_movement(opts: &Opts) -> Result<Movement, String> {
    let drop = DropType::parse(opts.get("drop").unwrap_or("softdrop"))?;
    let kicks = RotationSystem::load(opts.get("kicks").unwrap_or("srs"))?;
    Movement::new(kicks, drop)
}

pub fn use_hold(opts: &Opts) -> Result<bool, String> {
    opts.yes_no("hold", true)
}

pub fn thread_pool(opts: &Opts) -> Result<rayon::ThreadPool, String> {
    let threads = opts.int("threads")?.unwrap_or(-1);
    let mut pool = rayon::ThreadPoolBuilder::new();
    if threads > 0 {
        pool = pool.num_threads(threads as usize);
    }
    pool.build().map_err(|e| format!("Cannot start threads: {e}"))
}

pub struct Log {
    lines: Vec<String>,
    path: PathBuf,
    pub quiet: bool,
}

impl Log {
    pub fn new(opts: &Opts) -> Log {
        Log { lines: Vec::new(), path: PathBuf::from(opts.get("log-path").unwrap_or("output/last_output.txt")), quiet: false }
    }

    pub fn out(&mut self, line: impl Into<String>) {
        let line = line.into();
        if !self.quiet {
            println!("{line}");
        }
        self.lines.push(line);
    }

    pub fn save(&self) {
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut file) = fs::File::create(&self.path) {
            for line in &self.lines {
                let _ = writeln!(file, "{line}");
            }
        }
    }
}

pub fn write_output(path: &Path, text: &str) -> Result<(), String> {
    if path.as_os_str() == "-" {
        print!("{text}");
        return Ok(());
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    fs::write(path, text).map_err(|e| format!("Failed to output file {}: {e}", path.display()))
}

/// A buffered writer to `path` (`-` = stdout), creating its directory like [`write_output`].
/// For large outputs that are written line by line instead of built as one string.
pub fn open_output(path: &Path) -> Result<Box<dyn std::io::Write>, String> {
    if path.as_os_str() == "-" {
        return Ok(Box::new(std::io::BufWriter::new(std::io::stdout().lock())));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    let file = fs::File::create(path).map_err(|e| format!("Failed to output file {}: {e}", path.display()))?;
    Ok(Box::new(std::io::BufWriter::new(file)))
}

/// Writes one entry per item, made in parallel (`per_task` items at a time) and written in order.
pub fn write_rows<T: Copy + Sync>(
    pool: &rayon::ThreadPool,
    out: &mut dyn Write,
    items: &[T],
    per_task: usize,
    row: impl Fn(&mut Vec<u8>, T) -> std::io::Result<()> + Sync,
) -> std::io::Result<()> {
    use rayon::prelude::*;
    // Only one part is in memory at a time.
    for part in items.chunks(per_task * pool.current_num_threads() * 8) {
        let blocks: Vec<std::io::Result<Vec<u8>>> = pool.install(|| {
            part.par_chunks(per_task)
                .with_max_len(1)
                .map(|items| {
                    let mut text = Vec::new();
                    items.iter().try_for_each(|&i| row(&mut text, i))?;
                    Ok(text)
                })
                .collect()
        });
        for block in blocks {
            out.write_all(&block?)?;
        }
    }
    Ok(())
}

/// `base` with its extension replaced by `ext` (`output/x.html` + `csv` → `output/x.csv`).
pub fn with_extension(base: &str, ext: &str) -> PathBuf {
    if base == "-" {
        return PathBuf::from("-");
    }
    let sep = base.rfind(['/', '\\']).map_or(0, |i| i + 1);
    match base[sep..].rfind('.') {
        Some(dot) => PathBuf::from(format!("{}.{ext}", &base[..sep + dot])),
        None => PathBuf::from(format!("{base}.{ext}")),
    }
}

pub fn help_text(command: &str, about: &str, spec: Spec) -> String {
    let mut s = format!("tetris-finger {command} — {about}\n\nOPTIONS:\n");
    for (short, long, kind) in spec {
        let value = match kind {
            Kind::Flag => "",
            Kind::Value => " <value>",
            Kind::Multi => " <values...>",
        };
        s.push_str(&format!("    -{short}, --{long}{value}\n"));
    }
    s
}

pub fn pattern_summary(log: &mut Log, patterns: &[Pattern]) {
    log.out("Searching patterns:");
    for p in patterns.iter().take(5) {
        log.out(format!("  {}", p.source));
    }
    if patterns.len() > 5 {
        log.out(format!("  ... and more, total {} lines", patterns.len()));
    }
}

/// File names looked for (current directory, then next to the executable) when `--lut` is not given.
pub const LUT_NAMES: [&str; 2] = ["4linepc.lut", "4linepc.lut.gz"];

/// The perfect-clear LUT for an empty field: `--lut <file>`, `--lut none`, or found automatically.
pub fn load_lut(opts: &Opts, field: &tetris_finger::field::FieldDef, log: &mut Log) -> Result<Option<tetris_finger::lut::Lut>, String> {
    use tetris_finger::lut::Lut;
    if field.grid != 0 {
        return Ok(None);
    }
    match opts.get("lut") {
        Some(v) if v.eq_ignore_ascii_case("none") || v.eq_ignore_ascii_case("no") => Ok(None),
        Some(path) => {
            let lut = Lut::read(path)?;
            log.out(format!("LUT: {path} ({} sets)", lut.len()));
            Ok(Some(lut))
        }
        None => {
            if field.height != 4 {
                return Ok(None);
            }
            let mut dirs = vec![PathBuf::from(".")];
            if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
                dirs.push(dir);
            }
            for dir in dirs {
                for name in LUT_NAMES {
                    let path = dir.join(name);
                    if path.is_file() {
                        let path = path.to_string_lossy().into_owned();
                        match Lut::read(&path) {
                            Ok(lut) => {
                                log.out(format!("LUT: {path} ({} sets)", lut.len()));
                                return Ok(Some(lut));
                            }
                            Err(e) => log.out(format!("LUT ignored: {e}")),
                        }
                    }
                }
            }
            Ok(None)
        }
    }
}
