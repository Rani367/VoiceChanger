"""models/onnx/rvc/speakers.json.  step 1: voices.py map (from idmap.py).  step 2: voices.py rank SCORES.json EMB.npz adds scores and a verdict.

A voice passes when all of this holds over the four sources, offline: mean mos >= 4.0 and no file below 3.79 (the lowest real VCTK clip),
its conversions are closer to its own real clip than to any of the 105 others in at least 3 of 4 cases, mean similarity >= 0.5,
and the words survive (median wer <= 10 on the three English sources; Andrea speaks another language, whisper returns no reference text).
"""
import collections, json, pathlib, sys, tempfile
import numpy as np
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from offline import ROOT, voice_f0
OUT, TMP = ROOT / "models/onnx/rvc/speakers.json", pathlib.Path(tempfile.gettempdir())
# rows whose speaker has no clip in models/voices/vctk; the table is in numeric order, so the neighbours pin the name
GAPS = {42: "p268", 66: "p295", 97: "p340", 105: "p362"}


def make_map():
    vf = voice_f0(); m = {i: (sp, sim, mc, mi) for i, sp, sim, mc, mi, *_ in json.load(open(TMP / "idmap48.json"))}; v = []
    for i in range(1, 109):
        if i in GAPS: v.append(dict(id=i, speaker=GAPS[i], map="inferred from table order", map_similarity=None, map_margin=None, median_f0=None)); continue
        sp, sim, mc, mi = m[i]; v.append(dict(id=i, speaker=sp, map="matched", map_similarity=round(sim, 3), map_margin=round(min(mc, mi), 3), median_f0=vf[sp]))
    info = json.load(open(TMP / "vctk_info.json"))  # sex and accent from the VCTK speaker list
    for x in v: q = info.get(x["speaker"]); x.update(sex=q[2] if q else None, accent=q[3] if q else None, region=q[4] if q else None)
    names = [x["speaker"] for x in v]; assert names == sorted(names) and len(set(names)) == 108
    return dict(note="row 0 of the table is a copy of row 1", voices=v)


def rank(d, scores, emb):
    z = np.load(emb); clips = list(z["clips"]); S = z["E"] @ z["R"].T; top = collections.defaultdict(list); g = collections.defaultdict(list)
    for f, row in zip(z["files"], S):
        t = clips.index(f.split("__")[1]); own = row[t]; row[t] = -1; top[clips[t]].append(own - row.max())
    for r in json.load(open(scores)): g[r["target"]].append(r)
    for v in d["voices"]:
        r = g.get(v["speaker"])
        if not r: v.update(scores=None, passes=False, why="no reference clip, not scored"); continue
        m = lambda k: float(np.mean([x[k] for x in r])); w = [x["wer"] for x in r if x["source"] != "Andrea"]
        q = dict(mos=round(m("mos"), 2), mos_min=round(min(x["mos"] for x in r), 2), ovrl=round(m("ovrl"), 2), similarity=round(m("tgt"), 2), closest_to_own_clip=int(sum(a > 0 for a in top[v["speaker"]])), wer=round(float(np.mean(w)), 1))
        bad = [n for n, ok in (("mos", q["mos"] >= 4.0 and q["mos_min"] >= 3.79), ("identity", q["closest_to_own_clip"] >= 3), ("similarity", q["similarity"] >= 0.5), ("words", np.median(w) <= 10)) if not ok]
        v.update(scores=q, passes=not bad, why=", ".join(bad) or None)
    ok = [v for v in d["voices"] if v["passes"]]; key = lambda v: v["scores"]["mos"] / 5 + v["scores"]["similarity"] - v["scores"]["wer"] / 100
    for n, v in enumerate(sorted(ok, key=key, reverse=True), 1): v["rank"] = n
    print(len(ok), "of", len(d["voices"]), "pass; rejected:", [(v["speaker"], v["why"]) for v in d["voices"] if not v["passes"]])
    print("best:", [v["speaker"] for v in sorted(ok, key=key, reverse=True)[:12]], " weakest passing:", [v["speaker"] for v in sorted(ok, key=key)[:8]])


d = make_map()
if sys.argv[1] == "rank": rank(d, *sys.argv[2:])
OUT.write_text(json.dumps(d, indent=1))
