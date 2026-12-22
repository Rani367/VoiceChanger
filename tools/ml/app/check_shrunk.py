"""The shrunken graphs against the originals on the recorded inputs of one step: signal to error in dB, loading time, and time per run.   check_shrunk.py DIR"""
import os, pathlib, sys, time
os.environ["ORT_DISABLE_TELEMETRY"] = "1"
import numpy as np, onnxruntime as ort
D = pathlib.Path(sys.argv[1]); SRC = pathlib.Path(__file__).resolve().parents[3] / "models/onnx/rvc-fast"


def run(p, z):
    o = ort.SessionOptions(); o.intra_op_num_threads = 1; o.log_severity_level = 3; t = time.time(); s = ort.InferenceSession(str(p), o, providers=["CPUExecutionProvider"]); t = time.time() - t
    ins = s.get_inputs(); feed = {i.name: z[i.name].reshape(i.shape).astype(np.float32 if i.type == "tensor(float)" else np.int64) for i in ins}; best = 1e9
    for _ in range(15): b = time.perf_counter(); y = s.run(None, feed); best = min(best, time.perf_counter() - b)
    return dict(zip((q.name for q in s.get_outputs()), y)), t, 1e3 * best


db = lambda a, b: 10 * np.log10((a.astype(float) ** 2).sum() / (((a - b).astype(float) ** 2).sum() + 1e-30))
f = np.load(SRC / "golden/fcpe.npz"); cases = [("fcpe", dict(mel=f["log_mel"][None]))] + [(n, np.load(SRC / f"golden/{k}.npz")) for k in ("content", "latent", "decoder") for n in ([f"{k}_8_6", f"{k}_8_6_q8"] if k != "decoder" else [f"{k}_8_6", f"{k}_8_6_sme"])]
for n, z in cases:
    a, ta, ra = run(SRC / f"{n}.onnx", z); b, tb, rb = run(D / f"{n}.onnx", z)
    print(f"{n:16}", " ".join(f"{k} {db(a[k], b[k]):.0f} dB" for k in a), f"  load {ta:.1f} -> {tb:.1f} s   run {ra:.1f} -> {rb:.1f} ms", flush=True)
print("load average", os.getloadavg()[0])
