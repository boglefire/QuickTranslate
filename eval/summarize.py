"""Summarize eval runs: mean scores per prompt variant and model.

    python eval/summarize.py                # every run in eval/runs
    python eval/summarize.py r4 r5          # only these runs
    python eval/summarize.py --cases r6     # also per-case means

Reads runs/<run>/judge.jsonl (and run.jsonl for timings). Scores are the
judge's 1-10 accuracy, fluency, style and format; "checks" is the share of
case-specific checks (cases.json) the judge marked as passed.
"""

import json
import statistics as st
import sys
from collections import defaultdict
from pathlib import Path

DIMS = ["accuracy", "fluency", "style", "format"]
ROOT = Path(__file__).resolve().parent / "runs"


def load(run):
    runs = {}
    run_file = ROOT / run / "run.jsonl"
    if run_file.exists():
        for line in run_file.open(encoding="utf-8"):
            r = json.loads(line)
            runs[(r["variant"], r["case"], r["model"], str(r["effort"]))] = r
    for line in (ROOT / run / "judge.jsonl").open(encoding="utf-8"):
        j = json.loads(line)
        if "judge" in j:
            yield j, runs.get((j["variant"], j["case"], j["model"], str(j["effort"])), {})


def main(args):
    by_case = "--cases" in args
    names = [a for a in args if not a.startswith("--")] or sorted(p.name for p in ROOT.iterdir() if p.is_dir())
    rows = defaultdict(lambda: defaultdict(list))
    cases = defaultdict(lambda: defaultdict(list))
    for run in names:
        for j, r in load(run):
            key = (j["variant"], j["model"].split("/", 1)[-1], str(j["effort"]))
            s = j["judge"]
            mean = sum(s[d] for d in DIMS) / 4
            for d in DIMS:
                rows[key][d].append(s[d])
            rows[key]["mean"].append(mean)
            checks = s.get("checks") or []
            if checks:
                rows[key]["checks"].append(sum(map(bool, checks)) / len(checks))
            if r.get("first_ms"):
                rows[key]["first"].append(r["first_ms"] / 1000)
                rows[key]["total"].append(r["total_ms"] / 1000)
            cases[j["case"]][key].append(mean)
    print(f"runs: {', '.join(names)}\n")
    print(f"{'variant':<8}{'model':<38}{'effort':<8}{'n':>4}{'acc':>6}{'flu':>6}{'sty':>6}{'fmt':>6}{'mean':>6}{'chk':>6}{'1st s':>7}{'tot s':>7}")
    for key in sorted(rows, key=lambda k: -st.mean(rows[k]["mean"])):
        v = rows[key]
        med = lambda x: f"{st.median(v[x]):7.1f}" if v[x] else "      -"
        print(
            f"{key[0]:<8}{key[1][:37]:<38}{key[2]:<8}{len(v['mean']):>4}"
            + "".join(f"{st.mean(v[d]):6.2f}" for d in DIMS + ["mean"])
            + (f"{100 * st.mean(v['checks']):5.0f}%" if v["checks"] else "     -")
            + med("first") + med("total")
        )
    if by_case:
        print("\nper case (mean over models):")
        variants = sorted({k[0] for k in rows})
        for case in sorted(cases):
            per = {v: [x for k, xs in cases[case].items() if k[0] == v for x in xs] for v in variants}
            print(f"  {case:<18}" + "".join(f"{v}={st.mean(per[v]):.2f}  " for v in variants if per[v]))


if __name__ == "__main__":
    main(sys.argv[1:])
