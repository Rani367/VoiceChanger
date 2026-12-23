"""Shrink the fast live engine for shipping: models/onnx/rvc-fast (1.5 GB) -> OUT (under 200 MB), every graph with one shared weights.bin.

Each tensor is stored once, for the processor and the graphics processor alike: big matrices with 8 bits and one scale per 32 numbers, exactly as the
8-bit products (MatMulNBits) read them; everything else of 4 KB or more as 16-bit floats or 32-bit whole numbers. Nodes that ONNX Runtime works out
while loading turn them back, so the f32 graphs still compute in f32 and the f16 graph in f16. In the GPU graph, products with a constant become
convolutions of width 1: ONNX Runtime's CoreML provider writes the constants of products as text, which takes minutes to compile.

usage: shrink.py OUT      reads what ../fast/build_onnx.py --f16 --q8 wrote"""
import hashlib, pathlib, shutil, sys, tempfile
import numpy as np, onnx
from onnx import TensorProto as TP, helper, numpy_helper
sys.path.append(str(pathlib.Path(__file__).resolve().parents[1] / "fast")); import build_onnx
SRC = build_onnx.FINAL; MS = "com.microsoft"; TAGS = ("4_3", "4_6", "8_6", "12_6"); BIG = 65536


class Pool:
    """weights.bin: equal tensors are stored once"""
    def __init__(s, path): s.path, s.f, s.at, s.pos, s.matrices = path, open(path, "wb"), {}, 0, {}

    def put(s, name, a):
        raw = np.ascontiguousarray(a).tobytes(); k = (str(a.dtype), hashlib.sha256(raw).digest())
        if k not in s.at: s.pos = -(-s.pos // 64) * 64; s.f.seek(s.pos); s.f.write(raw); s.at[k] = s.pos; s.pos += len(raw)
        t = TP(name=name, dims=a.shape, data_type=helper.np_dtype_to_tensor_dtype(a.dtype), data_location=TP.EXTERNAL)
        for q, v in (("location", s.path.name), ("offset", s.at[k]), ("length", len(raw))): e = t.external_data.add(); e.key, e.value = q, str(v)
        return t


class Rebuild:
    """a graph whose constants are replaced by stored tensors and the nodes that restore them"""
    def __init__(s, m, pool): s.m, s.pool, s.first, s.ini, s.fixed = m, pool, [], [], {}

    def const(s, v):
        a = np.array(v); k = f"k/{a.dtype}/{'_'.join(map(str, a.ravel()))}/{a.ndim}"
        if k not in s.fixed: s.fixed[k] = 1; s.ini.append(numpy_helper.from_array(a, k))
        return k

    def op(s, kind, ins, name, **kw): s.first.append(helper.make_node(kind, ins, [name], **kw)); return name
    def store(s, n, a): s.ini.append(s.pool.put(n, a)); return n

    def matrix(s, name, key, half=False, last=None):
        """the matrix [K, N] behind `key` of the pool as the constant `name`; last(name of it) may reshape it before the final type"""
        q, scale = s.pool.matrices[key]; N, blocks, _ = q.shape; f, ty = (lambda x: f"{name}/{x}"), TP.FLOAT
        s.store(f("q"), q); s.store(f("s"), scale.reshape(N, blocks, 1)); x = s.op("Cast", [f("q")], f("f"), to=ty); x = s.op("Sub", [x, s.const(np.float32(128))], f("c")); x = s.op("Mul", [x, f("s")], f("m"))
        x = s.op("Reshape", [x, s.const(np.array([N, blocks * 32], np.int64))], f("r")); x = s.op("Transpose", [x], f("t") if half or last else name, perm=[1, 0]); x = last(x) if last else x
        return s.op("Cast", [x], name, to=TP.FLOAT16) if half else x if x == name else s.op("Identity", [x], name)

    def plain(s, t):
        """anything else: smaller type where that loses nothing that matters"""
        a, n = numpy_helper.to_array(t), t.name
        if a.nbytes < 4096: s.ini.append(numpy_helper.from_array(a, n)); return
        if a.ndim == 3 and a.size > 1 << 20:
            for perm in (None, (0, 2, 1)):  # a small table of relative positions, spelled out by constant folding
                v = a if perm is None else a.transpose(perm); rows, i = np.unique(v.reshape(-1, v.shape[2]), axis=0, return_inverse=True)
                if len(rows) >= 256: continue
                s.ini.append(numpy_helper.from_array(rows, n + "/rows")); x = s.op("Gather", [n + "/rows", s.op("Cast", [s.store(n + "/i", i.reshape(v.shape[:2]).astype(np.uint8))], n + "/l", to=TP.INT64)], n if perm is None else n + "/w", axis=0)
                if perm: s.op("Transpose", [x], n, perm=perm)
                return
        small = {np.dtype(np.float32): np.float16, np.dtype(np.int64): np.int32}.get(a.dtype)
        if small is None: s.store(n, a); return
        if a.dtype == np.int64: assert np.abs(a).max() < 1 << 31
        s.op("Cast", [s.store(n + "/h", a.astype(small))], n, to=t.data_type)

    def save(s, path):
        g = s.m.graph; rest = list(g.node); del g.node[:], g.initializer[:]; g.node.extend(s.first + rest); g.initializer.extend(s.ini); s.pool.f.flush()
        path.write_bytes(s.m.SerializeToString()); onnx.checker.check_model(str(path)); return path


def as_convolutions(m, big):
    """x [1, T, C] times the constant [C, D] named in `big` -> a convolution of width 1; returns the names that must have the shape [D, C, 1] now"""
    g = m.graph; rank = {v.name: len(v.type.tensor_type.shape.dim) for v in onnx.shape_inference.infer_shapes(m).graph.value_info}; out, done = [], set()
    uses = {}
    for n in g.node:
        for i in n.input: uses.setdefault(i, []).append(n)
    for n in g.node:
        w = n.input[1] if n.op_type == "MatMul" else None
        if w not in big or rank.get(n.input[0]) != 3 or any(u.op_type != "MatMul" or rank.get(u.input[0]) != 3 for u in uses[w]): out.append(n); continue
        y = n.output[0]; done.add(w); out += [helper.make_node("Transpose", [n.input[0]], [y + "/in"], perm=[0, 2, 1]), helper.make_node("Conv", [y + "/in", w], [y + "/out"], kernel_shape=[1], pads=[0, 0], strides=[1], dilations=[1], group=1), helper.make_node("Transpose", [y + "/out"], [y], perm=[0, 2, 1])]
    del g.node[:]; g.node.extend(out); return done


def without_empty(m):
    """leaves out what has length 0: DirectML takes no such tensor, and each of them would send the block to the processor and back.
    Only 12_6 has any, because no token lies between its oldest and its newest ones"""
    g = m.graph; empty = {v.name for v in onnx.shape_inference.infer_shapes(m).graph.value_info if any(d.HasField("dim_value") and d.dim_value == 0 for d in v.type.tensor_type.shape.dim)}
    if not empty: return
    for n in g.node:
        if n.op_type == "Concat": n.input[:] = [i for i in n.input if i not in empty]
    used = {i for n in g.node for i in n.input}; assert not used & empty, used & empty
    [g.node.remove(n) for n in list(g.node) if empty & set(n.output)]; used = {i for n in g.node for i in n.input}
    [g.value_info.remove(v) for v in list(g.value_info) if v.name in empty]; [g.initializer.remove(t) for t in list(g.initializer) if t.name not in used]


def f32_ends(m):
    """inputs and the sound in f32; only the states stay in f16, because nobody but the graph looks at them"""
    g = m.graph; ins = [i for i in g.input if i.type.tensor_type.elem_type == TP.FLOAT16 and not i.name.startswith("s") or i.name in ("source", "seen")]; names = {i.name for i in ins}; casts = []
    for n in g.node: n.input[:] = [x + "/f16" if x in names else x for x in n.input]; n.output[:] = ["audio/f16" if x == "audio" else x for x in n.output]
    for i in ins: i.type.tensor_type.elem_type = TP.FLOAT; casts.append(helper.make_node("Cast", [i.name], [i.name + "/f16"], to=TP.FLOAT16))
    rest = list(g.node); del g.node[:]; g.node.extend(casts + rest + [helper.make_node("Cast", ["audio/f16"], ["audio"], to=TP.FLOAT)]); g.output[0].type.tensor_type.elem_type = TP.FLOAT


def quiet_states(q):
    """what every cache holds before the first sound, for all sizes: one row each, with the state of `voice` as s0, s1, ... An axis of length 1 is to be repeated"""
    rows = None
    for tag in TAGS:
        st = np.load(SRC / f"start_{tag}.npz"); mine = []
        for k in st.files:
            a = st[k]
            for ax in range(a.ndim):
                if (a == a.take([0], ax)).all(): a = a.take([0], ax)
            mine.append(a)
        assert rows is None or all(np.array_equal(x, y) for x, y in zip(rows, mine)); rows = mine
    return dict(q, **{f"s{i}": a for i, a in enumerate(rows)})


def main():
    out = pathlib.Path(sys.argv[1]); out.mkdir(parents=True, exist_ok=True); pool = Pool(out / "weights.bin"); load = lambda n: onnx.load(str(SRC / f"{n}.onnx")); exact, loose = {}, {}   # f32 matrix -> its key in the pool
    digest = lambda a: hashlib.sha256(np.ascontiguousarray(a).tobytes()).digest(); report = lambda p, was: print(f"{p.name:24} graph {p.stat().st_size / 1e6:5.2f} MB   weights +{(pool.pos - was) / 1e6:6.1f} MB", flush=True)
    for name in ["fcpe"] + [f"front_{b}" for b in (4, 8, 12)]:
        was = pool.pos; r = Rebuild(load(name), pool); [r.plain(t) for t in r.m.graph.initializer]; report(r.save(out / f"{name}.onnx"), was)
    for tag in TAGS:
        for net in ("content", "latent"):
            name = f"{net}_{tag}"
            with tempfile.TemporaryDirectory() as t: build_onnx.fold(SRC / f"{name}.onnx", f"{t}/f.onnx", keep_matmul=True); whole = {t.name: numpy_helper.to_array(t) for t in onnx.load(f"{t}/f.onnx").graph.initializer}
            for eight in (True, False):
                was = pool.pos; m = load(name + "_q8"); r = Rebuild(m, pool); ini = {t.name: t for t in m.graph.initializer}; used = set(); nodes = []
                for n in m.graph.node:
                    if n.op_type != "MatMulNBits": nodes.append(n); continue
                    base = n.input[1].removesuffix("_Q8"); w = whole[base]; key = digest(w); assert len(n.input) == 3, n
                    if w.shape[0] % 32:  # small tables of relative positions: as they are
                        assert w.size < BIG; nodes.append(n if eight else helper.make_node("MatMul", [n.input[0], base], list(n.output), name=n.name))
                        if not eight:
                            used |= set(n.input[1:3])
                            if base not in r.fixed: r.fixed[base] = 1; r.ini.append(numpy_helper.from_array(w, base))
                        continue
                    used |= set(n.input[1:3])
                    if key not in pool.matrices:
                        pool.matrices[key] = q, sc = numpy_helper.to_array(ini[n.input[1]]), numpy_helper.to_array(ini[n.input[2]]); loose[digest(np.sort(w.ravel()))] = (key, w)
                        back = ((q.astype(np.float32) - 128) * sc.reshape(q.shape[0], -1, 1)).reshape(q.shape[0], -1).T; err = np.sqrt(((back - w) ** 2).mean() / (w ** 2).mean()); assert err < .02, (base, err)
                    if eight:
                        q, sc = pool.matrices[key]
                        if n.input[1] not in r.fixed: r.fixed[n.input[1]] = 1; r.store(n.input[1], q); r.store(n.input[2], sc.ravel())
                        nodes.append(n)
                    else:
                        if base not in r.fixed: r.fixed[base] = 1; r.matrix(base, key)
                        nodes.append(helper.make_node("MatMul", [n.input[0], base], list(n.output), name=n.name))
                del m.graph.node[:]; m.graph.node.extend(nodes); [r.plain(t) for t in m.graph.initializer if t.name not in used]; report(r.save(out / f"{name}{'_q8' if eight else ''}.onnx"), was)
        for name in (f"decoder_{tag}", f"decoder_{tag}_sme"): was = pool.pos; r = Rebuild(load(name), pool); [r.plain(t) for t in r.m.graph.initializer]; report(r.save(out / f"{name}.onnx"), was)
        # the graph for graphics processors: the same matrices, in f16
        was = pool.pos; f32 = {t.name: numpy_helper.to_array(t) for t in load(f"voice_{tag}").graph.initializer}; m = load(f"voice_{tag}_f16"); without_empty(m); found, missed = {}, 0
        for t in m.graph.initializer:
            w = f32.get(t.name)
            if w is None or w.size < 4096 or w.ndim not in (2, 3): continue
            if w.ndim == 2 and digest(w) in pool.matrices: found[t.name] = (digest(w), None); continue
            key, like = loose.get(digest(np.sort(w.ravel())), (None, None))
            if key is None: missed += w.nbytes / 2 * (w.size > BIG); continue
            for perm in ((0, 1, 2), (0, 2, 1), (1, 0, 2), (1, 2, 0), (2, 0, 1), (2, 1, 0)) if w.ndim == 3 else ((0, 1), (1, 0)):
                p = w.transpose(perm)
                if p.size == like.size and np.array_equal(p.reshape(like.shape), like): found[t.name] = (key, (p.shape, [int(i) for i in np.argsort(perm)])); break
            else: missed += w.nbytes / 2
        f32_ends(m); conv = as_convolutions(m, {n for n, (_, p) in found.items() if p is None}); r = Rebuild(m, pool)
        for t in m.graph.initializer:
            if t.name not in found:
                if t.data_type == TP.FLOAT16 and t.name in f32: t.CopyFrom(numpy_helper.from_array(f32[t.name].astype(np.float16), t.name))  # rounded like the decoder's, to be stored once
                r.plain(t); continue
            key, form = found[t.name]; n = t.name
            if n in conv: last = lambda x, n=n: r.op("Unsqueeze", [r.op("Transpose", [x], n + "/u", perm=[1, 0]), r.const(np.array([2], np.int64))], n + "/v")
            elif form: last = lambda x, n=n, form=form: r.op("Transpose", [r.op("Reshape", [x, r.const(np.array(form[0], np.int64))], n + "/u")], n + "/v", perm=form[1])
            else: last = None
            r.matrix(n, key, half=True, last=last)
        report(r.save(out / f"voice_{tag}.onnx"), was); print(f"{'':24} {len(found)} matrices shared, {len(conv)} products became convolutions, {missed / 1e6:.1f} MB have no 8-bit twin")
    np.savez(out / "quiet.npz", **quiet_states(dict(np.load(SRC / "quiet.npz")))); [shutil.copyfile(SRC / n, out / n) for n in ("front_prior.npy", "speakers48.npy")]
    pool.f.close(); print(f"weights {pool.pos / 1e6:.0f} MB, graphs {sum(p.stat().st_size for p in out.glob('*.onnx')) / 1e6:.0f} MB")


if __name__ == "__main__": main()
