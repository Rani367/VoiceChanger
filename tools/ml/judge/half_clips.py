"""Write the first and second half of the test voices' clips, and fit MeanVC 2 voices on the first half only. usage: half_clips.py DIR"""
import pathlib, sys
import numpy as np, soundfile as sf
import fair
d = pathlib.Path(sys.argv[1]); d.mkdir(parents=True, exist_ok=True); T = ("p227", "p311", "p276", "p300")
for t in T:
    x, r = sf.read(fair.ROOT / f"models/voices/vctk/{t}_023.wav", dtype="float32"); print(t, f"{len(x) / r:.1f} s at {r}"); sf.write(d / f"{t}_a.wav", x[:len(x) // 2], r, subtype="FLOAT"); sf.write(d / f"{t}_b.wav", x[len(x) // 2:], r, subtype="FLOAT")
sys.path.insert(0, str(fair.ML / "meanvc2")); import torch, fit_voice as fv
torch.set_num_threads(1); enc, dit = fv.load_encoder(), fv.load_dit("40ms"); s, tr = fv.fit(dit, [fv.features(enc, d / f"{t}_a.wav", 1) for t in T], 150, batch=6)
np.savez(d / "voices_half_40.npz", ids=np.array(T), spk=s.numpy()); print("mse", tr[0][1], tr[-1][1])
