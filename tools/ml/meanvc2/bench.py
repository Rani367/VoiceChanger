"""Time each block of the streaming engine. usage: python bench.py [--chunk 4] [--steps 2] [--threads 1 2 4] [--history 32] [--spin] [--paced]
--paced sleeps until each block is due, as a live app does; without it blocks run back to back (warmer caches, faster)."""
import argparse, time
import numpy as np
from stream import ROOT, Models, Stream, Voice
from dsp import load16
import stream

p = argparse.ArgumentParser(); p.add_argument("--chunk", type=int, default=4); p.add_argument("--steps", type=int, default=2); p.add_argument("--threads", type=int, nargs="+", default=[1, 2, 4])
p.add_argument("--history", type=int, default=32); p.add_argument("--spin", action="store_true"); p.add_argument("--paced", action="store_true"); p.add_argument("--blocks", type=int, default=250); a = p.parse_args()
if a.spin: base = stream.session; stream.session = lambda name, threads=1: base(name, threads, True)
x = np.concatenate([load16(ROOT / f"testdata/sources/{s}.wav") for s in ("Butter", "Antoni", "Blake")]); n = a.chunk * 160
x = np.resize(x, (a.blocks + 12) * n); spk = np.random.default_rng(0).standard_normal(256) * 0.25
print(f"chunk {a.chunk * 10} ms, {a.steps} DiT steps, history {a.history}, {a.blocks} blocks, {'paced' if a.paced else 'back to back'}, spin {a.spin}\nthreads   total p50   p99    max  |  content   dit   vocoder (p50 ms)")
for t in a.threads:
    m = Models(a.chunk, t); s = Stream(m, Voice(m, spk), steps=a.steps, history=a.history); due = time.perf_counter()
    for i in range(0, len(x) - n, n):
        s.push(x[i:i + n]); due += n / 16000
        if a.paced and (w := due - time.perf_counter()) > 0: time.sleep(w)
    q = np.array(s.times)[8:] * 1e3; u = q.sum(1)
    print(f"{t:7}   {np.median(u):9.1f} {np.percentile(u, 99):5.1f} {u.max():6.1f}  |  {np.median(q[:, 0]):7.1f} {np.median(q[:, 1]):5.1f} {np.median(q[:, 2]):9.1f}", flush=True)
