"""Time every graph of one engine while blocks arrive in real time (sleep until each block is due), as a live app would run it.
usage: pace.py ENGINE THREADS [--secs 40] [--cache DIR (rvc: ContentVec on the GPU)] [--e-cores] [key=value ...]
The machine is shared, so a block counts as calm only while other processes use fewer than --calm cores; the run waits for quiet moments and goes on until --secs of calm blocks
are collected or --wall seconds have passed. Prints p5/p50/p95/p99/max in ms per graph and for the whole step, the share of the block period and missed deadlines, for calm blocks and for all."""
import argparse, collections, ctypes, json, sys, time
import numpy as np
import fair
A = argparse.ArgumentParser(); A.add_argument("engine"); A.add_argument("threads", type=int); A.add_argument("--secs", type=float, default=40); A.add_argument("--cache"); A.add_argument("--noqos", action="store_true"); A.add_argument("--b2b", action="store_true", help="no sleep between blocks"); A.add_argument("--calm", type=float, default=2.0, help="cores that others may use"); A.add_argument("--rt", action="store_true", help="real-time thread policy, as an audio app may use for its inference threads"); A.add_argument("--nowait", action="store_true", help="do not wait for quiet moments"); A.add_argument("--wall", type=float, default=150); A.add_argument("--json"); A.add_argument("kv", nargs="*"); a = A.parse_args()
kv = {k: int(v) for k, v in (q.split("=") for q in a.kv)}; sys.path.insert(0, str(fair.ML / a.engine)); src = lambda s: fair.ROOT / f"testdata/sources/{s}.wav"
if not a.noqos: ctypes.CDLL(None).pthread_set_qos_class_self_np(0x21, 0)   # user-interactive, inherited by the threads created below
import onnxruntime as ort
T = collections.defaultdict(list); Real = ort.InferenceSession
class Timed:                                                                 # every session made by the engine's own code is wrapped
    def __init__(s, path, *x, **k): s.q = Real(path, *x, **k); s.n = str(path).split("/")[-1].removesuffix(".onnx")
    def __getattr__(s, k): return getattr(s.q, k)
    def run(s, o, feed): t = time.perf_counter(); r = s.q.run(o, feed); T[s.n].append(1e3 * (time.perf_counter() - t)); return r
ort.InferenceSession = Timed
class Load(ctypes.Structure): _fields_ = [("t", ctypes.c_uint32 * 4)]        # user, system, idle, nice ticks since boot, all cores
libc = ctypes.CDLL(None)
def ticks(): l, n = Load(), ctypes.c_uint32(4); libc.host_statistics(libc.mach_host_self(), 3, ctypes.byref(l), ctypes.byref(n)); return np.array(l.t[:], np.int64)
names = ("Antoni", "Andrea", "Darius", "Butter", "Blake")
if a.engine == "rvc":
    import stream as st; m = st.Models(a.threads); B = kv.get("block", 8); m.cv = st.content_on_gpu(200, a.cache) if a.cache else m.cv; e = st.Stream(m, m.emb[3], 1.1, B, kv.get("look", 6)); x = np.concatenate([st.load48(src(s)) for s in names]); n, per = 480 * B, 10 * B
elif a.engine == "meanvc2":
    import stream as st; from dsp import load16; C = kv.get("chunk", 4); m = st.Models(C, a.threads); e = st.Stream(m, st.Voice(m, np.load(st.ONNX / f"voices_vctk_{10 * C}.npz")["spk"][0])); x = np.concatenate([load16(src(s)) for s in names]); n, per = 160 * C, 10 * C
else:
    import engine, stream as st; g = engine.Engine("mf", "ort", a.threads); B = kv.get("block", 8); e = st.Stream(g, engine.load_voice(g, "p276"), **{**st.LIVE, **kv}); x = np.concatenate([engine.read(src(s), 16000) for s in names]); n, per = 640 * B, 40 * B
