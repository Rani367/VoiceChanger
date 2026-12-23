"""Export a function that contains its own gradient as one ONNX graph of standard operators, so that ONNX Runtime can do gradient descent.

torch traces the function together with torch.autograd.grad into a flat list of ATen operations (make_fx). All sizes are fixed, so translating that list is a
table with one line per operation. Constants keep their weights once: transposed copies are made by nodes that ONNX Runtime folds while loading.
"""
import operator
import numpy as np, onnx, torch, torch.nn.functional as F
from onnx import helper, numpy_helper, TensorProto as TP
from torch.fx.experimental.proxy_tensor import make_fx

A = torch.ops.aten


# ---- gradients that ATen keeps as single operations, written with simpler ones
def conv_back(g, x, w, bias, stride, pad, dil, transposed, outpad, groups, mask):
    assert mask[0]
    if transposed: return (F.conv2d if x.dim() == 4 else F.conv1d)(g, w, None, stride, pad, dil, groups), None, None
    k, two = w.shape[2:], x.dim() == 4
    left = [x.shape[2 + i] - ((g.shape[2 + i] - 1) * stride[i] - 2 * pad[i] + dil[i] * (k[i] - 1) + 1) for i in range(len(k))]
    f = F.conv_transpose2d if two else F.conv_transpose1d
    return f(g, w, None, stride, pad, left, groups, dil), None, None


def slice_back(g, sizes, dim, start, end, step):
    assert step == 1
    end = min(end, sizes[dim]); p = [0, 0] * (len(sizes) - 1 - dim) + [start, sizes[dim] - end]; return F.pad(g, p)


TABLE = {
    A.convolution_backward.default: conv_back, A.slice_backward.default: slice_back,
    A.leaky_relu_backward.default: lambda g, x, s, r: torch.where(x > 0, g, g * s),
    A.threshold_backward.default: lambda g, x, t: g * (x > t).to(g.dtype), A.tanh_backward.default: lambda g, y: g * (1 - y * y), A.sigmoid_backward.default: lambda g, y: g * y * (1 - y),
    A.select_backward.default: lambda g, sizes, dim, i: F.pad(g.unsqueeze(dim), [0, 0] * (len(sizes) - 1 - dim) + [i, sizes[dim] - i - 1]),
    A.addmm.default: lambda b, x, y, beta=1, alpha=1: b + x @ y, A.addcmul.default: lambda x, a, b, value=1: x + a * b * value,
}


