"""One graph on the CoreML provider with fixed shapes, against the CPU provider.
usage: bench_coreml.py GRAPH UNITS(CPUAndGPU|CPUAndNeuralEngine|ALL) key=dim ...    e.g. vocoder CPUAndGPU frames=500"""
import os, sys, time, tempfile
import numpy as np, onnxruntime as ort
from engine import ONNX

name, units = sys.argv[1:3]; dims = {k: int(v) for k, v in (a.split("=") for a in sys.argv[3:])}
rng = np.random.default_rng(0)


def session(providers, threads=3):
    o = ort.SessionOptions(); o.intra_op_num_threads = threads; o.log_severity_level = 3
    for k, v in dims.items(): o.add_free_dimension_override_by_name(k, v)
    t = time.perf_counter(); s = ort.InferenceSession(str(ONNX / f"{name}.onnx"), o, providers=providers); return s, time.perf_counter() - t


def feeds(s):
    f = {}
    for i in s.get_inputs():
        sh = [d if isinstance(d, int) else dims[d] for d in i.shape]
        if i.type == "tensor(int64)": f[i.name] = rng.integers(0, 6561, sh)
        else: f[i.name] = (rng.standard_normal(sh) * (0.05 if i.name.startswith("wav") else 1)).astype(np.float32)
        if i.name == "mel": f[i.name] -= 5
        if i.name in "tr": f[i.name][:] = dict(t=0, r=.5)[i.name]
        if i.name == "peak": f[i.name][:] = 1.5
    return f


def timed(s, f, n=15):
    t0 = time.perf_counter(); y = s.run(None, f); first = time.perf_counter() - t0; t = []
    for _ in range(n): a = time.perf_counter(); s.run(None, f); t.append(1000 * (time.perf_counter() - a))
    return y, first, t


cpu, _ = session(["CPUExecutionProvider"]); f = feeds(cpu); y, _, tc = timed(cpu, f)
cache = tempfile.mkdtemp(prefix="coreml-", dir=os.environ.get("CML_CACHE"))
opt = {"ModelFormat": "MLProgram", "MLComputeUnits": units, "RequireStaticInputShapes": "1", "ModelCacheDirectory": cache}
s, load = session([("CoreMLExecutionProvider", opt), "CPUExecutionProvider"]); z, first, tg = timed(s, f); del s
_, again = session([("CoreMLExecutionProvider", opt), "CPUExecutionProvider"])
print(f"{name} {dims} CPU 3 threads p50 {np.median(tc):.1f} best {min(tc):.1f} ms | {units}: load {load:.1f} s, cached load {again:.1f} s, first run {1000 * first:.0f} ms, p50 {np.median(tg):.1f} p99 {np.percentile(tg, 99):.1f} best {min(tg):.1f} ms | "
      f"max difference {max(np.abs(np.asarray(a, np.float64) - b).max() for a, b in zip(y, z)):.1e} | load average {os.getloadavg()[0]:.0f}", flush=True)
