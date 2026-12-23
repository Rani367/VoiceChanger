"""Time one live block through the five graphs on ONNX Runtime CPU, and optionally a 10 s file.
usage: bench.py [--threads 1 2 4] [--blocks 8 4] [--runs 60] [--file ort|mps]"""
import argparse, os, time
import numpy as np
from engine import *
from stream import LIVE, Stream


def main():
    a = argparse.ArgumentParser(); a.add_argument("--threads", type=int, nargs="*", default=[1, 2, 4]); a.add_argument("--blocks", type=int, nargs="*", default=[8, 4])
    a.add_argument("--runs", type=int, default=60); a.add_argument("--prompt", type=float, default=10.0); a.add_argument("--file"); a.add_argument("--mode", default="mf"); a = a.parse_args()
    w = read(ROOT / "testdata/sources/Andrea.wav", 16000); print("load average before", [round(x, 1) for x in os.getloadavg()])
    q = lambda x: f"{np.percentile(x, 50):6.1f} {np.percentile(x, 99):6.1f} {x.min():6.1f}"
    for th in a.threads if not a.file else ():
        e = Engine(threads=th); v = load_voice(e, "p276", a.prompt); t = []
        for _ in range(5): t0 = time.perf_counter(); e.prefix(v, 2); t.append(1000 * (time.perf_counter() - t0))
        print(f"{th} threads: new voice {a.prompt:.0f} s, prefix p50 {np.median(t):.0f} ms")
        for b in a.blocks:
            s = Stream(e, v, **{**LIVE, "block": b}); k = b * TOK16; x = np.tile(w, 1 + (a.runs + 4) * k // len(w))
            for i in range(a.runs + 4): s.push(x[i * k:(i + 1) * k])
            m = 1000 * np.array(s.times[4:])
            print(f"  block {b * 40} ms, p50 p99 best: total {q(m.sum(1))} | tokenizer {q(m[:, 0])} | encoder {q(m[:, 1])} | flow x2 {q(m[:, 2])} | vocoder {q(m[:, 3])}", flush=True)
    if a.file:
        for th in a.threads:
            e = Engine(a.mode, a.file, th); v = load_voice(e, "p276"); steps = 2 if a.mode == "mf" else 10; t = []
            for _ in range(6): t0 = time.perf_counter(); y = np.concatenate(list(e.convert(w, v, steps))); t.append(time.perf_counter() - t0)
            print(f"file {len(w) / 16000:.0f} s, {a.mode} {steps} steps, {a.file}, {th} threads: first {t[0]:.2f} s, then p50 {np.median(t[1:]):.2f} s best {min(t):.2f} s", flush=True)
            if a.file == "mps": break
    print("load average after", [round(x, 1) for x in os.getloadavg()])


if __name__ == "__main__": main()
