#!/usr/bin/env python3
"""Differential test: random inputs through solution-finder (Java) and tetris-finger.

usage: fuzz.py SFINDER_JAR [count] [seed]
Writes each case under $TMPDIR/tf-fuzz/<n>/ and prints mismatches.
"""
import os
import random
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
TF = os.path.join(ROOT, "target", "release", "tetris-finger")
PIECES = "TILJSZO"


ROTS = {
    "0": lambda x, y: (x, y),
    "R": lambda x, y: (y, -x),
    "2": lambda x, y: (-x, -y),
    "L": lambda x, y: (-y, x),
}
BASE = {
    "T": [(0, 0), (-1, 0), (1, 0), (0, 1)],
    "I": [(0, 0), (-1, 0), (1, 0), (2, 0)],
    "L": [(0, 0), (-1, 0), (1, 0), (1, 1)],
    "J": [(0, 0), (-1, 0), (1, 0), (-1, 1)],
    "S": [(0, 0), (-1, 0), (0, 1), (1, 1)],
    "Z": [(0, 0), (1, 0), (0, 1), (-1, 1)],
    "O": [(0, 0), (1, 0), (0, 1), (1, 1)],
}


def dropped_field(rng, height):
    """Hard-drop random pieces (a realistic stack; empty cells stay a multiple of 4)."""
    while True:
        grid = [[False] * 10 for _ in range(height + 8)]
        count = rng.randint(1, max(1, (10 * height) // 4 - 3))
        for _ in range(count):
            p = rng.choice(PIECES)
            cells = [ROTS[rng.choice("0R2L")](*c) for c in BASE[p]]
            xs = [c[0] for c in cells]
            x = rng.randint(-min(xs), 9 - max(xs))
            y = height + 4
            def fits(yy):
                return all(0 <= yy + dy and not grid[yy + dy][x + dx] for dx, dy in cells)
            if not fits(y):
                break
            while fits(y - 1):
                y -= 1
            for dx, dy in cells:
                grid[y + dy][x + dx] = True
        if any(any(row) for row in grid[height:]):
            continue
        grid = grid[:height]
        empty = sum(not c for row in grid for c in row)
        if 4 <= empty <= 40 and empty < 10 * height:
            return grid, empty // 4


def random_field(rng, height):
    """Bottom-up stack with random column heights, some overhangs and holes."""
    if rng.random() < 0.7:
        return dropped_field(rng, height)
    while True:
        grid = [[False] * 10 for _ in range(height)]
        for x in range(10):
            h = rng.randint(0, height - 1) if rng.random() < 0.8 else 0
            for y in range(h):
                grid[y][x] = rng.random() > 0.08  # occasional hole
        # occasional overhang
        if rng.random() < 0.3:
            y = rng.randint(1, height - 1)
            x0 = rng.randint(0, 7)
            for x in range(x0, x0 + rng.randint(1, 3)):
                grid[y][x] = True
        # sometimes a full row in the middle (tests separable pieces)
        if rng.random() < 0.2:
            grid[rng.randint(0, height - 1)] = [True] * 10
        empty = sum(not c for row in grid for c in row)
        if empty % 4 == 0 and 4 <= empty <= 40 and empty < 10 * height:
            return grid, empty // 4


def field_text(grid, height):
    lines = [str(height)]
    for y in reversed(range(height)):
        lines.append("".join("X" if c else "_" for c in grid[y]))
    return "\n".join(lines) + "\n"


def random_patterns(rng, need):
    kind = rng.random()
    if kind < 0.4:
        return "".join(rng.choice(PIECES) for _ in range(need + rng.choice([0, 1, 1])))
    if kind < 0.7:
        # bag style: fixed prefix + *pN
        k = min(7, need + 1)
        prefix = "".join(rng.choice(PIECES) for _ in range(max(0, need + 1 - k)))
        return prefix + ("," if prefix else "") + f"*p{k}"
    # two explicit sequences
    return ";".join("".join(rng.choice(PIECES) for _ in range(need + 1)) for _ in range(2))


def run(cmd, timeout):
    t = time.time()
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    return p, time.time() - t


def main():
    jar = sys.argv[1]
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 40
    seed = int(sys.argv[3]) if len(sys.argv) > 3 else 1
    rng = random.Random(seed)
    base = os.path.join(os.environ.get("TMPDIR", "/tmp"), "tf-fuzz")
    os.makedirs(base, exist_ok=True)
    ok = bad = 0
    tj = tr = 0.0
    for n in range(count):
        height = rng.choice([2, 3, 4, 4, 4, 5, 6])
        grid, need = random_field(rng, height)
        patterns = random_patterns(rng, need)
        hold = rng.choice(["use", "use", "avoid"])
        drop, kicks = rng.choice([("softdrop", "srs")] * 4 + [("harddrop", "srs"), ("softdrop180", "@" + os.path.join(os.path.dirname(jar), "kicks", "nullpomino180.properties"))])
        d = os.path.join(base, str(n))
        os.makedirs(d, exist_ok=True)
        fp = os.path.join(d, "field.txt")
        open(fp, "w").write(field_text(grid, height))
        common = ["path", "--field-path", fp, "-p", patterns, "--hold", hold, "--drop", drop, "--kicks", kicks,
                  "--key", "none", "--max-layer", "1"]
        jp, jt = run(["java", "-jar", jar] + common + ["--format", "csv", "--output-base", os.path.join(d, "java"), "--log-path", os.path.join(d, "java.log")], 600)
        rp, rt = run([TF] + common + ["--format", "fumen", "--output-base", os.path.join(d, "rust"), "--log-path", os.path.join(d, "rust.log")], 600)
        tj += jt
        tr += rt
        jc = os.path.join(d, "java_unique.csv")
        rc = os.path.join(d, "rust_unique.txt")
        if not os.path.exists(jc):
            # Java refused the input; Rust must refuse too.
            same = not os.path.exists(rc) or rp.returncode != 0
            status = "both-error" if same else "java-error-only"
        else:
            cmp = subprocess.run([sys.executable, os.path.join(HERE, "compare.py"), fp, jc, rc], capture_output=True, text=True)
            same = cmp.returncode == 0
            status = cmp.stdout.strip().splitlines()[0] if cmp.stdout else cmp.stderr.strip()[-200:]
        tag = "OK " if same else "BAD"
        ok += same
        bad += not same
        print(f"{tag} #{n} h={height} need={need} hold={hold} drop={drop} pat={patterns!r} java={jt:.2f}s rust={rt:.3f}s {status}", flush=True)
    print(f"ok={ok} bad={bad} java_total={tj:.1f}s rust_total={tr:.2f}s")


if __name__ == "__main__":
    main()
