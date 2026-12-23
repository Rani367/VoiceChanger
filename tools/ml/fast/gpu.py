"""The one-graph version on this Mac's GPU:  python gpu.py webgpu|coreml|cpu [--f16] [--tag 8_6] [--n 100]
Paced at the real block rate, because a GPU slows down between calls. Lists what the provider leaves to the CPU and compares the sound with the CPU."""
import argparse, collections, ctypes, json, os, time
import numpy as np, onnxruntime as ort
import build_onnx; from onnxio import OUT, SCRATCH


def session(p, kind, profile=None, units="CPUAndGPU"):
    o = ort.SessionOptions(); o.intra_op_num_threads = 1; o.log_severity_level = 3
    if profile: o.enable_profiling = True; o.profile_file_prefix = profile
    if kind == "webgpu":
        import onnxruntime_ep_webgpu as w
        if not getattr(session, "done", 0): ort.register_execution_provider_library("webgpu", w.get_library_path()); session.done = 1
        d = [d for d in ort.get_ep_devices() if d.ep_name == w.get_ep_name()]; assert d, [d.ep_name for d in ort.get_ep_devices()]; o.add_provider_for_devices(d[:1], {}); return ort.InferenceSession(str(p), o)
    if kind == "coreml":
        c = f"{SCRATCH}/coreml/{p.stem}{units}"; os.makedirs(c, exist_ok=True)
        return ort.InferenceSession(str(p), o, providers=[("CoreMLExecutionProvider", dict(ModelFormat="MLProgram", MLComputeUnits=units, RequireStaticInputShapes="1", ModelCacheDirectory=c)), "CPUExecutionProvider"])
    return ort.InferenceSession(str(p), o, providers=["CPUExecutionProvider"])


def inputs(tag, seed=1):
    size = next(t for t in build_onnx.TABLE if f"{t[0]}_{t[1]}" == tag); B, R, N, A, P, C, D, Q, _ = size; q = dict(np.load(OUT / "quiet.npz")); r = np.random.default_rng(seed); z = lambda *s: r.standard_normal(s).astype(np.float32); st = dict(np.load(OUT / f"start_{tag}.npz"))
    return B, dict(feats=np.repeat(q["feats"], 64 + A + P, 0)[None] + z(1, 64 + A + P, 512) * .1, pitch=r.integers(1, 200, (1, 2 * A + 2 * P)), g=np.load(OUT / "speakers48.npy")[30][None, :, None], noise=z(1, 192, B + R + Q) * .5, source=z(1, 1, 480 * (B + R)) * .05, seen=np.array([90], np.float32), **st)


if __name__ == "__main__":
    a = argparse.ArgumentParser(); a.add_argument("kind"); a.add_argument("--f16", action="store_true"); a.add_argument("--tag", default="8_6"); a.add_argument("--n", type=int, default=100); a.add_argument("--units", default="CPUAndGPU"); a = a.parse_args()
    ctypes.CDLL(None).pthread_set_qos_class_self_np(0x21, 0); B, feed = inputs(a.tag); p = OUT / f"voice_{a.tag}{'_f16' if a.f16 else ''}.onnx"; ref = session(OUT / f"voice_{a.tag}.onnx", "cpu").run(None, feed)
    if a.f16: feed = {k: v.astype(np.float16) if v.dtype == np.float32 else v for k, v in feed.items()}
    t = time.time(); s = session(p, a.kind, str(SCRATCH / "profile"), a.units); print(a.kind, p.name, "load", round(time.time() - t, 1), "s", flush=True); T = []
    for _ in range(a.n): b = time.perf_counter(); y = s.run(None, feed); T.append(1e3 * (time.perf_counter() - b)); time.sleep(max(0, B * .01 - T[-1] / 1e3))
    T = T[5:]; e = np.abs(y[0].astype(np.float32) - ref[0]); print(f"  paced: min {min(T):.1f}  p50 {np.percentile(T, 50):.1f}  p95 {np.percentile(T, 95):.1f} ms   load {os.getloadavg()[0]:.0f}   sound: max error {e.max():.1e}, peak {np.abs(ref[0]).max():.2f}, {10 * np.log10((ref[0] ** 2).sum() / (e ** 2).sum()):.0f} dB")
    ev = json.load(open(s.end_profiling())); c = collections.Counter(); seen = set()
    for e in ev:
        if e.get("cat") == "Node" and e["name"].endswith("_kernel_time") and e["name"] not in seen: seen.add(e["name"]); c[(e["args"]["provider"].replace("ExecutionProvider", ""), e["args"]["op_name"][:24])] += 1
    by = collections.Counter(); [by.update({k[0]: v}) for k, v in c.items()]; print("  nodes by device", dict(by), " on the CPU:", {k[1]: v for k, v in c.most_common() if k[0] == "CPU"} if a.kind != "cpu" else "")
