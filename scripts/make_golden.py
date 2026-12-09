#!/usr/bin/env python3
"""Record solution-finder's output for the cases in tests/compat (run once; the results are committed).

usage: SFINDER="java -jar sfinder.jar" scripts/make_golden.py [case-name-prefix ...]

Each case directory gets `args` (one argument per line, the command first), `kind`
(which comparison tests/compat.rs applies) and the raw Java output files `expected*`.
Paths in args are relative to the repository root; `-o`/`-lp` are added by this script and by the test.
"""
import os
import shlex
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
OUT = os.path.join(ROOT, "tests", "compat")
SFINDER = shlex.split(os.environ.get("SFINDER", "java -jar sfinder.jar"))
CWD = os.environ.get("SFINDER_CWD", ROOT)
ENV = dict(os.environ, JAVA_TOOL_OPTIONS="", _JAVA_OPTIONS="")

# 4-line V-shaped fields (column heights 4 3 2 1 0 0 1 2 3 4 and variants) as fumen
V_FIELDS = {
    "v1": "v115@9gA8HeC8FeE8DeG8BeD8JeAOJ",
    "v2": "v115@HhB8FeE8DeG8BeD8JeAOJ",
    "v3": "v115@9gB8FeE8DeG8BeH8BeD8JeAOJ",
    "v4": "v115@9gA8HeC8FeE8DeH8AeD8JeAOJ",
    "v5": "v115@9gA8HeC8FeE8DeF8DeC8JeAOJ",
}


def java(args, out_base):
    subprocess.run(SFINDER + args + ["-lp", os.devnull, "-o", out_base], env=ENV, cwd=CWD,
                   capture_output=True, check=True)


def stdout_of(args):
    return subprocess.run(SFINDER + args + ["-lp", os.devnull], env=ENV, cwd=CWD, capture_output=True, text=True).stdout


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    open(path, "w").write(text)


def record(name, kind, args, outputs):
    """outputs: {expected file name: (extra Java args, output suffix)}"""
    d = os.path.join(OUT, name)
    shutil.rmtree(d, ignore_errors=True)
    write(os.path.join(d, "args"), "\n".join(args) + "\n")
    write(os.path.join(d, "kind"), kind + "\n")
    with tempfile.TemporaryDirectory() as tmp:
        for fname, (extra, suffix) in outputs.items():
            base = os.path.join(tmp, "out")
            java(args + extra, base)
            shutil.copy(base + suffix, os.path.join(d, fname))
    print("recorded", name)


def record_stdout(name, args, cwd=None):
    """Commands that print to stdout (no -o/-lp): the exact stdout is the expectation."""
    d = os.path.join(OUT, name)
    shutil.rmtree(d, ignore_errors=True)
    write(os.path.join(d, "args"), "\n".join(args) + "\n")
    write(os.path.join(d, "kind"), "stdout\n")
    if cwd:
        write(os.path.join(d, "cwd"), cwd + "\n")
    out = subprocess.run(SFINDER + args, env=ENV, cwd=os.path.join(CWD, cwd) if cwd else CWD, capture_output=True, text=True, check=True).stdout
    write(os.path.join(d, "expected.txt"), out)
    print("recorded", name)


PERCENT_CASES = [  # (case name, fixture, extra args)
    ("h5_avoid_bag", "h5_avoid_bag", ["-H", "avoid"]),
    ("h5_avoid_bag_td1", "h5_avoid_bag", ["-H", "avoid", "-td", "1", "-fc", "20"]),
    ("harddrop_avoid", "harddrop_avoid", ["-H", "avoid", "-d", "harddrop"]),
    ("harddrop_use_td5", "harddrop_avoid", ["-d", "harddrop", "-td", "5", "-fc", "30"]),
    ("sequence_481", "sequence_481", ["-fc", "-1"]),
    ("tetrilab_4line", "tetrilab_4line", []),
    ("h6_bag", "h6_bag", ["-fc", "50"]),
    ("tetrilab_over_pieces", "tetrilab_4line", ["-p", "LJITZSTSJZOIL", "-fc", "0", "-td", "-1"]),
]


