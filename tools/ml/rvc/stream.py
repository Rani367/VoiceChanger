"""Real-time RVC, block by block, driven only by the ONNX files and dsp.py. This is the reference for the Rust engine.

One frame = 10 ms = 160 samples at 16 kHz = 480 at 48 kHz. All settings are in frames.
Algorithmic latency = (block + look) * 10 ms + 5 ms (feature tail) + 1 ms (decimator).
"""
import argparse, collections, json, pathlib, sys, time
from concurrent.futures import ThreadPoolExecutor
import numpy as np, onnxruntime as ort, soundfile as sf, soxr
sys.path.insert(0, str(pathlib.Path(__file__).parent))
import dsp
ROOT = pathlib.Path(__file__).resolve().parents[3]; MODELS = ROOT / "models/onnx/rvc"
SOURCES, TARGETS = ("Butter", "Antoni", "Andrea", "Blake"), ("p227", "p311", "p276", "p300")
WARM = 24  # exact left context of the flow: 4 couplings * 3 layers * 2 frames
PAD = 10   # silent 20 ms frames after the newest one: the networks take the end of their input for the end of the utterance
TAIL = 80  # the last 20 ms feature needs 400 samples, 80 more than its hop


def session(name, threads):
    o = ort.SessionOptions(); o.intra_op_num_threads = threads; o.inter_op_num_threads = 1
    return ort.InferenceSession(str(MODELS / f"{name}.onnx"), o, providers=["CPUExecutionProvider"])


