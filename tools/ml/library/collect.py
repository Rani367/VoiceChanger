"""Everything measured, in one file:  python collect.py WORKDIR [--save]
Prints the verdict on the blends. With --save, writes measured.json beside this script: every solo voice and every blend that passes.

WORKDIR holds  real.json, conv.json    measure.py on models/voices/vctk and on the files of rvc/rank.py
               emb.npz                 WeSpeaker embeddings of the files of rvc/rank.py: files [n], E [n, 256]
               blends.json, blends/    recipes and the files render.py made from them
               blendsm.json            measure.py on blends/
               blendss.json            score.py on blends/

A blend passes the bar of the solo voices (rvc/voices.py): mean mos >= 4.0 with no file under 3.79, median wer <= 10. Nobody has recorded a blend, so
"closer to its own clip than to anyone else's" becomes: each of its four conversions is closer to the other three than to any library voice, and the mean
of those similarities is not below 0.776, the lowest among the 103 solo voices. It also has to be a voice of its own: at most 0.76 to any other voice,
which is the closest pair among the solo voices.
"""
import json, pathlib, sys
import numpy as np, soundfile as sf
HERE = pathlib.Path(__file__).resolve().parent; sys.path[:0] = [str(HERE), str(HERE.parent / "rvc")]
from traits import Scale, derive, SOURCES
from spk import embed
ROOT = HERE.parents[2]; W = pathlib.Path(sys.argv[1]); load = lambda n: json.loads((W / n).read_text())
unit = lambda a: a / np.linalg.norm(a)
OWN, OTHER = 0.776, 0.76
KEEP = ("cpps", "hnr", "jitter_ppq5", "shimmer", "sharp", "effort", "air", "creak", "seconds", "rate", "reach")


def group(rows, key):
    out = {}
    for r in rows: p = r["file"].removesuffix(".wav").split("__"); out.setdefault(key(p), {})[p[0]] = r
    return out


def presents(sex, hz):
    """How a voice comes across. The corpus list decides where it names a sex. Otherwise pitch does: every man in the list is below 152 Hz and every
    woman above 158, and a classifier that hears only timbre (92 of 92 right, leave one out) agrees."""
    return {"F": "Feminine", "M": "Masculine"}.get(sex) or ("Masculine" if hz < 145 else "Feminine" if hz > 165 else "Between")


solo = {v["speaker"]: v for v in json.loads((ROOT / "models/onnx/rvc/speakers.json").read_text())["voices"] if v["passes"]}
real = {r["file"][:4]: derive(r) for r in load("real.json")}; real = {v: real[v] for v in solo}
conv = group(map(derive, load("conv.json")), lambda p: p[1]); scale = Scale(real, {v: conv[v] for v in solo}, {v: solo[v]["median_f0"] for v in solo})
print("agreement of real and converted speech, r:", {k: round(v, 2) for k, v in scale.agree.items()})

print("does a measure belong to the voice?  alpha: do four sources agree about the voices, r: does the speaker's own clip agree with them")
for k in ("cpps", "air", "hnr", "jitter_ppq5", "shimmer", "sharp", "effort", "seconds", "rate", "reach"):
    M = np.array([[conv[v][s][k] for s in SOURCES] for v in solo]); M = (M - M.mean(0)) / M.std(0); c = np.corrcoef(M.mean(1), [real[v][k] for v in solo])[0, 1]
    print(f"  {k:12} alpha {4 / 3 * (1 - M.var(0, ddof=1).sum() / M.sum(1).var(ddof=1)):5.2f}   r {c:5.2f}")
