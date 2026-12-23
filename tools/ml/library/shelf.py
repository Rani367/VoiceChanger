"""Proposes the first shelf:  python shelf.py STARTER_ID,...   prints 24 ids; the choice itself is the `shelf` column of words.tsv.

Starting from the starters, it adds the voice that is farthest from all chosen ones (pitch counts double, then breath, grit, brightness), minus a penalty
for weaker scores and for an accent or a presentation that is already well covered."""
import collections, json, pathlib, sys
import numpy as np
HERE = pathlib.Path(__file__).resolve().parent; V = json.loads((HERE / "measured.json").read_text())
kind = [v["presents"] for v in V]; accent = [v["accent"] or ("Mixed" if len(v["parts"]) > 1 else "Unknown") for v in V]
X = np.array([[2 * np.log2(v["pitch"][1] / 75) / np.log2(270 / 75), *(v["traits"][k] for k in ("breath", "grit", "brightness"))] for v in V])
mos = np.array([v["scores"]["mos"] for v in V]); low = np.array([v["scores"]["mos_min"] for v in V]); wer = np.array([v["scores"]["wer"] for v in V])
quality = (mos - mos.mean()) / mos.std() + (low - low.mean()) / low.std() - (wer - wer.mean()) / wer.std()
sim = np.array([v["scores"]["similarity"] for v in V]); solo = np.array([len(v["parts"]) == 1 for v in V]); quality += np.where(solo, (sim - sim[solo].mean()) / sim[solo].std(), 0)
ids = [v["id"] for v in V]; picked = [ids.index(i) for i in sys.argv[1].split(",")]
while len(picked) < 24:
    far = np.sqrt(((X[:, None] - X[picked]) ** 2).sum(-1)).min(1); have, said = collections.Counter(kind[i] for i in picked), collections.Counter(accent[i] for i in picked)
    score = far + 0.05 * np.clip(quality, -4, 2) - np.array([0.12 * max(0, said[a] - 2) + (9 if have[k] >= (3 if k == "Between" else 11) else 0) for a, k in zip(accent, kind)])
    score[picked] = -9; picked.append(int(score.argmax()))
for i in sorted(picked, key=lambda i: X[i, 0]): print(ids[i], f"{V[i]['pitch'][1]:.0f} Hz", kind[i], accent[i], *(f"{k} {x:.2f}" for k, x in V[i]["traits"].items()), f"mos {mos[i]} lowest {low[i]} wer {wer[i]} sim {sim[i]}")
print(",".join(ids[i] for i in picked))