def percent_sections(out):
    """Deterministic parts of the log: settings, piece enumeration and results (not threads/version/timing)."""
    cut = lambda a, b: out[out.index(a):out.index(b)]
    return (cut("# Initialize / User-defined", "# Initialize / System") + cut("# Enumerate pieces", "# Search")
            + cut("# Output", "# Finalize"))


def record_percent(name, args):
    """percent prints to stdout; the part from '# Output' to '# Finalize' is compared."""
    d = os.path.join(OUT, name)
    shutil.rmtree(d, ignore_errors=True)
    write(os.path.join(d, "args"), "\n".join(args) + "\n")
    write(os.path.join(d, "kind"), "percent\n")
    out = stdout_of(args)
    text = percent_sections(out)
    write(os.path.join(d, "expected.txt"), text)
    print("recorded", name)


SETUP_CASES = [
    ("a", ["-t", "v115@HhUpxhBeA81hCeA8yhD8AeB8JeAgH", "-p", "*!", "--fill", "i", "--margin", "o"]),
    ("b", ["-t", "v115@9gTpFeTpFeTpFezhPeAgH", "--fill", "I", "--margin", "O", "-p", "*!", "-c", "yes"]),
    ("c", ["-t", "v115@9gQpBewhVpwhCe3hAe2hZpJeAgH", "-p", "[^T]!", "--fill", "I", "--margin", "O", "-c", "yes"]),
    ("d_none", ["-t", "v115@9gV4whCe1hCeA82hAeB8XpA8KeAgH", "--fill", "I", "--margin", "O", "--free", "S", "-p", "[^T]!", "-op", "T-Reverse(7,2)"]),
    ("d_holes", ["-t", "v115@9gV4whCe1hCeA82hAeB8XpA8KeAgH", "--fill", "I", "--margin", "O", "--free", "S", "-p", "[^T]!", "-op", "T-Reverse(7,2)", "-e", "holes"]),
    ("d_strict", ["-t", "v115@9gV4whCe1hCeA82hAeB8XpA8KeAgH", "--fill", "I", "--margin", "O", "--free", "S", "-p", "[^T]!", "-op", "T-Reverse(7,2)", "-e", "strict-holes"]),
    ("a_strict", ["-t", "v115@HhUpxhBeA81hCeA8yhD8AeB8JeAgH", "-p", "*!", "--fill", "i", "--margin", "o", "-e", "strict-holes"]),
    ("c_holes_op", ["-t", "v115@9gQpBewhVpwhCe3hAe2hZpJeAgH", "-p", "[^T]!", "--fill", "I", "--margin", "O", "-c", "yes", "-op", "T-Reverse(2,2)", "-e", "holes"]),
]

COVER_CASES = [  # (case name, extra args); fumens come from tests/compat/cover_fumens.txt
    ("normal", []),
    ("normal_p_yes", ["-P", "yes"]),
    ("tsm_sb0", ["-M", "tsm", "-sb", "0"]),
    ("tsm_sb1", ["-M", "tsm", "-sb", "1"]),
    ("tsm_sb2", ["-M", "tsm", "-sb", "2"]),
    ("tss_sb1", ["-M", "tss", "-sb", "1"]),
    ("tsd_sb1", ["-M", "tsd", "-sb", "1"]),
    ("tsd_sb2", ["-M", "tsd", "-sb", "2"]),
    ("tsm_sb1_p_yes", ["-M", "tsm", "-sb", "1", "-P", "yes"]),
    ("tsm_sb1_mirror", ["-M", "tsm", "-sb", "1", "-m", "yes"]),
    ("tetris_sb1", ["-M", "tetris", "-sb", "1"]),
]