rnd = lambda d, n=3: {k: round(float(v), n) for k, v in d.items()}
mean = lambda rows: rnd({k: np.mean([rows[s][k] for s in SOURCES]) for k in KEEP if k not in ("creak", "seconds", "rate", "reach")})
out = []
for v, q in solo.items():
    r, f = real[v], q["median_f0"]
    out.append(dict(id=f"vctk-{v}", parts=[[q["id"], v, 1.0]], presents=presents(q["sex"], f), accent=q["accent"], pitch=[round(r["f0_low"] / r["f0_median"] * f, 1), round(f, 1), round(r["f0_high"] / r["f0_median"] * f, 1)],
                    traits=rnd(scale(conv[v], f, r)), scores={k: q["scores"][k] for k in ("mos", "mos_min", "ovrl", "similarity", "wer")}, converted=mean(conv[v]), clip=rnd({k: r[k] for k in KEEP})))
z = np.load(W / "emb.npz"); by = {}
for f, e in zip(z["files"], z["E"]): by.setdefault(str(f).split("__")[1], []).append(e)
centre = {v: unit(np.mean(by[v], 0)) for v in solo}; have = {r["id"]: r for r in out}
bm, bs, blends = group(map(derive, load("blendsm.json")), lambda p: p[2]), group(load("blendss.json"), lambda p: p[2]), []
E = {r["id"]: {s: embed(*sf.read(W / "blends" / f"{s}__{r['parts'][0][0]}__{r['id']}.wav", dtype="float32")) for s in SOURCES} for r in load("blends.json")}
for r in load("blends.json"):
    i, f = r["id"], r["f0"]; e, s = E[i], bs[i]; N = np.stack(list(centre.values())); own = [float(e[a] @ unit(np.mean([e[b] for b in SOURCES if b != a], 0))) for a in SOURCES]
    c = N @ unit(np.mean(list(e.values()), 0)); near = list(centre)[int(c.argmax())]; parents = [have[f"vctk-{p}"] for p, _ in r["parts"]]; w = np.array([w for _, w in r["parts"]], float); w /= w.sum()
    q = dict(mos=np.mean([x["mos"] for x in s.values()]), mos_min=min(x["mos"] for x in s.values()), ovrl=np.mean([x["ovrl"] for x in s.values()]), similarity=np.mean(own), wer=np.mean([s[a]["wer"] for a in SOURCES if a != "Andrea"]))
    bad = [n for n, ok in (("mos", q["mos"] >= 4.0 and q["mos_min"] >= 3.79), ("words", np.median([s[a]["wer"] for a in SOURCES if a != "Andrea"]) <= 10),
                           ("itself", all(o > (N @ e[a]).max() for o, a in zip(own, SOURCES)) and np.mean(own) >= OWN), ("new", c.max() <= OTHER)) if not ok]
    span = [float(np.exp(w @ [np.log(p["pitch"][k] / p["pitch"][1]) for p in parents])) for k in (0, 2)]  # the melody of a blend reaches as far as its parents' on average
    blends.append(dict(id=i, parts=[[solo[p]["id"], p, round(float(x), 3)] for (p, _), x in zip(r["parts"], w)], presents=parents[0]["presents"] if len({p["presents"] for p in parents}) == 1 else "Between", accent=None, pitch=[round(f * span[0], 1), f, round(f * span[1], 1)],
                       traits=rnd(scale(bm[i], f) | dict(energy=float(w @ [p["traits"]["energy"] for p in parents]))), scores=rnd(q, 2), converted=mean(bm[i]), nearest=[near, round(float(c.max()), 3)], fails=bad))
    b = blends[-1]; print(f"{i:4} {'+'.join(p for p, _ in r['parts']):15} {f:4.0f} Hz", *(f"{k[:3]} {v:.2f}" for k, v in b["traits"].items()), "|", *(f"{k} {v}" for k, v in b["scores"].items()), "| near", *b["nearest"], "FAILS " + ", ".join(bad) if bad else "")
(W / "all.json").write_text(json.dumps(dict(solo=out, blends=blends)))
if "--save" in sys.argv:
    keep = out + [{k: v for k, v in b.items() if k != "fails"} for b in blends if not b["fails"]]
    (HERE / "measured.json").write_text("[\n" + ",\n".join(json.dumps(v) for v in keep) + "\n]\n"); print(len(keep), "voices saved")
