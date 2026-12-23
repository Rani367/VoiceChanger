"""Shrink the Chatterbox graphs for shipping: big weights are stored as 16-bit floats or 8-bit integers and turned back into 32-bit floats
by nodes that ONNX Runtime folds away while loading, so the running network computes in f32 as before. The tokenizer's output becomes f32 as well.

In the networks that run on a graphics processor, products with a large constant become convolutions of width 1. ONNX Runtime's CoreML provider writes
the constants of products into the program as text: compiling the flow took 149 s and 1 GB of cache. With convolutions it takes 7 s and 0.6 GB, runs
twice as fast on the GPU, and equally fast on the CPU.

usage: compact.py OUTDIR FITDIR [--kind i8|f16] [--keep NAME ...]     --keep: graphs whose weights stay at 16 bits
Reads models/onnx/chatterbox (made by ../chatterbox/pack.py) and FITDIR (made by fit.py), writes OUTDIR/*.onnx and one shared OUTDIR/weights.bin.
"""
import argparse, hashlib, pathlib
import numpy as np, onnx
from onnx import helper, numpy_helper, TensorProto as TP

SRC = pathlib.Path(__file__).resolve().parents[3] / "models/onnx/chatterbox"
GRAPHS = ("tokenizer", "speaker", "encoder_mf", "prompt_mf", "cached_mf", "vocoder")   # prompt_mel is a few lines of Rust
FITTING = ("speech", "ear2", "fit")
EXACT = ("dft", "mel", "bank", "env")                                                   # spectrum tables: rounding would add noise