N, W = int(1000 * a.secs / per), max(3, 1000 // per); x = np.resize(x, (len(x) // n) * n); X = x.reshape(-1, n); rows = []; start = time.perf_counter()
def load(p, q): return max(0.0, (q[1][0] + q[1][1] + q[1][3] - p[1][0] - p[1][1] - p[1][3]) / 100 / (q[0] - p[0]) - (q[2] - p[2]) / (q[0] - p[0]))   # cores used by everybody else between two marks
def realtime(ms):
    """THREAD_TIME_CONSTRAINT_POLICY for the calling thread: runs every ms, needs up to 50 ms (the most the system accepts), done within ms"""
    class TB(ctypes.Structure): _fields_ = [("n", ctypes.c_uint32), ("d", ctypes.c_uint32)]
    b = TB(); libc.mach_timebase_info(ctypes.byref(b)); u = lambda v: int(v * 1e6 * b.d / b.n); p = (ctypes.c_uint32 * 4)(u(ms), u(min(50, 0.9 * ms)), u(ms), 1)
    return libc.thread_policy_set(libc.mach_thread_self(), 2, p, 4)
if a.rt: print("real-time policy, 0 = granted:", realtime(per), e.pool.submit(realtime, per).result() if a.engine == "rvc" else "")
mark = lambda: (time.perf_counter(), ticks(), time.process_time()); i = warm = 0; due = time.perf_counter(); own0 = mark(); hist = [mark()]
while time.perf_counter() - start < a.wall and sum(r[1] < a.calm for r in rows) < N:
    if warm == 0:                                                            # wait for a quiet second, then run a few blocks that do not count
        while time.perf_counter() - start < a.wall and not a.nowait:
            p = mark(); time.sleep(2)
            if load(p, mark()) < a.calm: break
        warm = W; due = time.perf_counter(); hist = [mark()]
    if (w := due - time.perf_counter()) > 0 and not a.b2b: time.sleep(w)
    T.clear(); c0 = time.process_time(); t = time.perf_counter(); e.push(X[i % len(X)]); z = time.perf_counter(); cpu = 1e3 * (time.process_time() - c0); i += 1; hist = (hist + [mark()])[-max(2, 2 + 2000 // per):]; o = load(hist[0], hist[-1])
    late = 1e3 * (z - due) - per; due += per / 1e3
    if a.b2b or z - due > 1: due = max(due, time.perf_counter()) if not a.b2b else time.perf_counter()
    if warm > 1: warm -= 1; continue
    rows.append((1e3 * (z - t), o, late > 0, {k: sum(v) for k, v in T.items()}, cpu)); recent = rows[-(1000 // per):]
    if len(recent) == 1000 // per and np.mean([r[1] for r in recent]) > a.calm * 1.5: warm = 0
fin = mark(); own = (fin[2] - own0[2]) / (fin[0] - own0[0])
row = lambda v: dict(zip(("p5", "p50", "p95", "p99", "max"), [round(float(q), 1) for q in (*np.percentile(v, (5, 50, 95, 99)), max(v))])) if len(v) else {}
def table(rs):
    t = [r[0] for r in rs]; return dict(blocks=len(rs), others=round(float(np.mean([r[1] for r in rs])), 1) if rs else None, missed=sum(r[2] for r in rs), share=round(100 * float(np.median(t)) / per) if rs else None, share99=round(100 * float(np.percentile(t, 99)) / per) if rs else None,
                                        step=row(t), cpu50=round(float(np.median([r[4] for r in rs])), 1) if rs else None, graphs={k: row([r[3].get(k, 0) for r in rs]) for k in (rs[0][3] if rs else {})})
calm = [r for r in rows if r[1] < a.calm]; R = dict(engine=a.engine, kv=kv, gpu=bool(a.cache), b2b=a.b2b, threads=a.threads, period=per, calm=table(calm), all=table(rows), rows=[(round(r[0], 2), round(r[1], 2), r[2], {k: round(v, 2) for k, v in r[3].items()}, round(r[4], 2)) for r in rows])
f = lambda d: "/".join(map(str, d.values()))
for k in ("calm", "all"):
    q = R[k]
    if q["blocks"]: print(f"{a.engine} {' '.join(a.kv)}{' GPU' if a.cache else ''}{' b2b' if a.b2b else ''} {a.threads}thr per {per} | {k:4} n {q['blocks']:4} others {q['others']:3} | step {f(q['step'])} = {q['share']}/{q['share99']}% missed {q['missed']} cpu {q['cpu50']} | " + " ".join(f"{g} {f(v)}" for g, v in q["graphs"].items()), flush=True)
if a.json: open(a.json, "a").write(json.dumps(R) + "\n")
