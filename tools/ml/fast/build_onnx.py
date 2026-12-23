"""Write models/onnx/rvc-fast: every graph for every block size, all sharing one weights file.   python build_onnx.py [--only 8_6]

ONNX files here hold structure and small tables. Tensors of 1 KB or more live once in weights.bin, those of voice_* in weights_gpu.bin, of *_f16 in
weights_f16.bin and of *_q8 in weights_q8.bin (ONNX external data, found by content), so each kind can be shipped or left out."""
import hashlib, json, os, shutil, sys, tempfile
import numpy as np, onnx, torch
from onnx.external_data_helper import set_external_data
import decoder, engine, fcpe, gpu_nets, nets, rvcnet, fastnet
from onnxio import OUT as FINAL, export, ort, parity
OUT = FINAL / "new"  # built here and moved at the end, so that a running engine keeps the files it has open
#        B  R   N   A   P  C   D    Q  F
TABLE = [(4, 3, 6, 24, 6, 80, 180, 8, 32), (4, 6, 6, 24, 6, 80, 180, 8, 32), (8, 6, 8, 24, 6, 80, 180, 8, 32), (12, 6, 12, 24, 6, 78, 180, 8, 32)]


class Weights:
    """one file of tensors, each stored once"""
    def __init__(s, path): s.path, s.at, s.f = path, {}, open(path, "wb")

    def pack(s, p, dest):
        m = onnx.load(p)
        for t in m.graph.initializer:
            raw = t.raw_data if t.HasField("raw_data") else onnx.numpy_helper.to_array(t).tobytes()
            if len(raw) < 1024: continue
            h = hashlib.sha256(raw).digest()
            if h not in s.at: s.f.write(b"\0" * (-s.f.tell() % 4096)); s.at[h] = s.f.tell(); s.f.write(raw)
            t.raw_data = raw; set_external_data(t, s.path.name, s.at[h], len(raw)); t.ClearField("raw_data"); t.data_location = onnx.TensorProto.EXTERNAL
        s.f.flush(); onnx.save(m, dest)


def cases(B, R, N, A, P, C, D, Q, F, dctx, emb, q, seed):
    """plausible inputs for every graph: speech-like features come from the quiet state plus noise"""
    r = np.random.default_rng(seed); z = lambda *s: r.standard_normal(s).astype(np.float32); S = B // 2; L = B + R; g = emb[1 + seed * 7 % 108][None, :, None]
    kv = lambda n: np.repeat(q["kv"], n, 2) + z(12, 2, n, 768) * .3; ints = r.integers(1, 200, (1, 2 * A + 2 * P)); feats = np.repeat(q["feats"], 64 + A + P, 0)[None] + z(1, 64 + A + P, 512) * .2; seen = np.array(50 + 60 * seed, np.float32)
    ph = np.repeat(q["phone"], A, 0)[None] + z(1, A, 768) * .2; cache = np.repeat(q["text"], D, 2) + z(6, 2, D, 192) * .2; src = z(1, 480 * L) * .05; n = z(1, 192, L + Q) * .5; dc = z(1, dctx) * .05
    return dict(content=(feats, kv(C), kv(A - N - S)), latent=(np.repeat(np.concatenate([ph, ph[:, :P]], 1), 2, 1), ints, g, n, cache, q["ctx"], seen), decoder=(z(1, L, 192), src, g, dc),
                whole=(feats, ints, g, n, src, seen, kv(C), kv(A - N - S), ph, cache, q["ctx"], dc))  # `whole` is nets.Whole; the first six also feed gpu_nets.Voice


NAMES = dict(content=(["feats", "old", "mid"], ["phone", "fresh"]), latent=(["phone", "pitch", "g", "noise", "cache", "ctx", "seen"], ["z", "cache_out", "ctx_out"]), decoder=(["z", "source", "g", "ctx"], ["audio", "ctx_out"]))


