"""Stream the 16 test files under several settings: python sweep.py OUTDIR name:key=val,key=val ...
ContentVec and RMVPE results do not depend on the target voice, so they are computed once per source."""
import hashlib, sys
from stream import *


class Memo:
    def __init__(s, se): s.se, s.d = se, {}
    def run(s, o, feed):
        k = hashlib.blake2b(b"".join(v.tobytes() for v in feed.values()), digest_size=16).digest()
        if k not in s.d: s.d[k] = s.se.run(o, feed)
        return s.d[k]


if __name__ == "__main__":
    sources, targets = SOURCES, TARGETS
    if sys.argv[1] == "--tune": sources, targets = ("Blake", "Darius", "Antoni", "english_with_german_accent", "Butter", "Midlands_Bedfordshire_Dialect"), ("p311", "p276"); del sys.argv[1]  # English only, for wer
    m = Models(1); m.fr, m.cv, m.rm = Memo(m.fr), Memo(m.cv), Memo(m.rm); out = pathlib.Path(sys.argv[1])
    V = {v["speaker"]: v for v in json.loads((MODELS / "speakers.json").read_text())["voices"]}; med = json.loads((MODELS / "source_f0.json").read_text())
    X = {s: load48(ROOT / f"testdata/sources/{s}.wav") for s in sources}
    for spec in sys.argv[2:]:
        name, kv = spec.split(":"); kv = dict(q.split("=") for q in kv.split(",") if q); kv = {k: v if k == "uv" else float(v) if k in ("noise", "norm", "gate") else int(v) for k, v in kv.items()}
        (out / name).mkdir(parents=True, exist_ok=True)
        for s, x in X.items():
            for t in targets:
                st = Stream(m, m.emb[V[t]["id"]], V[t]["median_f0"] / med[s], **kv); sf.write(out / name / f"{s}__{t}.wav", run(st, x), 48000, subtype="PCM_16")
        print(name, f"latency {st.latency_ms:.0f} ms", flush=True)
