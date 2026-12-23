"""Golden vectors for the Rust port of the fast engine -> models/onnx/rvc-fast/golden/*.npz (uncompressed). Every key is an input or output of one step.
What is not here did not change: decimator, coarse pitch, excitation, gate are in testdata/golden/rvc. Compare with a tolerance of about 1e-3."""
import numpy as np
import build_onnx, fcpe
from engine import *
from golden import Replay
from onnxio import OUT
from parts import Onnx, OneGraph
G = OUT / "golden"; G.mkdir(exist_ok=True); SIZE = (8, 6)


def save(name, **kv):
    if name is None: return
    np.savez(G / f"{name}.npz", **{k: np.array(v) for k, v in kv.items()}); print(f"{name:14} {(G / (name + '.npz')).stat().st_size / 1e6:6.2f} MB ", {k: np.shape(v) for k, v in kv.items()})


def stream(name, parts, x, emb, prime=None, blocks=None, switch=None, seed=11, **kv):
    """the whole engine on `x` with recorded noise; voice g0 -> g1 and pitch factor 1.5 -> 0.8 at block `switch`"""
    B = parts.size["B"]; n = 480 * B; blocks = blocks or len(x) // n; pre = 0 if prime is None else len(prime) // n + 56 // B; r = np.random.default_rng(seed); z, w = r.standard_normal((192, (blocks + pre) * B), np.float32), r.standard_normal((blocks + pre) * n, np.float32)
    st = Fast(parts, emb[80], 1.5, **kv); st.rng = Replay(z, w); out, f0, still = [], [], []
    if prime is not None: st.prime(prime)
    for k in range(blocks):
        if k == switch: st.g, st.ratio = emb[50], 0.8
        out.append(st.push(x[k * n:(k + 1) * n])); f0.append(st.f0.copy()); still.append(st.hold > 0 and st.still >= st.hold)
    extra = {} if prime is None else dict(prime=prime)
    save(name, sizes=np.array(list(parts.size.values())), input=x[:blocks * n], znoise=z, wnoise=w, g0=emb[80], g1=emb[50], ratio=np.array([1.5, 0.8]), switch_block=np.array(-1 if switch is None else switch), hold=np.array(st.hold), gate_db=np.array(-60.0), f0=np.stack(f0), standing_still=np.array(still), output=np.stack(out), **extra); return np.stack(out)


def main():
    P = Onnx(True, B=8, R=6); emb = np.load(OUT / "speakers48.npy"); q = dict(np.load(OUT / "quiet.npz")); x = load48(ROOT / "testdata/sources/Antoni.wav")
    a = dsp.Decimator().push(x[:96000])[8000:8000 + 160 * 31 + 1024]; level = 0.05; m = fcpe.log_mel(a, level * 10 ** (-24 / 20)); s = P.fcpe(m)
    save("fcpe", audio=a, hann=fcpe.HANN, filters=fcpe.MEL, pink=fcpe.PINK, level=np.array(level), floor_db=np.array(-24.0), log_mel=m, salience=s, threshold=np.array(0.05), cents=fcpe.CENTS, f0=fcpe.decode(s, 0.05))
    size = next(t for t in build_onnx.TABLE if t[:2] == SIZE); c = build_onnx.cases(*size, P.dec_ctx, emb, q, 1)
    for n, f in (("content", P.content), ("latent", P.latent), ("decoder", P.decoder)): i, o = build_onnx.NAMES[n]; save(n, **dict(zip(i, c[n])), **dict(zip(o, f(*c[n]))))
    pause = np.concatenate([x[:48000], np.zeros(48000, np.float32), x[48000:96000]]) + np.random.default_rng(2).standard_normal(144000, np.float32) * 1e-4  # speech, one silent second, speech
    y = stream("stream_8_6", P, pause, emb, switch=26); stream("stream_primed_8_6", P, x[96000:144000], emb, prime=x[-96000:]); stream("stream_4_3", Onnx(True, B=4, R=3, N=6), x[:72000], emb, switch=20)
    for name, other in (("the decoder for other processors", Onnx(False, B=8, R=6)), ("the f16 graph on this GPU", OneGraph("coreml", True, B=8, R=6)), ("8-bit content and latent", Onnx(True, q8=True, B=8, R=6))):  # what the tolerance is worth
        e = stream(None, other, pause, emb, switch=26) - y; print(f"   {name}: largest difference {np.abs(e).max():.1e}, {10 * np.log10((y ** 2).sum() / (e ** 2).sum()):.0f} dB below the voice")


if __name__ == "__main__": main()
