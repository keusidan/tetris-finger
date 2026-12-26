#!/usr/bin/env python3
"""Differential test of `percent` against solution-finder (Java).

usage: fuzz_percent.py SFINDER_JAR [count] [seed]
Compares the success count and the success tree.
"""
import os
import random
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fuzz import TF, field_text, random_field, run  # noqa: E402


def summary(out):
    m = re.search(r"success = [\d.]+% \((\d+)/(\d+)\)", out)
    tree = [l.strip() for l in out.splitlines() if "->" in l and "∟" in l]
    return (m.groups() if m else None), tree


def main():
    jar = sys.argv[1]
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 30
    seed = int(sys.argv[3]) if len(sys.argv) > 3 else 1
    rng = random.Random(seed)
    base = os.path.join(os.environ.get("TMPDIR", "/tmp"), "tf-fuzz-percent")
    os.makedirs(base, exist_ok=True)
    ok = bad = 0
    tj = tr = 0.0
    for n in range(count):
        height = rng.choice([2, 3, 4, 4, 4, 5])
        grid, need = random_field(rng, height)
        if need > 8:
            continue
        hold = rng.choice(["use", "use", "avoid"])
        k = need + (1 if hold == "use" else 0)
        pat = rng.choice([f"*p{min(7, k)}" if k <= 7 else f"*p7,*p{k - 7}", "*,*p" + str(min(7, k - 1)) if k <= 8 else "*p7,*p1",
                          "".join(rng.choice("TILJSZO") for _ in range(max(0, k - 5))) + ("," if k > 5 else "") + f"*p{min(5, k)}"])
        drop = rng.choice(["softdrop", "softdrop", "harddrop"])
        d = os.path.join(base, str(n))
        os.makedirs(d, exist_ok=True)
        fp = os.path.join(d, "field.txt")
        open(fp, "w").write(field_text(grid, height))
        common = ["percent", "--field-path", fp, "-p", pat, "--hold", hold, "--drop", drop, "-td", "2"]
        jp, jt = run(["java", "-jar", jar] + common + ["--log-path", os.path.join(d, "java.log")], 900)
        rp, rt = run([TF] + common + ["--next", "all", "--log-path", os.path.join(d, "rust.log")], 900)
        tj += jt
        tr += rt
        js, jtree = summary(jp.stdout)
        rs, rtree = summary(rp.stdout)
        same = js == rs and jtree == rtree
        ok += same
        bad += not same
        print(f"{'OK ' if same else 'BAD'} #{n} h={height} need={need} hold={hold} drop={drop} pat={pat!r} "
              f"java={js} {jt:.2f}s rust={rs} {rt:.3f}s", flush=True)
    print(f"ok={ok} bad={bad} java_total={tj:.1f}s rust_total={tr:.2f}s")


if __name__ == "__main__":
    main()
