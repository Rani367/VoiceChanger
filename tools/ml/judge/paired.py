"""Head to head on the same 20 files (10 sources x p227, p276) with fair streaming. usage: paired.py WORK_DIR"""
import json, pathlib, sys
import numpy as np, soundfile as sf
import fair
W = pathlib.Path(sys.argv[1]); O = fair.ROOT / "out"; L = lambda n: json.load(open(W / f"scores/{n}.json"))
E = {"rvc 146 ms, running pitch": (("rvc-146-causal", W), ("rvc-146-new", W)), "chatterbox 520 ms": (("chatterbox-stream", O), ("cb-520-new", W)), "chatterbox 320 ms": (("chatterbox-stream-320", O), ("cb-320-new", W)), "meanvc2 145 ms": (("meanvc2-stream", O), ("mv-145-new", W))}
smos = dict(Andrea=4.30, Antoni=3.53, Blake=3.45, Butter=4.27, Darius=3.27, Deepak=2.88, Erick=3.80, Glenn=4.22, Midlands_Bedfordshire_Dialect=4.25, english_with_german_accent=4.29); bad = {"Andrea", "Erick"}
def hi(p): x, sr = sf.read(p, dtype="float32", always_2d=True); P = np.abs(np.fft.rfft(x.mean(1))) ** 2; f = np.fft.rfftfreq(len(x), 1 / sr); return 100 * P[f > 8000].sum() / P[f > 60].sum()
for n, parts in E.items():
    R = [dict(r, path=d / k / r["file"]) for k, d in parts for r in L(k) if r["target"] in ("p227", "p276")]; g = lambda k, q=R: np.array([r[k] for r in q]); w = [r for r in R if r["source"] not in bad]; w2 = [r for r in w if r["source"] != "Glenn"]
    by = {s: np.mean([r["mos"] for r in R if r["source"] == s]) for s in smos}; c = np.corrcoef(list(smos.values()), list(by.values()))[0, 1]
    print(f"{n:26} n {len(R)} mos {g('mos').mean():.2f} min {g('mos').min():.2f} below 4: {(g('mos') < 4).sum():2} ovrl {g('ovrl').mean():.2f} tgt {g('tgt').mean():.2f} src {g('src').mean():.2f} f0r {np.nanmean(g('f0r')):.2f} | wer 8 sources {g('wer', w).mean():.1f}, without Glenn {g('wer', w2).mean():.1f} median {np.median(g('wer', w2)):.1f} | mos follows source mos r={c:.2f} | >8k p276 {np.mean([hi(r['path']) for r in R if r['target'] == 'p276']):.2f}%")
print("real p276 >8k", round(hi(fair.ROOT / "models/voices/vctk/p276_023.wav"), 2))
for n, d in (("chatterbox-offline", O), ("rvc-offline", O)): print(n, ">8k p276+p300:", round(np.mean([hi(p) for p in (d / n).glob("*__p*.wav") if p.stem[-4:] in ("p276", "p300")]), 2), "real", 5.1)
