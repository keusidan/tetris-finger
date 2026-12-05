#!/usr/bin/env python3
"""Compare two path outputs (solution-finder CSV vs tetris-finger fumen) as sets of solutions.

tetris-finger writes one fumen (v115@...) per line; such files are converted to
operations with `tetris-finger util fumen -M ops` first.

Each CSV line is a build order "P,R,x,y;..." whose coordinates are relative to the field
at the time of placement. Lines are replayed to recover the blocks in original coordinates,
so two outputs that list the same perfect clears in different orders compare equal.

usage: compare.py FIELD_FILE A.(csv|txt) B.(csv|txt) [--sequence LJITZ... --hold]
"""
import os
import subprocess
import sys

TF = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "target", "release", "tetris-finger")


def solution_lines(path):
    """Operation lines `P,R,x,y;...` from a CSV file or a file of fumens."""
    text = open(path).read()
    if "115@" not in text:
        return text.splitlines()
    out = subprocess.run([TF, "util", "fumen", "-M", "ops", "-fp", path, "-lp", os.devnull],
                         capture_output=True, text=True, check=True)
    return out.stdout.splitlines()

BASE = {
    "T": [(0, 0), (-1, 0), (1, 0), (0, 1)],
    "I": [(0, 0), (-1, 0), (1, 0), (2, 0)],
    "L": [(0, 0), (-1, 0), (1, 0), (1, 1)],
    "J": [(0, 0), (-1, 0), (1, 0), (-1, 1)],
    "S": [(0, 0), (-1, 0), (0, 1), (1, 1)],
    "Z": [(0, 0), (1, 0), (0, 1), (-1, 1)],
    "O": [(0, 0), (1, 0), (0, 1), (1, 1)],
}
ROT = {
    "0": lambda x, y: (x, y),
    "R": lambda x, y: (y, -x),
    "2": lambda x, y: (-x, -y),
    "L": lambda x, y: (-y, x),
}


def read_field(path):
    lines = [l.split("#")[0].strip() for l in open(path)]
    lines = [l for l in lines if l]
    height = int(lines[0])
    filled = set()
    for i, row in enumerate(reversed(lines[1:])):
        for x, c in enumerate(row):
            if c != "_":
                filled.add((x, i))
    return height, filled


def hold_ok(order, seq):
    """Can `order` (piece letters) be played from `seq` with one hold slot?"""
    def go(i, k, hold):
        if k == len(order):
            return True
        cur = seq[i] if i < len(seq) else None
        if cur == order[k] and go(i + 1, k + 1, hold):
            return True
        if hold is None:
            return cur is not None and go(i + 1, k, cur)
        if hold == order[k] and go(i + 1 if cur else i, k + 1, cur):
            return True
        return False
    return go(0, 0, None)


def replay(line, height, filled0):
    filled = set(filled0)
    # current row -> original row; rows that are already full are cleared before the first piece
    rows = [ry for ry in range(height) if not all((cx, ry) in filled for cx in range(10))]
    solution = []
    for op in line.split(";"):
        p, r, x, y = op.split(",")
        x, y = int(x), int(y)
        cells = [(x + dx, y + dy) for dx, dy in (ROT[r](*c) for c in BASE[p])]
        orig = []
        for cx, cy in cells:
            if not (0 <= cx < 10 and 0 <= cy < len(rows)):
                raise ValueError(f"out of field: {op} in {line}")
            orig.append((cx, rows[cy]))
        if any(c in filled for c in orig):
            raise ValueError(f"overlap: {op} in {line}")
        grounded = any(cy == 0 or (cx, rows[cy - 1]) in filled for cx, cy in cells)
        if not grounded:
            raise ValueError(f"floating: {op} in {line}")
        filled |= set(orig)
        solution.append((p, frozenset(orig)))
        rows = [ry for ry in rows if not all((cx, ry) in filled for cx in range(10))]
    if len(filled) != 10 * height:
        raise ValueError(f"not a perfect clear: {line}")
    return frozenset(solution), "".join(p for p, _ in solution)


def load(path, height, filled, seq):
    out = set()
    for line in solution_lines(path):
        line = line.strip()
        if not line:
            continue
        sol, order = replay(line, height, filled)
        if seq and not hold_ok(order, seq):
            raise ValueError(f"order {order} not playable from {seq}: {line}")
        out.add(sol)
    return out


def main():
    args = sys.argv[1:]
    seq = None
    if "--sequence" in args:
        i = args.index("--sequence")
        seq = args[i + 1]
        del args[i:i + 2]
    field, a, b = args
    height, filled = read_field(field)
    sa = load(a, height, filled, None)
    sb = load(b, height, filled, seq)
    print(f"A={len(sa)} B={len(sb)} only_A={len(sa - sb)} only_B={len(sb - sa)}")
    for s in list(sa - sb)[:3]:
        print("only A:", sorted((p, sorted(c)) for p, c in s))
    for s in list(sb - sa)[:3]:
        print("only B:", sorted((p, sorted(c)) for p, c in s))
    sys.exit(0 if sa == sb else 1)


if __name__ == "__main__":
    main()
