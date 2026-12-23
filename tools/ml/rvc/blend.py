"""Do averaged speaker vectors make new, natural voices? python blend.py OUTDIR  -> scored files + similarity table"""
import itertools, sys
from offline import *
from spk import clips, embed
out = pathlib.Path(sys.argv[1]); out.mkdir(parents=True, exist_ok=True)
PAIRS = [("p227", "p311"), ("p276", "p300"), ("p311", "p276"), ("p256", "p254"), ("p273", "p258"), ("p264", "p237"), ("p313", "p323"), ("p284", "p231")]
eng = Offline(48); V = {v["speaker"]: v for v in json.loads((ROOT / "models/onnx/rvc/speakers.json").read_text())["voices"]}; names, R = clips()
A = {s: eng.analyse(load16(ROOT / f"testdata/sources/{s}.wav")) for s in SOURCES}


def voice(g, f, tag):
    e = []
    for s, (phone, f0) in A.items():
        y = eng.render(phone, f0, g, f / median_f0(f0[100:-100]), 480000, "zero", 0.5); e.append(embed(y, 48000))
        if tag: sf.write(out / f"{s}__{tag}.wav", y, 48000, subtype="PCM_16")
    e = np.mean(e, 0); return e / np.linalg.norm(e)


solo = {n: voice(eng.emb[V[n]["id"]], V[n]["median_f0"], None) for n in {n for p in PAIRS for n in p}}
for a, b in PAIRS:
    ga, gb = eng.emb[V[a]["id"]], eng.emb[V[b]["id"]]; f = (V[a]["median_f0"] * V[b]["median_f0"]) ** 0.5; mean = (ga + gb) / 2
    unit = mean * (ga.norm() + gb.norm()) / 2 / mean.norm()  # the mean of two near-orthogonal rows is 0.7 as long as either
    for kind, g in (("mean", mean), ("scaled", unit)):
        e = voice(g, f, f"{a}__{b}_{kind}"); near = R @ e
        print(f"{a}+{b} {kind:6} f0 {f:5.0f} | to converted parents {e @ solo[a]:.2f} {e @ solo[b]:.2f} (parents to each other {solo[a] @ solo[b]:.2f}) | nearest of 106 real clips {names[near.argmax()]} {near.max():.2f}", flush=True)
