"""Which VCTK speaker is each row of the speaker table? Convert two sources with every id, embed as score.py does, match."""
import json, pathlib, sys, time, tempfile
import numpy as np
from scipy.optimize import linear_sum_assignment
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from offline import *
from spk import clips as ref_clips, embed
khz, TMP = int(sys.argv[1]) if len(sys.argv) > 1 else 48, pathlib.Path(tempfile.gettempdir())
t0 = time.time(); eng = Offline(khz); clips, R = ref_clips()
E_ = np.zeros((109, 2, 256), np.float32)
for k, s in enumerate(("Antoni", "Andrea")):  # one male, one female
    x = load16(ROOT / f"testdata/sources/{s}.wav")[:16000 * 6]; phone, f0 = eng.analyse(x)
    for i in range(109):  # keep the source's own pitch, so the match rests on timbre alone
        E_[i, k] = embed(eng.render(phone, f0, eng.emb[i], 1.0, len(x) * khz // 16), khz * 1000)
    print(s, time.time() - t0, flush=True)
np.save(TMP / f"ids{khz}.npy", E_)
S = (E_ @ R.T).mean(1); r, c = linear_sum_assignment(-S[1:]); r = r + 1
best = S[1:].argmax(1); print("hungarian == plain argmax:", (S[r].argmax(1) == c).mean(), "mean matched sim", S[r, c].mean())
rows = []
for i, j in zip(r, c):
    row = S[i].copy(); row[j] = -1; col = S[1:, j].copy(); col[i - 1] = -1
    rows.append((int(i), clips[j], float(S[i, j]), float(S[i, j] - row.max()), float(S[i, j] - col.max()), float(E_[i, 0] @ R[j]), float(E_[i, 1] @ R[j])))
for q in sorted(rows): print("%3d %s sim %.3f  margin over other clips %+.3f  over other ids %+.3f  (%.2f %.2f)" % q)
json.dump(sorted(rows), open(TMP / f"idmap{khz}.json", "w"))