def build(net, cv, size, kind):
    B, R, N, A, P, C, D, Q, F = size
    d = decoder.Decode(net.dec, net.CFG[48][0], B, R, kind); return nets.Content(cv, B // 2, N, A, P), nets.Latent(net, B, 2 * A, P, B + R, Q, D), d


def fold(p, dest, keep_matmul=False):
    """everything constant worked out, no shape arithmetic left: what a GPU provider can take as a whole, whatever the version of ONNX Runtime"""
    o = ort.SessionOptions(); o.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_BASIC; o.log_severity_level = 3; o.optimized_model_filepath = str(dest)
    with tempfile.TemporaryDirectory() as t: onnx.save(onnx.load(p), f"{t}/a.onnx"); ort.InferenceSession(f"{t}/a.onnx", o, providers=["CPUExecutionProvider"], disabled_optimizers=["MatMulAddFusion"] if keep_matmul else None)


def half(p, w):
    """the same graph in half precision, states included, for GPUs"""
    from onnxruntime.transformers.float16 import convert_float_to_float16
    m = convert_float_to_float16(onnx.load(p), keep_io_types=False, force_fp16_initializers=True); q = p.with_name(p.stem + "_f16.onnx")
    with tempfile.TemporaryDirectory() as t: onnx.save(m, f"{t}/m.onnx"); w.pack(f"{t}/m.onnx", q)
    print(q.name, "written")


def eight_bits(p, w):
    """the same graph with 8-bit weights and 8-bit products, scaled per 32 numbers on both sides (MatMulNBits, CPU only). For processors with VNNI, dot-product or i8mm"""
    import logging; from onnxruntime.quantization.matmul_nbits_quantizer import DefaultWeightOnlyQuantConfig, MatMulNBitsQuantizer; logging.disable(logging.INFO)
    with tempfile.TemporaryDirectory() as t:  # folded first, or the quantizer does not see the weights
        fold(p, f"{t}/b.onnx", keep_matmul=True)
        q = MatMulNBitsQuantizer(onnx.load(f"{t}/b.onnx"), algo_config=DefaultWeightOnlyQuantConfig(bits=8, block_size=32, is_symmetric=True, accuracy_level=4)); q.process(); onnx.save(q.model.model, f"{t}/c.onnx"); w.pack(f"{t}/c.onnx", p.with_name(p.stem + "_q8.onnx"))
    return p.with_name(p.stem + "_q8.onnx")


def main():
    OUT.mkdir(parents=True, exist_ok=True); only = sys.argv[sys.argv.index("--only") + 1] if "--only" in sys.argv else None; cv, (net, emb) = rvcnet.contentvec(), rvcnet.synth(48); emb = emb.numpy(); M = engine.MODELS
    prior = np.load(M / "front_prior.npy"); q = engine.silence(cv, net, ort.InferenceSession(str(M / "front.onnx"), providers=["CPUExecutionProvider"]), prior); w, wg, w16, w8 = (Weights(OUT / f"weights{x}.bin") for x in ("", "_gpu", "_f16", "_q8")); report = []
    with tempfile.TemporaryDirectory() as tmp:
        def put(name, mod, cs, i, o, folded=False):
            p = export(name, mod, cs[0], i, o, tmp)
            if folded: fold(p, p.with_suffix(".f"), keep_matmul=True); p = p.with_suffix(".f")
            (wg if folded else w).pack(p, OUT / f"{name}.onnx"); report.append((name, parity(OUT / f"{name}.onnx", mod, cs, i)))
        x = np.random.default_rng(0).standard_normal((1, 32, 128)).astype(np.float32) * 2 - 6; put("fcpe", fcpe.Fcpe(fcpe.official().model), [[x], [x[:, ::-1].copy()]], ["mel"], ["salience"])
        fr = fastnet.Front(cv); a = np.random.default_rng(1).standard_normal((1, 160 * 16 + 80)).astype(np.float32) * .05
        for size in TABLE:
            B, R = size[:2]; tag = f"{B}_{R}"
            if only and tag != only: continue
            if B not in [t[0] for t in TABLE[:TABLE.index(size)]] or only: put(f"front_{B}", fr, [(a[:, :160 * B + 80], prior * np.float32(3000), np.array(3000, np.float32))], ["audio", "acc", "count"], ["feats", "acc_out"])
            for kind in ("fast", "rows"):
                c, l, d = build(net, cv, size, kind); cs = [cases(*size, d.size, emb, q, k) for k in (0, 1, 2)]; pick = lambda n: [x[n] for x in cs]
                if kind == "fast": put(f"content_{tag}", c, pick("content"), *NAMES["content"]); put(f"latent_{tag}", l, pick("latent"), *NAMES["latent"])
                if kind == "fast" and "--q8" in sys.argv:
                    for n, m in (("content", c), ("latent", l)): parity(eight_bits(OUT / f"{n}_{tag}.onnx", w8), m, pick(n), NAMES[n][0])
                put(f"decoder_{tag}" + ("" if kind == "fast" else "_sme"), d, pick("decoder"), *NAMES["decoder"])
            v = gpu_nets.Voice(cv, net, *size); st = v.start(q); k = [f"s{i}" for i in range(len(st))]; f, i, g, n, src, seen = cs[1]["whole"][:6]
            put(f"voice_{tag}", v, [(f, i, g, n, src[:, None], seen.reshape(1), *st)], ["feats", "pitch", "g", "noise", "source", "seen"] + k, ["audio"] + [f"{x}_out" for x in k], folded=True); np.savez(OUT / f"start_{tag}.npz", **dict(zip(k, st)))
            if "--f16" in sys.argv: half(OUT / f"voice_{tag}.onnx", w16)
    np.savez(OUT / "quiet.npz", **q); shutil.copyfile(M / "speakers48.npy", OUT / "speakers48.npy"); shutil.copyfile(M / "front_prior.npy", OUT / "front_prior.npy")
    json.dump(dict(dctx=d.size, sizes=[dict(zip(engine.SIZES, t)) for t in TABLE]), open(OUT / "sizes.json", "w"), indent=1)
    for x in (w, wg, w16, w8): x.f.close(); x.at or x.path.unlink()
    print("; ".join(f"{p.name} {p.stat().st_size / 1e6:.0f} MB" for p in sorted(OUT.glob("*.bin"))), f"; graphs {sum(p.stat().st_size for p in OUT.glob('*.onnx')) / 1e6:.0f} MB; worst parity {max(report, key=lambda r: r[1])}")
    for p in OUT.iterdir(): os.replace(p, FINAL / p.name)
    OUT.rmdir()


if __name__ == "__main__": main()