def record_cover(name, args):
    d = os.path.join(OUT, name)
    shutil.rmtree(d, ignore_errors=True)
    write(os.path.join(d, "args"), "\n".join(args) + "\n")
    write(os.path.join(d, "kind"), "cover\n")
    with tempfile.TemporaryDirectory() as tmp:
        base = os.path.join(tmp, "out.csv")
        out = subprocess.run(SFINDER + args + ["-lp", os.devnull, "-o", base], env=ENV, cwd=CWD, capture_output=True, text=True, check=True).stdout
        write(os.path.join(d, "expected.txt"), out[out.index("# Output"):])
        shutil.copy(base, os.path.join(d, "expected.csv"))
    print("recorded", name)


SEQ_CASES = [
    ("pass_basic", ["-p", "*p3"]),
    ("pass_distinct_no", ["-p", "TI,*p2", "-d", "no"]),
    ("pass_num", ["-p", "*p4", "-n", "T=1", "-n", "I>=1"]),
    ("pass_hold_ignored", ["-p", "*p3", "-n", "hold>=1"]),
    ("pass_length", ["-p", "*p5", "-l", "3"]),
    ("pass_regex", ["-p", "*p4", "-e", "^T", "-ne", "I$"]),
    ("forward_head_hold", ["-p", "*p4", "-M", "forward"]),
    ("forward_no_head_hold", ["-p", "*p4", "-M", "forward", "-hh", "no"]),
    ("forward_limit", ["-p", "*p5", "-M", "forward", "-l", "3"]),
    ("forward_hold_eq", ["-p", "TILJ,SZO", "-M", "forward", "-n", "hold=1"]),
    ("forward_hold_eq_nohh", ["-p", "TILJS", "-M", "forward", "-hh", "no", "-n", "HOLD<=1"]),
    ("forward_num", ["-p", "*p4", "-M", "forward", "-n", "2>=T"]),
    ("backward_basic", ["-p", "*p3", "-M", "backward"]),
    ("backward_no_head_hold", ["-p", "*p3", "-M", "backward", "-hh", "no"]),
    ("backward_limit4", ["-p", "TILJ", "-M", "backward", "-l", "4"]),
    ("backward_limit6", ["-p", "TIL", "-M", "backward", "-l", "6"]),
    ("backward_num", ["-p", "*p3", "-M", "backward", "-n", "T=1,I=1"]),
    ("backward_pass_basic", ["-p", "TIL", "-M", "backward-pass"]),
    ("backward_and_pass", ["-p", "TIL", "-M", "backward-and-pass", "-l", "4"]),
    ("backward_hold", ["-p", "TILJ", "-M", "backward", "-n", "hold>=2"]),
]


# --- util fig: fumens made with the library's encoder (a 5-piece game with and without a `#Q=` quiz) ---
FIG_QUIZ = "v115@HhQpIeywGeF8NexRYZAFLDmClcJSAVztSAVG88A4N8?8AZiHgCzAAAAvhDVrBetBzhBXbB"
FIG_QUIZ_UNLOCKED = "v115@HhQpIeywGeF8NexRYZAFLDmClcJSAVztSAVG88A4N8?8AZiHgCzAAAAvhDVrBetBzhfXbB"
FIG_NO_QUIZ = "v115@HhQpIeywGeF8NexRJvhDVrBetBzhBXbB"


def fig_fumens():
    names = ("per_page", "tall")
    lines = open(os.path.join(OUT, "fig_fumens.txt")).read().split()
    return dict(zip(names, lines))


def record_fig(name, args, fmt):
    """`util fig`: PNG frames (`expected_NNN.png`) or a GIF (`expected.gif`) recorded from solution-finder."""
    d = os.path.join(OUT, name)
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d)
    write(os.path.join(d, "args"), "\n".join(args) + "\n")
    write(os.path.join(d, "kind"), "fig\n")
    with tempfile.TemporaryDirectory() as tmp:
        shutil.copytree(os.path.join(ROOT, "src", "app", "themes"), os.path.join(tmp, "theme"))
        os.makedirs(os.path.join(tmp, "out"))
        subprocess.run(SFINDER + args + ["-lp", os.devnull, "-o", "out/fig"], env=ENV, cwd=tmp, capture_output=True, check=True)
        if fmt == "gif":
            shutil.copy(os.path.join(tmp, "out", "fig.gif"), os.path.join(d, "expected.gif"))
        else:
            (sub,) = [x for x in os.listdir(os.path.join(tmp, "out")) if os.path.isdir(os.path.join(tmp, "out", x))]
            for f in sorted(os.listdir(os.path.join(tmp, "out", sub))):
                shutil.copy(os.path.join(tmp, "out", sub, f), os.path.join(d, "expected_" + f.rsplit("_", 1)[1]))
    print("recorded", name)


