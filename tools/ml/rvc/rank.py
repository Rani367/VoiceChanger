"""Render every table row from the four sources into SOURCE__SPEAKER.wav: python rank.py OUTDIR FIRST LAST"""
import sys
from offline import *
out, lo, hi = pathlib.Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]); out.mkdir(parents=True, exist_ok=True)
eng, V = Offline(48), [v for v in json.loads((ROOT / "models/onnx/rvc/speakers.json").read_text())["voices"] if lo <= v["id"] <= hi]
A = {s: eng.analyse(load16(ROOT / f"testdata/sources/{s}.wav")) for s in SOURCES}
for v in V:
    if v["median_f0"] is None: continue  # no clip to take the pitch or the likeness from
    for s, (phone, f0) in A.items():
        sf.write(out / f"{s}__{v['speaker']}.wav", eng.render(phone, f0, eng.emb[v["id"]], v["median_f0"] / median_f0(f0[100:-100]), 480000, "zero", 0.5), 48000, subtype="PCM_16")
