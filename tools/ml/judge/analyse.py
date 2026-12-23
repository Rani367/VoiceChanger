"""Tables from score.py's json files, plus what score.py does not measure: word errors only where the reference is usable, similarity to the unseen half of the voice clip,
real-clip ceilings, energy above 8 kHz. usage: analyse.py WORK_DIR"""
import json, pathlib, sys
import numpy as np, soundfile as sf, soxr
import fair
W = pathlib.Path(sys.argv[1]); src = (fair.ML / "score.py").read_text(); assert src.rstrip().endswith("main()")
ns = {"__name__": "score", "__file__": str(fair.ML / "score.py")}; exec(compile(src.rstrip()[:-len("main()")], "score.py", "exec"), ns)
embed, load16, T = ns["embed"], ns["load16"], ("p227", "p311", "p276", "p300")
SRC = sorted(p for p in (fair.ROOT / "testdata/sources").glob("*.wav")); ref = {p.stem: r for p, r in zip(SRC, ns["transcribe"](SRC))}; bad = {s for s, r in ref.items() if len(r) < 5}
for s, r in ref.items(): print(f"ref {s[:20]:20} {len(r):3} words: {' '.join(r)[:110]}")
h = {(t, k): embed(load16(W / f"half/{t}_{k}.wav")) for t in T for k in "ab"}; full = {t: embed(load16(fair.ROOT / f"models/voices/vctk/{t}_023.wav")) for t in T}
print("real voice: half a vs half b", {t: round(float(h[t, "a"] @ h[t, "b"]), 2) for t in T}, "mean", round(float(np.mean([h[t, "a"] @ h[t, "b"] for t in T])), 2))
import torch, distillmos
torch.set_num_threads(3); M = distillmos.ConvTransformerSQAModel().eval()
def mos(p):
    with torch.no_grad(): return float(M(torch.from_numpy(load16(p))[None]))
clips = [fair.ROOT / f"models/voices/vctk/{t}_023.wav" for t in T]; m = [mos(p) for p in clips]; o = [ns["dnsmos"](load16(p)) for p in clips]
print("real target clips: mos", dict(zip(T, np.round(m, 2))), "mean", round(np.mean(m), 2), "ovrl", round(np.mean(o), 2)); print("sources: mos", {p.stem[:10]: round(mos(p), 2) for p in SRC})
def hi(p, lo=8000):
    x, sr = sf.read(p, dtype="float32", always_2d=True); x = x.mean(1); P = np.abs(np.fft.rfft(x)) ** 2; f = np.fft.rfftfreq(len(x), 1 / sr); return 100 * P[f > lo].sum() / P[f > 60].sum()
print("energy above 8 kHz %, real targets:", {t: round(hi(p), 2) for t, p in zip(T, clips)})
dirs = {p.stem: (W / p.stem if (W / p.stem).is_dir() else fair.ROOT / "out" / p.stem) for p in sorted((W / "scores").glob("*.json")) if p.stem != "real"}
print(f"\n{'folder':26} n   mos  p10  min  ovrl  tgt  min  src  | wer n  mean  med  max | f0r | unseen  %>8k | by source mos / wer")
J = {}
for name, d in dirs.items():
    R = json.load(open(W / "scores" / f"{name}.json")); J[name] = R; g = lambda k, r=R: np.array([q[k] for q in r]); ok = [q for q in R if q["source"] not in bad]; w = g("wer", ok)
    old = [q for q in R if q["target"] in T]; un = np.mean([embed(load16(d / q["file"])) @ h[q["target"], "b"] for q in old]); S = sorted({q["source"] for q in R})
    per = " ".join(f"{s[:6]} {np.mean([q['mos'] for q in R if q['source'] == s]):.2f}/{'-' if s in bad else format(np.mean([q['wer'] for q in R if q['source'] == s]), '.0f')}" for s in S)
    print(f"{name:26} {len(R):2} {g('mos').mean():5.2f} {np.percentile(g('mos'), 10):4.2f} {g('mos').min():4.2f} {g('ovrl').mean():5.2f} {g('tgt').mean():5.2f} {g('tgt').min():4.2f} {g('src').mean():5.2f}  | {len(ok):2} {w.mean():6.1f} {np.median(w):5.1f} {w.max():4.0f} | {np.nanmean(g('f0r')):.2f} | {un:.2f}  {np.mean([hi(d / q['file']) for q in R]):5.2f} | {per}")
print()
for name, R in J.items():
    f = lambda k, rev=False, r=R: ", ".join(f"{q['file'][:-4][:22]} {q[k]:.2f}" for q in sorted(r, key=lambda q: q[k], reverse=rev)[:3]); print(f"{name:26} worst mos: {f('mos')} | tgt: {f('tgt')} | wer: {f('wer', True, [q for q in R if q['source'] not in bad])}")
print("\ntarget means (mos/tgt):"); [print(f"{n:26}", " ".join(f"{t} {np.mean([q['mos'] for q in R if q['target'] == t]):.2f}/{np.mean([q['tgt'] for q in R if q['target'] == t]):.2f}" for t in T if any(q['target'] == t for q in R))) for n, R in J.items()]
