"""Cost of every graph on one processor core: GFLOP, processor cycles (best of n, from the kernel's counters) and best ms.  python timing.py [tag ...] [--approved]

Cycles are what this busy machine can still measure: other programs change the time, hardly the cycles. The NEON column runs without Apple's matrix unit, at
32 operations per cycle and core, exactly the peak of AVX2 with FMA. So it is the nearest thing to a PC core here. Check: the v3 engine of w-okada needs 1146
million NEON cycles per 80 ms on this Mac, and its author measured 43.4 ms on four 5.5 GHz AVX2 cores = 955 million."""
import ctypes, json, os, sys, time
import numpy as np
import build_onnx, engine, flops
from onnxio import OUT
lib = ctypes.CDLL(None); lib.pthread_set_qos_class_self_np(0x21, 0)  # user-interactive, like the engine thread of the app


class Usage(ctypes.Structure): _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [(f"f{i}", ctypes.c_uint64) for i in range(35)]


def cycles(): u = Usage(); assert lib.proc_pid_rusage(os.getpid(), 4, ctypes.byref(u)) == 0; return u.f30


def cost(path, feed, n=40, sme=True):
    """million cycles and ms, best of n"""
    s = flops.session(path, 1, sme=sme); c, t = [], []
    for _ in range(n): a, b = cycles(), time.perf_counter(); s.run(None, feed); t.append(1e3 * (time.perf_counter() - b)); c.append((cycles() - a) / 1e6)
    return min(c), min(t)


def inputs(tag):
    size = next(t for t in build_onnx.TABLE if f"{t[0]}_{t[1]}" == tag); B = size[0]; q = dict(np.load(OUT / "quiet.npz")); dctx = json.load(open(OUT / "sizes.json"))["dctx"]; r = np.random.default_rng(0)
    cs = build_onnx.cases(*size, dctx, np.load(OUT / "speakers48.npy"), q, 1); f = {"fcpe": dict(mel=r.standard_normal((1, 32, 128)).astype(np.float32) - 5), f"front_{B}": dict(audio=r.standard_normal((1, 160 * B + 80)).astype(np.float32) * .05, acc=np.load(OUT / "front_prior.npy") * np.float32(3000), count=np.array(3000, np.float32))}
    for n, g in (("content", f"content_{tag}"), ("content", f"content_{tag}_q8"), ("latent", f"latent_{tag}"), ("latent", f"latent_{tag}_q8"), ("decoder", f"decoder_{tag}"), ("decoder", f"decoder_{tag}_sme")): f[g] = dict(zip(build_onnx.NAMES[n][0], cs[n]))
    return {n: (OUT / f"{n}.onnx", x) for n, x in f.items()}


if __name__ == "__main__":
    sets = [("approved 8_6", 80, flops.feeds())] if "--approved" in sys.argv else []; sets += [(t, 10 * int(t.split("_")[0]), inputs(t)) for t in sys.argv[1:] if t[0] != "-"]
    for name, block, graphs in sets:
        print(f"{name}   load {os.getloadavg()[0]:.0f}"); r = {}
        for n, (p, f) in graphs.items():
            g = flops.count(p, f, runs=1)[0]; sm, ne = cost(p, f), cost(p, f, n=25, sme=False); r[n] = (g, *sm, *ne); print(f"  {n:18} {g:6.2f} GFLOP   SME {sm[0]:6.0f} Mcycles {sm[1]:6.1f} ms   NEON {ne[0]:6.0f} Mcycles {ne[1]:6.1f} ms", flush=True)
        base = [n for n in r if not n.endswith(("_sme", "_q8"))]; swap = lambda x: [n + x if n + x in r else n for n in base]
        for what, names, c in (("SME, serial", swap("_sme"), 1), ("no matrix unit, f32", base, 3), ("no matrix unit, 8-bit content and latent", swap("_q8"), 3)):
            q = np.sum([r[n] for n in names], 0); print(f"  step of {block} ms, {what}: {q[0]:.1f} GFLOP, {q[c]:.0f} Mcycles ({q[c] / block:.1f} billion per second of audio), {q[c + 1]:.0f} ms at best", flush=True)
