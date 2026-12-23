"""Time per block of every graph: python bench.py [--block 8 --look 6 --window 100] [--threads 1,2,4]. Real audio, paced back to back."""
import argparse, collections, ctypes, sys
from stream import *
a = argparse.ArgumentParser()
for k, v in dict(block=8, look=6, window=200, fresh=200, text=200, f0_frames=32, blocks=120).items(): a.add_argument(f"--{k}", type=int, default=v)
a.add_argument("--threads", default="1,2,4"); a.add_argument("--serial", action="store_true"); a.add_argument("--gpu", help="CoreML cache folder: run content on the GPU"); a = a.parse_args()
ctypes.CDLL(None).pthread_set_qos_class_self_np(0x21, 0)  # user-interactive, as the engine thread of the app would be
x = np.concatenate([load48(ROOT / f"testdata/sources/{s}.wav") for s in ("Antoni", "Andrea")]); n = 480 * a.block
for th in map(int, a.threads.split(",")):
    m = Models(th); m.cv = content_on_gpu(a.window, a.gpu) if a.gpu else m.cv; st = Stream(m, m.emb[3], 1.1, a.block, a.look, window=a.window, fresh=a.fresh, text=a.text, f0_frames=a.f0_frames, parallel=not a.serial); c0 = time.process_time()
    for i in range(min(a.blocks, len(x) // n)): st.push(x[i * n:(i + 1) * n])
    cpu = 1e3 * (time.process_time() - c0) / (i + 1)
    print(f"{th} thr {'serial' if a.serial else 'pitch on its own thread'}{', content on GPU' if a.gpu else ''}, block {10 * a.block} ms, look {10 * a.look}, window {10 * a.window}/{10 * a.text}: cpu {cpu:.1f} ms/block | min/p50/p99 " + "  ".join(f"{k} {min(v[3:]):.1f}/{np.percentile(v[3:], 50):.1f}/{np.percentile(v[3:], 99):.1f}" for k, v in st.t.items()), flush=True)