class Blob:
    """one file, equal tensors stored once"""
    def __init__(s, path): s.f, s.seen, s.pos = open(path, "wb"), {}, 0

    def put(s, name, a):
        raw = a.tobytes(); k = (str(a.dtype), hashlib.sha256(raw).digest())
        if k not in s.seen: s.pos = -(-s.pos // 64) * 64; s.f.seek(s.pos); s.f.write(raw); s.seen[k] = s.pos; s.pos += len(raw)
        t = TP(name=name, dims=a.shape, data_type=helper.np_dtype_to_tensor_dtype(a.dtype), data_location=TP.EXTERNAL)
        for q, v in (("location", "weights.bin"), ("offset", s.seen[k]), ("length", len(raw))): e = t.external_data.add(); e.key, e.value = q, str(v)
        return t


AS_CONVOLUTIONS = ("prompt_mf", "cached_mf", "vocoder")
BLOCK = 32


def eight(w):
    """8-bit steps, one scale per column and 32 rows -> (integers, largest values)"""
    v = w.reshape(-1, BLOCK, w.shape[1]); s = np.abs(v).max(1, keepdims=True).astype(np.float16)
    return np.clip(np.rint(v / np.where(s == 0, 1, s).astype(np.float32) * 127), -127, 127).astype(np.int8), s


def convolutions(m, shapes):
    """x [1, T, C] times a constant [C, D] -> the same as a convolution of width 1. shapes: those of the constants"""
    g = m.graph; rank = {v.name: len(v.type.tensor_type.shape.dim) for v in onnx.shape_inference.infer_shapes(m).graph.value_info}; out, made = [], set()
    for n in g.node:
        w = shapes.get(n.input[1]) if n.op_type == "MatMul" else None
        if not w or len(w) != 2 or np.prod(w) < 4096 or rank.get(n.input[0]) != 3: out.append(n); continue
        y, k = n.output[0], n.input[1] + "/conv"
        if k not in made: made.add(k); out += [helper.make_node("Transpose", [n.input[1]], [k + "/t"], perm=[1, 0]), helper.make_node("Unsqueeze", [k + "/t", "axis2"], [k])]
        out += [helper.make_node("Transpose", [n.input[0]], [y + "/in"], perm=[0, 2, 1]),
                helper.make_node("Conv", [y + "/in", k], [y + "/out"], kernel_shape=[1], pads=[0, 0], strides=[1], dilations=[1], group=1), helper.make_node("Transpose", [y + "/out"], [y], perm=[0, 2, 1])]
    g.initializer.append(numpy_helper.from_array(np.array([2], np.int64), "axis2")); del g.node[:]; g.node.extend(out); return len(made)


def clip_then_cut(m):
    """The vocoder ends with a slice and then a clip. DirectML 1.15 refuses a graph that ends so ("The parameter is incorrect"), the other way round it takes it"""
    g = m.graph; clip = g.node[-1]; cut = next(n for n in g.node if clip.input[0] in n.output); assert (cut.op_type, clip.op_type) == ("Slice", "Clip")
    cut.input[0], clip.input[0], cut.output[0], clip.output[0] = cut.output[0], cut.input[0], clip.output[0], cut.output[0]; g.node.append(cut); g.node.remove(cut)


def main():
    a = argparse.ArgumentParser(); a.add_argument("out"); a.add_argument("fit"); a.add_argument("--kind", default="i8", choices=("i8", "f16")); a.add_argument("--keep", nargs="*", default=["speaker", "vocoder", *FITTING]); a = a.parse_args()
    out = pathlib.Path(a.out); out.mkdir(parents=True, exist_ok=True); blob = Blob(out / "weights.bin")
    for name in GRAPHS + FITTING:
        m = onnx.load(str((SRC if name in GRAPHS else pathlib.Path(a.fit)) / f"{name}.onnx")); g = m.graph; ini, first, worst, was = [], [], 0.0, blob.pos
        if name == "vocoder": clip_then_cut(m)
        for q in [q for q in g.node if q.op_type == "Constant" and q.attribute[0].name == "value" and len(q.attribute[0].t.raw_data) >= 4096]:
            t = q.attribute[0].t; t.name = q.output[0]; g.initializer.append(t); g.node.remove(q)
        shapes = {t.name: tuple(t.dims) for t in g.initializer}
        for t in g.initializer:
            w = numpy_helper.to_array(t); n = t.name
            if w.nbytes < 4096 or w.dtype != np.float32: ini.append(numpy_helper.from_array(w, n)); continue
            if any(k in n for k in EXACT) or w.shape[-1] == 400: ini.append(blob.put(n, w)); continue
            if a.kind == "i8" and name not in a.keep and w.ndim == 2 and w.shape[0] % BLOCK == 0 and w.size > 65536:    # the rest is small or sensitive
                q, s = eight(w); ini += [blob.put(n + "/q", q), blob.put(n + "/s", s), numpy_helper.from_array(np.array(w.shape, np.int64), n + "/d")]
                first += [helper.make_node("Cast", [n + "/q"], [n + "/qf"], to=TP.FLOAT), helper.make_node("Div", [n + "/qf", "127"], [n + "/share"]),
                          helper.make_node("Cast", [n + "/s"], [n + "/sf"], to=TP.FLOAT), helper.make_node("Mul", [n + "/share", n + "/sf"], [n + "/b"]), helper.make_node("Reshape", [n + "/b", n + "/d"], [n])]
                back = (q / 127 * s.astype(np.float32)).reshape(w.shape)
            else:
                h = w.astype(np.float16); ini.append(blob.put(n + "/h", h)); first.append(helper.make_node("Cast", [n + "/h"], [n], to=TP.FLOAT)); back = h.astype(np.float32)
            worst = max(worst, float(np.sqrt(((back - w) ** 2).mean() / (w ** 2).mean())))
        if name == "tokenizer":                                                             # whole numbers below 6561 fit into f32, like everything else
            for q in g.node: q.output[:] = ["tokens/i" if o == "tokens" else o for o in q.output]
            g.node.append(helper.make_node("Cast", ["tokens/i"], ["tokens"], to=TP.FLOAT)); g.output[0].type.tensor_type.elem_type = TP.FLOAT
        del g.initializer[:]; g.initializer.extend(ini); rest = list(g.node); del g.node[:]; g.node.extend(first + rest)
        if any("127" in q.input for q in first): g.initializer.append(numpy_helper.from_array(np.array(127, np.float32), "127"))
        count = convolutions(m, shapes) if name in AS_CONVOLUTIONS else 0
        blob.f.flush(); (out / f"{name}.onnx").write_bytes(m.SerializeToString()); onnx.checker.check_model(str(out / f"{name}.onnx"))
        print(f"{name:12} {len(first)} conversion nodes, {count} products became convolutions, worst relative rounding error {worst:.1e}, adds {(blob.pos - was) / 1e6:.1f} MB, graph {(out / f'{name}.onnx').stat().st_size / 1e6:.2f} MB")
    blob.f.close(); print(f"total {sum(p.stat().st_size for p in out.iterdir()) / 1e6:.0f} MB")


if __name__ == "__main__": main()
