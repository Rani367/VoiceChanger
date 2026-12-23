"""The exported files as engine parts: the reference that the Rust port should match."""
import json
import numpy as np
from engine import SIZES, Quiet
from flops import session
from onnxio import OUT


class Onnx(Quiet):
    """sme=True picks the decoder for Apple M4 and newer, False the one for every other processor; q8: content and latent in 8 bits"""
    def __init__(s, sme=True, threads=1, q8=False, **size):
        s.size = {**SIZES, **size}; info = json.loads((OUT / "sizes.json").read_text()); tag = f"{s.size['B']}_{s.size['R']}"; assert s.size in info["sizes"], "no graphs of this size: see build_onnx.TABLE"
        s.q = dict(np.load(OUT / "quiet.npz")); s.prior = np.load(OUT / "front_prior.npy"); s.dec_ctx = info["dctx"]
        S = lambda n: session(OUT / f"{n}.onnx", threads, sme=sme); s.s = dict(front=S(f"front_{s.size['B']}"), content=S(f"content_{tag}" + "_q8" * q8), latent=S(f"latent_{tag}" + "_q8" * q8), decoder=S(f"decoder_{tag}" + ("_sme" if sme else "")), pitch=S("fcpe"))

    def go(s, n, *a): e = s.s[n]; return e.run(None, {i.name: x for i, x in zip(e.get_inputs(), a)})
    def front(s, *a): return s.go("front", *a)
    def content(s, *a): return s.go("content", *a)
    def latent(s, *a): return s.go("latent", *a)
    def decoder(s, *a): return s.go("decoder", *a)
    def fcpe(s, m): return s.go("pitch", m[None])[0][0]


class OneGraph(Onnx):
    """front and pitch on the CPU, the rest as one graph on the GPU (`kind` as in gpu.py; half: the f16 file)"""
    def __init__(s, kind="coreml", half=True, threads=1, **size):
        import gpu
        s.size = {**SIZES, **size}; info = json.loads((OUT / "sizes.json").read_text()); s.tag = f"{s.size['B']}_{s.size['R']}"; s.dec_ctx = info["dctx"]; s.q = dict(np.load(OUT / "quiet.npz")); s.prior = np.load(OUT / "front_prior.npy"); s.type = np.float16 if half else np.float32
        s.s = dict(front=session(OUT / f"front_{s.size['B']}.onnx", threads), pitch=session(OUT / "fcpe.onnx", threads), voice=gpu.session(OUT / f"voice_{s.tag}{'_f16' if half else ''}.onnx", kind))

    def states(s): return [a.astype(s.type) for a in np.load(OUT / f"start_{s.tag}.npz").values()]
    def voice(s, *a): y, *st = s.go("voice", *(x if x.dtype == np.int64 else x.astype(s.type) for x in a)); return [y.astype(np.float32), *st]
