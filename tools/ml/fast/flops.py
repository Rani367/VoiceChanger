"""Arithmetic of one run of an ONNX graph, counted from the shapes ONNX Runtime really used (its profiler), not from the file.

`count(session_factory, feeds)` -> dict(gflop, by_op, ms_by_op). 1 GFLOP = 1e9 multiplications and additions. Counted: MatMul, Gemm, Conv,
ConvTranspose, GRU; everything else (normalisation, activation, copies) is left out, it is a few per cent."""
import collections, json, os, pathlib, tempfile
import numpy as np, onnxruntime as ort

prod = lambda s: int(np.prod(s, dtype=np.int64)) if len(s) else 1


def macs(op, ins, outs, attrs=None):
    if op in ("MatMul", "FusedMatMul", "Gemm", "MatMulIntegerToFloat", "DynamicQuantizeMatMul", "MatMulInteger", "MatMulNBits"): return prod(outs[0]) * ins[0][-1]
    if op in ("Conv", "FusedConv", "NhwcFusedConv", "ConvInteger", "QLinearConv"): return prod(outs[0]) * prod(ins[1][1:])
    if op == "ConvTranspose": return prod(ins[0]) * prod(ins[1][1:])
    if op == "GRU": s, b, i = ins[0]; h = outs[0][-1]; return s * b * outs[0][1] * 3 * h * (i + h)
    return 0


def session(model, threads=1, profile=None, sme=True, **over):
    o = ort.SessionOptions(); o.intra_op_num_threads = threads; o.inter_op_num_threads = 1; o.log_severity_level = 3
    if not sme: o.add_session_config_entry("mlas.disable_kleidiai", "1")  # plain NEON: same 32 operations per cycle as AVX2 with FMA
    for k, v in over.items(): o.add_free_dimension_override_by_name(k, v)
    if profile: o.enable_profiling = True; o.profile_file_prefix = profile
    return ort.InferenceSession(str(model), o, providers=["CPUExecutionProvider"])


def count(model, feed, runs=3, **kw):
    """returns GFLOP of one run, GFLOP by operator, and ms by operator (best of `runs`)"""
    with tempfile.TemporaryDirectory() as d:
        s = session(model, profile=os.path.join(d, "p"), **kw)
        for _ in range(runs): s.run(None, feed)
        ev = json.loads(pathlib.Path(s.end_profiling()).read_text())
    fl, ms, seen = collections.Counter(), collections.defaultdict(lambda: collections.defaultdict(list)), collections.Counter()
    for e in ev:
        a = e.get("args", {})
        if e.get("cat") != "Node" or not e["name"].endswith("_kernel_time"): continue
        sh = lambda k: [list(v.values())[0] for v in a.get(k, [])]; ms[a["op_name"]][e["name"]].append(e["dur"] / 1000)
        seen[e["name"]] += 1
        if seen[e["name"]] == 1: fl[a["op_name"]] += 2e-9 * macs(a["op_name"], sh("input_type_shape"), sh("output_type_shape"))
    return sum(fl.values()), {k: round(v, 3) for k, v in fl.items() if v}, {k: round(sum(min(x) for x in v.values()), 2) for k, v in sorted(ms.items(), key=lambda q: -sum(min(x) for x in q[1].values()))}


def feeds(B=8, R=6, W=200, T=200, F=32, pad=10):
    """inputs of the five approved graphs for one step"""
    z = lambda *s: np.random.default_rng(0).standard_normal(s).astype(np.float32); L = B + R; M = pathlib.Path(__file__).resolve().parents[3] / "models/onnx/rvc"
    return {"front": (M / "front.onnx", dict(audio=z(1, 160 * B + 80) * .1, acc=np.ones((1, 2, 512), np.float32), count=np.array(100, np.float32))),
            "content": (M / "content.onnx", dict(feats=z(1, W // 2 + pad, 512) * .1)), "rmvpe": (M / "rmvpe.onnx", dict(mel=z(1, 128, F))),
            "latent48": (M / "latent48.onnx", dict(phone=z(1, T + 2 * pad, 768), pitch=np.ones((1, T + 2 * pad), np.int64), g=z(1, 256, 1), noise=z(1, 192, 24 + L + 2 * pad), flow_head=np.array(T - 24 - L))),
            "decoder48": (M / "decoder48.onnx", dict(z=z(1, L, 192), source=z(1, 480 * L) * .1, g=z(1, 256, 1), ctx=np.zeros((1, 53492), np.float32), advance=np.array(B)))}


if __name__ == "__main__":
    tot = 0; tt = [0, 0]
    for n, (m, f) in feeds().items():
        g, op, ms = count(m, f); g2, _, ms2 = count(m, f, sme=False); tot += g; a, b = sum(ms.values()), sum(ms2.values()); tt[0] += a; tt[1] += b
        print(f"{n:10} {g:6.2f} GFLOP/step {g / .08:6.0f} GFLOP/s   SME {a:6.1f} ms  NEON {b:6.1f} ms  {g / b * 1e3:4.0f} GFLOPS on NEON  {op}  {dict(list(ms2.items())[:5])}", flush=True)
    print(f"total {tot:.1f} GFLOP per 80 ms, {tot / .08:.0f} per second of audio; best-case serial {tt[0]:.0f} ms with SME, {tt[1]:.0f} ms NEON, 1 thread"); os.system("uptime")
