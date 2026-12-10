#!/usr/bin/env python3
"""Compares two USB traces (tools/usbtrace format): the register writes and bulk OUT transfers, in order.

Reads are left out of the comparison (poll loops repeat a different number of times run to run), as are the
efuse reads devourer makes before power-on (everything before the first write to 0x001c).
Usage: scripts/trace-diff.py REFERENCE.txt RUST.txt [--context N] [--all]
"""
import difflib, sys

def writes(path):
    out = []
    started = False
    for n, line in enumerate(open(path), 1):
        p = line.split()
        if not p or p[0] not in ("W", "B", "A"):
            continue
        if not started:
            if p[0] == "W" and p[1] == "001c":
                started = True
            else:
                continue
        key = " ".join(p[:4]) if p[0] == "W" else f"{p[0]} {p[1]} {p[2]} {p[-1]}"
        out.append((key, n))
    return out

args = [a for a in sys.argv[1:] if not a.startswith("--")]
ctx = int(next((a.split("=")[1] for a in sys.argv if a.startswith("--context=")), 3))
show_all = "--all" in sys.argv
a, b = writes(args[0]), writes(args[1])
ka, kb = [k for k, _ in a], [k for k, _ in b]
sm = difflib.SequenceMatcher(None, ka, kb, autojunk=False)
same = sum(bl.size for bl in sm.get_matching_blocks())
print(f"reference: {len(ka)} writes, rust: {len(kb)} writes, {same} in common, in order")
shown = 0
for tag, i1, i2, j1, j2 in sm.get_opcodes():
    if tag == "equal":
        continue
    shown += 1
    if shown > 12 and not show_all:
        print("... (more differences: --all)")
        break
    ra = f"ref lines {a[i1][1] if i1 < len(a) else 'end'}" if i2 > i1 else "ref -"
    rb = f"rust lines {b[j1][1] if j1 < len(b) else 'end'}" if j2 > j1 else "rust -"
    print(f"--- {tag}: {ra}, {rb}")
    for k in ka[max(i1 - ctx, 0):i1]:
        print("    " + k)
    for k in ka[i1:i2][:20]:
        print("  - " + k)
    if i2 - i1 > 20:
        print(f"  - ... {i2 - i1 - 20} more")
    for k in kb[j1:j2][:20]:
        print("  + " + k)
    if j2 - j1 > 20:
        print(f"  + ... {j2 - j1 - 20} more")
