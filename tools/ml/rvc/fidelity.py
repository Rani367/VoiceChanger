"""Mean log-mel distance in dB between a stream and the same stream with 400 ms of lookahead and 4 s of window, same noise.
Much steadier than mos or wer on a few files, so it is the tuning tool. Extra keys: pad=0 drops the silent frames, cold=1 starts with zeros.  python fidelity.py SOURCE TARGET name:key=val,... ..."""
import sys, librosa, stream
from stream import *
from golden import Replay


def mel(y):
    m = librosa.feature.melspectrogram(y=y, sr=48000, n_fft=1024, hop_length=480, n_mels=80, fmax=12000, power=2.0); return 10 * np.log10(m + 1e-6)


s, t = sys.argv[1:3]; from sweep import Memo
m = Models(1); m.fr, m.cv, m.rm = Memo(m.fr), Memo(m.cv), Memo(m.rm); x = load48(ROOT / f"testdata/sources/{s}.wav")[:48000 * 7]; r = np.random.default_rng(3)
V = {v["speaker"]: v for v in json.loads((MODELS / "speakers.json").read_text())["voices"]}; med = json.loads((MODELS / "source_f0.json").read_text())
Z, N = r.standard_normal((192, 1200), np.float32), r.standard_normal(1200 * 480, np.float32); ref = None
for spec in ["ref:block=8,look=40,window=400,fresh=400,text=400"] + sys.argv[3:]:
    name, kv = spec.split(":"); kv = {k: float(v) if k in ("noise", "norm", "gate") else v if k == "uv" else int(v) for k, v in (q.split("=") for q in kv.split(",") if q)}
    stream.PAD = kv.pop("pad", 10); cold = kv.pop("cold", 0)
    st = Stream(m, m.emb[V[t]["id"]], V[t]["median_f0"] / med[s], **kv); st.rng = Replay(Z, N)
    if cold: st.feats = np.zeros((1, st.W // 2, 512), np.float32); st.count = 0.0; st.acc = st.acc * 0
    M = mel(run(st, x))
    if ref is None: ref = M; loud = ref.max(0) > ref.max() - 45; continue
    d = np.abs(M - ref).mean(0); print(f"{s:8} {name:14} latency {st.latency_ms:4.0f} ms   {d[loud].mean():.2f} dB   first 2 s {d[:200][loud[:200]].mean():.2f}   later {d[200:][loud[200:]].mean():.2f}", flush=True)
