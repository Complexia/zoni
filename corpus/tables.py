#!/usr/bin/env python3
"""Rewrite the measured tables of docs/COMPATIBILITY.md from the scoreboard:

    corpus/analyze.sh --build --prove --json > score.json
    corpus/tables.py score.json

Only tables are rewritten, matched by their header row; the prose around them
is written by hand and has to be read again after a run."""
import json, pathlib, sys

d = json.load(open(sys.argv[1]))
doc = pathlib.Path(__file__).resolve().parent.parent / "docs/COMPATIBILITY.md"
lines = doc.read_text().split("\n")


def esc(s):
    return s.replace("|", "\\|")


def reason(s):
    # A name that is all code is wrapped once more, as in `` `this` ``.
    return esc(s)


def details(b, n=3):
    return esc(", ".join(f"{x['detail']} ({x['functions']})" for x in b["details"][:n] if x["detail"]))


def pct(n, of):
    return f"{n} ({100 * n / of:.1f}%)"


def blockers(limit=None):
    return [f"| {i + 1} | {b['code']} | {reason(b['reason'])} | {b['blocks']} | {b['own']} | {b['only']} | {b['clean']} | {details(b)} |" for i, b in enumerate(d["blockers"][:limit])]


def replace(header, rows, nth=0, keep=lambda row: False):
    at = [i for i, l in enumerate(lines) if l.startswith(header)][nth] + 2
    end = at
    while end < len(lines) and lines[end].startswith("|"):
        end += 1
    lines[at:end] = rows + [l for l in lines[at:end] if keep(l)]


total = d["totals"]["functions"]
rows = []
for r in d["roots"] + [{"path": None, "files": sum(r["files"] for r in d["roots"]), "counts": d["totals"], "constructors_not_analyzed": sum(r["constructors_not_analyzed"] for r in d["roots"])}]:
    c = r["counts"]
    name = "**Total**" if r["path"] is None else f"`{r['path']}`"
    rows.append(f"| {name} | {r['files']} | {c['functions']} | {pct(c['eligible'], c['functions'])} | {c['lowered']} | {c['compiled']} | {c['built']} | {c['verified']} | {r['constructors_not_analyzed']} |")
replace("| Project | Files | Functions |", rows)
replace("| # | Code | Reason | Blocks |", blockers(25), 0)
replace("| # | Code | Reason | Blocks |", blockers(), 1)
replace("| Step | Support | Unlocked |", [f"| {i + 1} | {reason(s['reason'])} ({s['code']}) | {s['unlocked']} | {s['clean']} | {pct(s['eligible'], total)} |" for i, s in enumerate(d["roadmap"])])
names = {"ZT0101": "construct outside the subset", "ZT0201": "unknown name", "ZT0102": "missing type annotation", "ZT0103": "`let` without initializer", "ZT0105": "loose equality", "ZT0301": "type mismatch"}
replace("| Code | Blocks | Only |", [f"| {c['code']}" + (f" ({names[c['code']]})" if c["code"] in names else "") + f" | {c['blocks']} | {c['only']} |" for c in d["codes"]])
h = d["reasons_per_blocked_function"]
replace("| Distinct reasons |", ["| Functions | " + " | ".join(str(h[k]) for k in ("1", "2", "3", "4", "5+")) + " |"])
doc.write_text("\n".join(lines))
print(f"{pct(d['totals']['eligible'], total)} of {total} eligible, {len(d['blockers'])} reasons")