def record_pathcsv(name, args, key):
    """`path -f csv -k <key>`: solution-finder's CSV (`expected.csv`, or `expected_unique.csv` for key none)."""
    d = os.path.join(OUT, name)
    shutil.rmtree(d, ignore_errors=True)
    write(os.path.join(d, "args"), "\n".join(args + ["-f", "csv", "-k", key]) + "\n")
    write(os.path.join(d, "kind"), "pathcsv\n")
    with tempfile.TemporaryDirectory() as tmp:
        java(args + ["-f", "csv", "-k", key], os.path.join(tmp, "out"))
        if key == "none":
            shutil.copy(os.path.join(tmp, "out_unique.csv"), os.path.join(d, "expected_unique.csv"))
        else:
            shutil.copy(os.path.join(tmp, "out.csv"), os.path.join(d, "expected.csv"))
    print("recorded", name)


def pathcsv_cases():
    fx = lambda n: ["path", "-fp", f"tests/fixtures/{n}/field.txt", "-pp", f"tests/fixtures/{n}/patterns.txt"]
    hd_hold = fx("harddrop_avoid") + ["-d", "harddrop", "-H", "use"]
    hd_avoid = fx("harddrop_avoid") + ["-d", "harddrop", "-H", "avoid"]
    seq = fx("sequence_481")
    cases = [("hd_hold_solution", hd_hold, "solution"), ("hd_hold_pattern", hd_hold, "pattern"), ("hd_hold_use", hd_hold, "use")]
    cases += [(f"hd_avoid_{k}", hd_avoid, k) for k in ("none", "solution", "pattern", "use")]
    cases += [(f"seq481_{k}", seq, k) for k in ("none", "pattern", "use")]
    cases += [("h5_avoid_use", fx("h5_avoid_bag") + ["-H", "avoid"], "use")]
    return cases


def fig_cases():
    f = fig_fumens()
    q, n, per, tall, unlocked = FIG_QUIZ, FIG_NO_QUIZ, f["per_page"], f["tall"], FIG_QUIZ_UNLOCKED
    png = ["-F", "png"]
    return [
        ("basic_quiz", "png", ["-t", q] + png),
        ("right_quiz", "png", ["-t", q, "-f", "right"] + png),
        ("noframe_quiz", "png", ["-t", q, "-f", "no"] + png),
        ("hold_hidden", "png", ["-t", q, "-H", "hidden"] + png),
        ("no_quiz", "png", ["-t", n] + png),
        ("no_quiz_noframe", "png", ["-t", n, "-f", "no"] + png),
        ("theme_four", "png", ["-t", q, "-c", "four"] + png),
        ("theme_fumen", "png", ["-t", q, "-c", "fumen"] + png),
        ("theme_mipi", "png", ["-t", q, "-c", "mipi"] + png),
        ("per_page_start3", "png", ["-t", per, "-s", "3"] + png),
        ("per_page_start4_end5", "png", ["-t", per, "-s", "4", "-e", "5"] + png),
        ("per_page_right_next2", "png", ["-t", per, "-f", "right", "-n", "2"] + png),
        ("next0", "png", ["-t", q, "-n", "0"] + png),
        ("next8", "png", ["-t", q, "-n", "8"] + png),
        ("tall_field", "png", ["-t", tall] + png),
        ("line5", "png", ["-t", q, "-l", "5"] + png),
        ("unlocked_page", "png", ["-t", unlocked] + png),
        ("gif_basic", "gif", ["-t", q]),
        ("gif_noloop_delay5", "gif", ["-t", q, "-L", "false", "-d", "5"]),
        ("gif_four_right", "gif", ["-t", q, "-c", "four", "-f", "right"]),
        ("gif_no_quiz", "gif", ["-t", n]),
    ]


