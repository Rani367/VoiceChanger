"""Whole steps at the real block rate, as the app would run them: python pace.py [--secs 20] sme:8_6 cpu:8_6 q8:8_6 gpu:8_6 approved:8_6 ...
Prints ms per step (p50 / p95 / p99 / max), missed deadlines, processor time per block, and the load by other programs. Runs are interleaved in rounds, so
that all of them meet the same conditions."""
import argparse, collections, ctypes, os, sys, time
from convert import *
from parts import Onnx, OneGraph
a = argparse.ArgumentParser(); a.add_argument("specs", nargs="+"); a.add_argument("--secs", type=float, default=20); a.add_argument("--rounds", type=int, default=4); a.add_argument("--threads", type=int, default=1); a = a.parse_args()
ctypes.CDLL(None).pthread_set_qos_class_self_np(0x21, 0); x = np.concatenate([load48(ROOT / f"testdata/sources/{s}.wav") for s in ("Antoni", "Andrea", "english_with_german_accent")]); E, R = {}, collections.defaultdict(list); N = {4: 6, 8: 8, 12: 12}
for spec in a.specs:
    kind, tag = spec.split(":"); B, L = map(int, tag.split("_")); size = dict(B=B, R=L, N=N[B], C=78 if B == 12 else 80)
    if kind == "approved": m = stream.Models(1); e = stream.Stream(m, EMB[3], 1.1, B, L)  # pitch beside content, as in its document
    else: e = Fast(OneGraph("coreml", **size) if kind == "gpu" else Onnx(kind == "sme", a.threads, kind == "q8", **size), EMB[3], 1.1)
    for i in range(6): e.push(x[i * 480 * B:(i + 1) * 480 * B])  # warm up
    E[spec] = [e, B, 6, 0.0, 0]
load = []
for _ in range(a.rounds):
    for spec, s in E.items():
        e, B, _, _, _ = s; n = 480 * B; due = time.perf_counter(); c0 = time.process_time()
        for _ in range(int(a.secs / a.rounds / (B * .01))):
            i = s[2] % (len(x) // n); s[2] += 1; b = time.perf_counter(); e.push(x[i * n:(i + 1) * n]); d = 1e3 * (time.perf_counter() - b); R[spec].append(d); due = max(due + B * .01, time.perf_counter()); time.sleep(max(0, due - time.perf_counter()))
        s[3] += time.process_time() - c0; load.append(os.getloadavg()[0])
print(f"load average {min(load):.0f} to {max(load):.0f}, {a.threads} thread(s) per session")
for spec, t in R.items(): B = E[spec][1]; p = np.percentile(t, (50, 95, 99)); print(f"{spec:14} block {10 * B:3} ms   {p[0]:5.1f} / {p[1]:5.1f} / {p[2]:5.1f} / {max(t):5.1f} ms   {100 * p[0] / (10 * B):3.0f} % of the block   missed {sum(q > 10 * B for q in t)} of {len(t)}   cpu {1e3 * E[spec][3] / len(t):.0f} ms per block")