def content_on_gpu(window, cache):
    """content.onnx through CoreML on the GPU. The first load compiles for more than a minute, later ones read `cache` (a folder)."""
    o = ort.SessionOptions(); o.intra_op_num_threads = 1; o.log_severity_level = 3; o.add_free_dimension_override_by_name("frames", window // 2 + PAD)
    return ort.InferenceSession(str(MODELS / "content.onnx"), o, providers=[("CoreMLExecutionProvider", dict(
        ModelFormat="MLProgram", MLComputeUnits="CPUAndGPU", RequireStaticInputShapes="1", ModelCacheDirectory=str(cache))), "CPUExecutionProvider"])


class Models:
    def __init__(s, threads=2, khz=48):
        s.fr, s.cv, s.rm, s.lat, s.dec = (session(n, threads) for n in ("front", "content", "rmvpe", f"latent{khz}", f"decoder{khz}")); s.emb = np.load(MODELS / f"speakers{khz}.npy")
        s.state = s.dec.get_inputs()[3].shape[1]; s.prior = np.load(MODELS / "front_prior.npy")


class Stream:
    def __init__(s, models, g, ratio, block=8, look=6, fade=1, window=200, fresh=200, text=200, norm=4.0, f0_frames=32, uv="zero", noise=0.5, gate=-60.0, seed=0, parallel=True):
        """g [256] speaker vector and ratio (pitch factor) may be replaced between any two blocks.
        window = frames that ContentVec sees, fresh = how many of its newest output frames replace older ones, text = frames the text encoder sees; gate = input level in dBFS below which the output is faded out; norm = seconds of memory of ContentVec's input normalisation;
        fade = frames of the last block's lookahead audio blended into this one; parallel = pitch on a second thread, same result"""
        assert block % 2 == 0 and window % 2 == 0 and f0_frames % 32 == 0 and fade <= min(look, 2) and window >= fresh >= block and fresh % 2 == 0 and text % 2 == 0 and text >= max(window, block + look + WARM) and f0_frames - 4 >= block and look >= 1
        s.m, s.g, s.ratio, s.B, s.R, s.W, s.U, s.T, s.F, s.uv, s.scale = models, np.asarray(g, np.float32), ratio, block, look, window, fresh, text, f0_frames, uv, np.float32(noise)
        s.rng = np.random.default_rng(seed); s.dec = dsp.Decimator()
        s.audio = np.zeros(160 * max(block + look + 1, f0_frames - 1) + 512 + TAIL, np.float32)  # 16 kHz history, newest last
        s.feats = None                                                         # ContentVec's convolution output, one per 20 ms, W/2 rows
        s.phone = None                                                         # content features, one per 20 ms, T/2 rows
        s.count, s.decay = 3200.0, float(np.exp(-0.01 * block / norm)); s.acc = models.prior * np.float32(s.count)  # as if after 1 s of average speech
        s.f0 = np.zeros(text, np.float32)                                      # Hz of the last T frames, 0 = unvoiced
        s.znoise = np.zeros((192, WARM + block + look), np.float32)            # one latent noise column per absolute frame
        s.wnoise = np.zeros((block + look) * 480, np.float32)                  # one excitation noise value per absolute output sample
        s.phase = 0.0                                                          # excitation phase (cycles) at the first decoded frame
        s.state = np.zeros((1, models.state), np.float32); s.tail = np.zeros(fade * 480, np.float32); s.up, s.down = dsp.fades(fade * 480)
        s.gate = dsp.Gate(gate); s.pool = ThreadPoolExecutor(1) if parallel else None; s.t = collections.defaultdict(list); s.f0_log = []; s.latency_ms = 10 * (block + look) + TAIL / 16 + 1

    def push(s, x48):
        """block*480 samples in at 48 kHz, the same number out"""
        t0 = time.perf_counter(); B, R, W, U, T, F = s.B, s.R, s.W, s.U, s.T, s.F
        s.audio = np.concatenate([s.audio[160 * B:], s.dec.push(x48)]); a = s.audio
        def pitch():
            t = time.perf_counter(); mel = dsp.log_mel(y); f = dsp.decode_f0(s.m.rm.run(None, {"mel": mel[None]})[0][0]); return f, time.perf_counter() - t
        # 1. pitch: F frames, the last one centred on the end of the frame grid. Zeros stand in for audio that does not exist yet.
        y = a[len(a) - TAIL - 160 * (F - 1) - 512:]; y = np.concatenate([y, np.zeros(512 - TAIL, np.float32)])
        job = s.pool.submit(pitch) if s.pool else pitch(); t2 = time.perf_counter()
        #    (steps 1 and 2 do not depend on each other)
        # 2. content, one vector per 20 ms, repeated to 10 ms
        new, s.acc = s.m.fr.run(None, {"audio": a[None, len(a) - TAIL - 160 * B:], "acc": s.acc * np.float32(s.decay), "count": np.array(s.count * s.decay, np.float32)})
        s.count = s.count * s.decay + 32 * B
        if s.feats is None: s.feats = np.repeat(new[:, -1:], W // 2, 1)  # the past before the start is silence
        s.feats = np.concatenate([s.feats[:, B // 2:], new[:, :-2]], 1)
        c = s.m.cv.run(None, {"feats": np.concatenate([s.feats] + ([new[:, -2:-1]] + [new[:, -1:]] * (PAD - 1))[:PAD], 1)})[0]
        #    Only the newest U frames are taken over. Older ones keep the value they got when they were inside the window, away from its left edge.
        if s.phone is None: s.phone = np.repeat(c[:, W // 4:W // 4 + 1], T // 2, 1)
        s.phone = np.concatenate([s.phone[:, B // 2:T // 2 - (U - B) // 2], c[:, (W - U) // 2:W // 2]], 1)
        phone = np.repeat(np.concatenate([s.phone, c[:, W // 2:]], 1), 2, axis=1); tc = time.perf_counter()
        f, tp = job.result() if s.pool else job
        s.f0 = np.concatenate([s.f0[B:], np.zeros(B, np.float32)]); s.f0[-(F - 4):] = f[3:-1]  # the edge frames are poor
        hz = s.f0 * np.float32(s.ratio); hz = dsp.fill_unvoiced(hz) if s.uv == "interp" else hz; t3 = time.perf_counter()
        # 3. latent for the newest B+R frames; the silent frames stay in until here (pitch 1 = unvoiced, no noise) and are then dropped.
        #    Noise belongs to absolute frames, so a frame keeps its noise when it is computed again.
        s.znoise = np.concatenate([s.znoise[:, B:], s.rng.standard_normal((192, B), np.float32)], 1); g = s.g.reshape(1, 256, 1)
        z = s.m.lat.run(None, {"phone": phone, "pitch": np.pad(dsp.coarse(hz), (0, 2 * PAD), constant_values=1)[None], "g": g,
                               "noise": np.pad(s.znoise * s.scale, ((0, 0), (0, 2 * PAD)))[None], "flow_head": np.array(T - s.znoise.shape[1])})[0][:, :B + R]; t4 = time.perf_counter()
        # 4. decoder: continue from the state, keep B frames, remember the state and the phase at the first lookahead frame
        s.wnoise = np.concatenate([s.wnoise[480 * B:], s.rng.standard_normal(480 * B, np.float32)])
        src, ph = dsp.excitation(hz[-(B + R):], 480, 48000, s.phase, s.wnoise); s.phase = ph[B]
        y, s.state = s.m.dec.run(None, {"z": z, "source": src[None], "g": g, "ctx": s.state, "advance": np.array(B)}); y = y[0]
        # 5. the last block already guessed our first samples from its lookahead: blend that guess out, at no extra delay
        n = len(s.tail); y[:n] = y[:n] * s.up + s.tail * s.down; s.tail = y[480 * B:480 * B + n].copy()
        # 6. silence in, silence out
        e = a[len(a) - TAIL - 160 * (B + R + 1):len(a) - TAIL - 160 * (R - 1)].reshape(-1, 160); out = s.gate((e ** 2).mean(1), y[:480 * B]); t5 = time.perf_counter()
        for k, v in zip(("pitch", "content", "latent", "decoder", "total"), (tp, tc - t2, t4 - t3, t5 - t4, t5 - t0)): s.t[k].append(1e3 * v)
        return out


def load48(p):
    x, sr = sf.read(p, dtype="float32", always_2d=True)
    return soxr.resample(x.mean(1), sr, 48000).astype(np.float32)


def run(st, x):
    """feed a file, flush with silence, and cut the algorithmic delay so that output and input line up"""
    n, d = 480 * st.B, round((st.latency_ms - 10 * st.B) * 48); pad = -(len(x) + d) % n
    x = np.concatenate([x, np.zeros(d + pad, np.float32)])
    return np.concatenate([st.push(x[i:i + n]) for i in range(0, len(x), n)])[d:len(x) - pad]


def main():
    a = argparse.ArgumentParser(); a.add_argument("out")
    for k, v in dict(block=8, look=6, fade=1, window=200, fresh=200, text=200, f0_frames=32, threads=2).items(): a.add_argument(f"--{k}", type=int, default=v)
    a.add_argument("--uv", default="zero"); a.add_argument("--noise", type=float, default=0.5); a.add_argument("--norm", type=float, default=4.0); a.add_argument("--gate", type=float, default=-60.0)
    a.add_argument("--sources", default=",".join(SOURCES)); a.add_argument("--targets", default=",".join(TARGETS)); a = a.parse_args()
    m = Models(a.threads); out = pathlib.Path(a.out); out.mkdir(parents=True, exist_ok=True)
    V = {v["speaker"]: v for v in json.loads((MODELS / "speakers.json").read_text())["voices"]}; med = json.loads((MODELS / "source_f0.json").read_text()); T = collections.defaultdict(list)
    for s in a.sources.split(","):
        x = load48(ROOT / f"testdata/sources/{s}.wav")
        for t in a.targets.split(","):
            st = Stream(m, m.emb[V[t]["id"]], V[t]["median_f0"] / med[s], a.block, a.look, a.fade, a.window, a.fresh, a.text, a.norm, a.f0_frames, a.uv, a.noise, a.gate)
            sf.write(out / f"{s}__{t}.wav", run(st, x), 48000, subtype="PCM_16")
            for k, v in st.t.items(): T[k] += v[3:]
    print(f"{out.name}: latency {st.latency_ms:.0f} ms, block {10 * a.block} ms, {a.threads} threads; ms per block p50/p99:", " ".join(f"{k} {np.percentile(v, 50):.1f}/{np.percentile(v, 99):.1f}" for k, v in T.items()))


if __name__ == "__main__": main()
