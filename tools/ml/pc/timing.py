"""How long does one 80 ms block of the live engine take on this computer?

Needs only the layouts of the networks (*.onnx without their weights). The weights are random numbers of the
right type and size, because time depends on the arithmetic and not on its values.
    python timing.py LAYOUTS WORK [--tiers q8,f32,sme] [--threads 1,2,4] [--secs 20]
"""
import argparse, os, pathlib, platform, shutil, time
os.environ["ORT_DISABLE_TELEMETRY"] = "1"
import numpy as np, onnx, onnxruntime as ort

TIERS = {"q8": ("content_8_6_q8", "latent_8_6_q8", "decoder_8_6"), "f32": ("content_8_6", "latent_8_6", "decoder_8_6"), "sme": ("content_8_6", "latent_8_6", "decoder_8_6_sme")}
TYPES = {onnx.TensorProto.FLOAT: np.float32, onnx.TensorProto.UINT8: np.uint8, onnx.TensorProto.INT8: np.int8, onnx.TensorProto.INT64: np.int64, onnx.TensorProto.INT32: np.int32}


def fill(layouts, work, names):
    """Writes the weight files that the layouts point to."""
    work.mkdir(parents=True, exist_ok=True)
    rng, files = np.random.default_rng(1), {}
    for n in names:
        shutil.copy(layouts / f"{n}.onnx", work)
        for t in onnx.load(layouts / f"{n}.onnx", load_external_data=False).graph.initializer:
            if t.data_location != onnx.TensorProto.EXTERNAL: continue
            e = {x.key: x.value for x in t.external_data}; at, size, kind = int(e.get("offset", 0)), int(e["length"]), TYPES[t.data_type]
            f = files.get(e["location"]) or files.setdefault(e["location"], open(work / e["location"], "w+b"))
            count = size // np.dtype(kind).itemsize  # whole numbers are positions in tables: zero is always valid
            f.seek(at); f.write((rng.standard_normal(count, np.float32) * 0.02 if kind == np.float32 else np.zeros(count, kind) if kind in (np.int64, np.int32) else rng.integers(0, 120, count).astype(kind)).tobytes())
    for f in files.values(): f.close()


def inputs(s):
    kinds = {"tensor(float)": np.float32, "tensor(int64)": np.int64}; rng = np.random.default_rng(2); out = {}
    for i in s.get_inputs():
        assert all(isinstance(d, int) for d in i.shape), (i.name, i.shape)
        k = kinds[i.type]; out[i.name] = np.full(i.shape, 50, k) if k == np.int64 else np.asarray(rng.standard_normal(i.shape) * 0.1, k)
    return out


def main():
    p = argparse.ArgumentParser(); p.add_argument("layouts", type=pathlib.Path); p.add_argument("work", type=pathlib.Path)
    p.add_argument("--tiers", default="q8,f32"); p.add_argument("--threads", default="1,2,4"); p.add_argument("--secs", type=float, default=20)
    a = p.parse_args(); block = 0.08
    print(platform.processor() or platform.machine(), "|", os.cpu_count(), "logical cores | ONNX Runtime", ort.__version__)
    tiers = a.tiers.split(","); names = {"front_8", "fcpe", *(n for t in tiers for n in TIERS[t])}; fill(a.layouts, a.work, sorted(names))
    print("one 80 ms block, blocks arriving in real time\n  weights  threads     p50     p95     p99     max   share   late   | " + "  ".join(f"{n:>8}" for n in ("front", "pitch", "content", "latent", "decoder")))
    for t in tiers:
        for threads in map(int, a.threads.split(",")):
            if threads > os.cpu_count(): continue
            o = ort.SessionOptions(); o.intra_op_num_threads = threads; o.inter_op_num_threads = 1; o.add_session_config_entry("session.intra_op.allow_spinning", "0")
            run = [(s, inputs(s)) for s in (ort.InferenceSession(str(a.work / f"{n}.onnx"), o, providers=["CPUExecutionProvider"]) for n in ("front_8", "fcpe", *TIERS[t]))]
            for s, x in run * 3: s.run(None, x)
            whole, parts, due = [], [], time.perf_counter()
            for _ in range(int(a.secs / block)):
                marks = [time.perf_counter()]
                for s, x in run: s.run(None, x); marks.append(time.perf_counter())
                whole.append(1e3 * (marks[-1] - marks[0])); parts.append(1e3 * np.diff(marks))
                due = max(due + block, time.perf_counter()); time.sleep(max(0, due - time.perf_counter()))
            q = np.percentile(whole, (50, 95, 99)); late = sum(w > 1e3 * block for w in whole)
            print(f"  {t:7} {threads:7} " + "".join(f"{v:8.1f}" for v in (*q, max(whole))) + f" {q[0] / (10 * block):6.0f}% {late:4}/{len(whole):<4}| " + "  ".join(f"{v:8.1f}" for v in np.median(parts, 0)), flush=True)


main()