def main(select):
    cases = []
    # --- spin ---
    spin = [
        ("spin_v1_tiljs", "v1", "TILJS", []),
        ("spin_v2_tiljs", "v2", "TILJS", []),
        ("spin_v3_tljsz", "v3", "TLJSZ", []),
        ("spin_v4_tljsz", "v4", "TLJSZ", []),
        ("spin_v5_tiolz", "v5", "T,I,O,L,Z", []),
        ("spin_v4_none", "v4", "TILJS", ["-f", "none"]),
        ("spin_v5_ignore_t", "v5", "TLJSZ", ["-f", "ignore-t"]),
        ("spin_v1_c1", "v1", "TILJ", ["-c", "1"]),
        ("spin_v4_no_roof", "v4", "TLJSZ", ["-r", "no"]),
        ("spin_v1_mr0", "v1", "TLJSZ", ["-mr", "0"]),
        ("spin_v1_mr1", "v1", "TLJSZ", ["-mr", "1"]),
        ("spin_v3_fb1", "v3", "TLJSZ", ["-fb", "1"]),
        ("spin_v5_fb2", "v5", "TLJSZ", ["-fb", "2"]),
        ("spin_v3_all", "v3", "*p7", []),
    ]
    for name, v, pat, extra in spin:
        cases.append((name, "spin", ["spin", "-t", V_FIELDS[v], "-p", pat, "-ft", "4"] + extra,
                      {"expected.csv": (["-fo", "csv"], ".csv"), "expected.html": ([], ".html")}))
    cases.append(("spin_docs_201", "spin", ["spin", "-t", "v115@zgD8FeE8EeF8DeG8CeH8LeAgH", "-p", "*p7", "-ft", "4"],
                  {"expected.csv": (["-fo", "csv"], ".csv"), "expected.html": ([], ".html")}))
    # --- ren ---
    ren = [("ren_docs", "v115@VgF8DeF8DeF8DeF8DeF8DeF8DeF8DeI8KeAgH", "TOLJISZ", [])]
    random_ren = [  # random fields that have solutions
        ('v115@pgD8AeF8AeQ8AeH8AeD8AeE8AeG8AeA8KeAOJ', 'TZLJJT', ['-d', 'softdrop']),
        ('v115@pgG8AeK8AeC8AeF8AeI8AeG8AeC8AeF8KeAOJ', 'SZLIZIJ', ['-d', 'harddrop']),
        ('v115@zgH8AeD8AeG8BeK8AeN8KeAOJ', 'ZTOIIJTTO', ['-d', 'softdrop']),
        ('v115@pgG8AeG8AeF8AeF8AeE8AeF8AeG8AeI8JeAOJ', 'JJJZZIZ', []),
        ('v115@pgF8AeD8AeI8AeQ8AeI8BeE8AeC8JeAOJ', 'SJJZSSS', []),
        ('v115@HhF8AeF8AeM8AeB8JeAOJ', 'SJOJLLZSO', []),
        ('v115@HhD8BeH8AeN8KeAOJ', 'TJISSITLL', ['-d', 'harddrop']),
        ('v115@pgH8AeA8AeJ8AeH8AeM8AeM8AeA8JeAOJ', 'JLISIZJ', ['-d', 'softdrop']),
        ('v115@pgH8AeD8AeD8AeI8AeC8AeE8AeG8AeA8AeG8AeC8Je?AOJ', 'ZLIIJJLOI', ['-d', 'harddrop']),
        ('v115@HhC8AeM8BeI8AeA8JeAOJ', 'TIILIO', []),
        ('v115@HhC8AeM8BeI8AeA8JeAOJ', 'TIILIO', ['-H', 'avoid']),
    ]
    ren += [(f"ren_random{i}", t, p, e) for i, (t, p, e) in enumerate(random_ren)]
    for name, t, p, extra in ren:
        cases.append((name, "ren", ["ren", "-t", t, "-p", p] + extra, {"expected.html": ([], ".html")}))
    # --- path (html) ---
    for fx, hold, drop in [("h5_avoid_bag", "avoid", "softdrop"), ("h6_bag", "use", "softdrop"), ("harddrop_avoid", "avoid", "harddrop"),
                           ("sequence_481", "use", "softdrop"), ("tetrilab_4line", "use", "softdrop")]:
        for so in ("yes", "no"):
            args = ["path", "-fp", f"tests/fixtures/{fx}/field.txt", "-pp", f"tests/fixtures/{fx}/patterns.txt", "-H", hold, "-d", drop,
                    "-L", "2", "-so", so]
            cases.append((f"path_{fx}_so_{so}", "pathhtml", args,
                          {"expected_unique.html": (["-f", "html"], "_unique.html"), "expected_minimal.html": (["-f", "html"], "_minimal.html")}))
    for name, args in SEQ_CASES:
        if not select or any(f"seq_{name}".startswith(x) for x in select):
            record_stdout(f"seq_{name}", ["util", "seq"] + args)
    for name, fx, extra in PERCENT_CASES:
        if not select or any(f"percent_{name}".startswith(x) for x in select):
            record_percent(f"percent_{name}", ["percent", "-fp", f"tests/fixtures/{fx}/field.txt", "-pp", f"tests/fixtures/{fx}/patterns.txt"] + extra)
    for name, args in SETUP_CASES:
        cases.append((f"setup_{name}", "setup", ["setup"] + args, {"expected.csv": (["-fo", "csv"], ".csv")}))
    # verify kicks: `-K @name` reads kicks/<name>.properties from the working directory
    for k in [None, "srs", "nokick180", "nokick90", "two_levels_of_reference"]:
        name = f"verify_kicks_{k or 'default'}"
        if not select or any(name.startswith(x) for x in select):
            record_stdout(name, ["verify", "kicks"] + (["-K", "@" + k] if k else []), cwd="tests/compat/kickdir")
    fumens = open(os.path.join(OUT, "cover_fumens.txt")).read().split()
    # A fumen whose first page has a comment (with spaces and non-ASCII text).
    commented = "v115@zgN8FeD8FeD8CeA8BeD8CeA8Le3LYvAlvs2ACtDfET?or6Alvs2AGtDfETIPSBAPcQBgXHDBwUqRA1dUzB5XHDBw02?AAvhG9tQAAxaBimBThBftBOsBTtB"
    for mode in ["reduce", "remove-comment"] + [f"filter:{p}" for p in "TILJSZO"]:
        name = f"fumen_{mode.replace(':', '_')}"
        if select and not any(name.startswith(x) for x in select):
            continue
        m, _, f = mode.partition(":")
        record_stdout(name, ["util", "fumen", "-t"] + fumens + [commented, "-M", m] + (["-f", f] if f else []))
    for name, extra in COVER_CASES:
        if not select or any(f"cover_{name}".startswith(x) for x in select):
            record_cover(f"cover_{name}", ["cover", "-t"] + fumens + ["-pp", "tests/fixtures/h6_bag/patterns.txt"] + extra)
    for name, args, key in pathcsv_cases():
        if not select or any(f"pathcsv_{name}".startswith(x) for x in select):
            record_pathcsv(f"pathcsv_{name}", args, key)
    for name, fmt, args in fig_cases():
        if not select or any(f"fig_{name}".startswith(x) for x in select):
            record_fig(f"fig_{name}", ["util", "fig"] + args, fmt)
    for name, kind, args, outputs in cases:
        if select and not any(name.startswith(s) for s in select):
            continue
        record(name, kind, args, outputs)


if __name__ == "__main__":
    main(sys.argv[1:])