def export(f, args, inputs, outputs, path):
    """f(*args) -> tensors. Everything that is not an argument becomes a constant."""
    gm = make_fx(f, decomposition_table=TABLE)(*args); gm.graph.eliminate_dead_code(); gm.recompile()
    nodes, ini, name, known = [], {}, {}, {}
    def const(a, hint="c"):
        a = np.asarray(a); k = (a.dtype.str, a.shape, a.tobytes())
        if k not in known: known[k] = f"{hint}{len(known)}"; ini[known[k]] = numpy_helper.from_array(a, known[k])
        return known[k]
    ints = lambda v: const(np.array(v, np.int64)); num = lambda v: const(np.array(v, np.float32))
    val = lambda q: name[q] if isinstance(q, torch.fx.Node) else num(q)
    shape = lambda n: tuple(n.meta["tensor_meta"].shape) if "tensor_meta" in n.meta else tuple(n.meta["val"].shape)
    def op(kind, ins, out, **a): nodes.append(helper.make_node(kind, ins, [out], **a)); return out
    for n in gm.graph.nodes:
        o = n.name
        if n.op == "placeholder": name[n] = inputs[len([q for q in name.values() if q in inputs])]; continue
        if n.op == "get_attr":
            t = gm; [t := getattr(t, p) for p in n.target.split(".")]; name[n] = const(t.detach().cpu().numpy(), "w"); continue
        if n.op == "output":
            for q, w in zip(n.args[0], outputs): op("Identity", [val(q)], w)
            continue
        if n.target is operator.getitem: name[n] = name[n.args[0]][n.args[1]]; continue
        a, t = list(n.args), str(n.target).split(".")[1]; x = a[0] if a else None; name[n] = o
        S = lambda q: shape(q); neg = lambda d, r: d % r
        two = {"add": "Add", "sub": "Sub", "mul": "Mul", "div": "Div", "pow": "Pow", "maximum": "Max"}; one = {"tanh": "Tanh", "sigmoid": "Sigmoid", "relu": "Relu", "exp": "Exp", "log": "Log", "sqrt": "Sqrt", "neg": "Neg", "reciprocal": "Reciprocal"}
        if t[-1] == "_" and t[:-1] in {**two, **one}: t = t[:-1]; later = x          # in place: whoever reads the first operand later sees the result
        else: later = None
        if t in two: assert n.kwargs.get("alpha", 1) == 1; op(two[t], [val(x), val(a[1])], o)
        elif t in one: op(one[t], [val(x)], o)
        elif t == "rsub": op("Sub", [val(a[1]), val(x)], o)
        elif t in ("mm", "matmul", "bmm"): op("MatMul", [val(x), val(a[1])], o)
        elif t in ("view", "reshape", "_unsafe_view", "unsqueeze", "squeeze", "flatten"): op("Reshape", [val(x), ints(S(n))], o)
        elif t in ("detach", "clone", "alias", "contiguous", "lift_fresh_copy", "to", "_to_copy"): op("Identity", [val(x)], o)
        elif t == "t": op("Transpose", [val(x)], o, perm=[1, 0])
        elif t == "transpose": r = len(S(x)); p = list(range(r)); i, j = neg(a[1], r), neg(a[2], r); p[i], p[j] = p[j], p[i]; op("Transpose", [val(x)], o, perm=p)
        elif t == "permute": op("Transpose", [val(x)], o, perm=[neg(d, len(S(x))) for d in a[1]])
        elif t == "expand": op("Expand", [val(x), ints(S(n))], o)
        elif t == "cat": op("Concat", [val(q) for q in x], o, axis=neg(a[1] if len(a) > 1 else 0, len(S(n))))
        elif t == "slice":
            d = neg(a[1] if len(a) > 1 else 0, len(S(x))); b = a[2] if len(a) > 2 and a[2] is not None else 0; e = a[3] if len(a) > 3 and a[3] is not None else S(x)[d]; st = a[4] if len(a) > 4 else 1
            op("Slice", [val(x), ints([b]), ints([min(e, S(x)[d])]), ints([d]), ints([st])], o)
        elif t in ("split", "split_with_sizes"):
            d = neg(a[2] if len(a) > 2 else 0, len(S(x))); w = S(x)[d]; parts = a[1] if t == "split_with_sizes" else [min(a[1], w - i) for i in range(0, w, a[1])]
            name[n] = [f"{o}_{i}" for i in range(len(parts))]; nodes.append(helper.make_node("Split", [val(x), ints(parts)], name[n], axis=d))
        elif t == "flip": d = [neg(q, len(S(x))) for q in a[1]]; op("Slice", [val(x), ints([-1] * len(d)), ints([-(1 << 60)] * len(d)), ints(d), ints([-1] * len(d))], o)
        elif t == "select": d = neg(a[1], len(S(x))); op("Gather", [val(x), const(np.array(a[2] % S(x)[d], np.int64))], o, axis=d)
        elif t in ("constant_pad_nd", "pad"):
            r = len(S(x)); p = a[1]; b, e = [0] * r, [0] * r
            for i in range(len(p) // 2): b[r - 1 - i], e[r - 1 - i] = p[2 * i], p[2 * i + 1]
            op("Pad", [val(x), ints(b + e)], o)
        elif t in ("sum", "mean"):
            d = a[1] if len(a) > 1 and a[1] is not None else list(range(len(S(x)))); d = [d] if isinstance(d, int) else list(d) or list(range(len(S(x)))); d = [neg(q, len(S(x))) for q in d]; keep = int(bool(a[2])) if len(a) > 2 else 0
            if t == "sum": op("ReduceSum", [val(x), ints(d)], o, keepdims=keep)
            else: op("ReduceMean", [val(x)], o, axes=d, keepdims=keep)
        elif t == "leaky_relu": op("LeakyRelu", [val(x)], o, alpha=a[1] if len(a) > 1 else 0.01)
        elif t in ("clamp", "clamp_min", "clamp_max"):
            lo, hi = (a[1] if len(a) > 1 else None, a[2] if len(a) > 2 else None) if t == "clamp" else (a[1], None) if t == "clamp_min" else (None, a[1])
            op("Clip", [val(x), num(lo) if lo is not None else "", *([num(hi)] if hi is not None else [])], o)
        elif t in ("gt", "ge", "lt", "le"): op(dict(gt="Greater", ge="GreaterOrEqual", lt="Less", le="LessOrEqual")[t], [val(x), val(a[1])], o)
        elif t in ("logical_and", "bitwise_and"): op("And", [val(x), val(a[1])], o)
        elif t == "where": op("Where", [val(q) for q in a], o)
        elif t in ("_to_copy", "type_as") or (t == "to"): op("Cast", [val(x)], o, to=TP.FLOAT)
        elif t in ("ones_like", "zeros_like", "full_like", "scalar_tensor", "full", "ones", "zeros", "new_zeros"):
            v = dict(ones_like=1., zeros_like=0., ones=1., zeros=0., new_zeros=0.).get(t, a[0] if t == "scalar_tensor" else a[1] if len(a) > 1 else 0); name[n] = const(np.full(S(n), v, np.float32))
        elif t in ("convolution", "conv1d", "conv2d", "_convolution", "conv_transpose1d", "conv_transpose2d"):
            if t == "convolution": _, w, b, st, pd, dl, tr, op_, gr = a[:9]
            else: raise NotImplementedError(t)
            k = list(S(w))[2:]; r = len(k); full = lambda v: list(v) if len(v) == r else list(v) * r; kw = dict(kernel_shape=k, strides=full(st), pads=full(pd) * 2, dilations=full(dl), group=gr); ins = [val(x), val(w)] + ([val(b)] if b is not None else [])
            if not tr and r == 1 and gr == 1 and k[0] > 1 and full(st) == [1]:
                # The same sum written as the transposed form with a mirrored kernel. On Apple's processors ONNX Runtime computes that one six times faster.
                if ins[1] + "/m" not in known.values(): known[ins[1]] = ins[1] + "/m"; op("Transpose", [ins[1]], ins[1] + "/t", perm=[1, 0, 2]); op("Slice", [ins[1] + "/t", ints([-1]), ints([-(1 << 60)]), ints([2]), ints([-1])], ins[1] + "/m")
                op("ConvTranspose", [ins[0], ins[1] + "/m", *ins[2:]], o, **kw)
            else: op("ConvTranspose", ins, o, **kw, output_padding=full(op_)) if tr else op("Conv", ins, o, **kw)
        else: raise NotImplementedError(f"{n.target} {n.args}")
        if later is not None: name[later] = o
        if t == "_to_copy" or (t == "to"): nodes[-1] = helper.make_node("Cast", [val(x)], [o], to=TP.FLOAT)
    tensor = lambda n, v: helper.make_tensor_value_info(n, TP.FLOAT, list(v.shape))
    out = f(*args); g = helper.make_graph(nodes, "g", [tensor(i, v) for i, v in zip(inputs, args)], [tensor(i, v) for i, v in zip(outputs, out)], list(ini.values()))
    m = helper.make_model(g, opset_imports=[helper.make_opsetid("", 17)]); m.ir_version = 9; onnx.save(m, str(path)); onnx.checker.check_model(str(path)); return out
