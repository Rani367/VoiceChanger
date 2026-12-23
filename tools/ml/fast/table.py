"""Paired summary of score.py json files against the first one: python table.py BASE.json OTHER.json ...   wer leaves out Andrea (her transcript is empty).
`+-` is the standard error of the mean paired difference; a difference within twice that is noise."""
import json, pathlib, sys
import numpy as np
R = {pathlib.Path(p).stem: {r["file"]: r for r in json.load(open(p))} for p in sys.argv[1:]}; base = next(iter(R.values())); K = ["mos", "ovrl", "tgt", "src", "wer", "f0r"]
print(f"{'':16}" + "".join(f"{k:>18}" for k in K) + "   lowest mos  worst wer")
for n, r in R.items():
    row = f"{n:16}"; f = [q for q in base if q in r]
    for k in K:
        g = [q for q in f if k != "wer" or not q.startswith("Andrea")]; a, b = (np.array([x[q][k] for q in g]) for x in (r, base)); d = a - b; row += f"{np.nanmean(a):7.2f} {np.nanmean(d):+5.2f}+-{np.nanstd(d) / len(g) ** .5:.2f}" if r is not base else f"{np.nanmean(a):7.2f}           "
    print(row, f"{min(x['mos'] for x in r.values()):8.2f}", "  ", max((x["wer"], q) for q, x in r.items() if not q.startswith("Andrea")))
