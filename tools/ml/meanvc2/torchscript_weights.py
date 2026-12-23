"""Read the tensors and attributes of a TorchScript archive without running anything in it.

torch 2.16 refuses these files in torch.load(weights_only=True) and torch.jit.load is gone. A TorchScript file
is a zip: data.pkl describes the module tree and data/N holds raw storages. This unpickler knows only tensors,
lists, numbers and inert stand-ins for module classes, so a hostile pickle fails instead of executing.
"""
import io, pickle, zipfile
import numpy as np, torch

DTYPES = {"FloatStorage": np.float32, "LongStorage": np.int64, "IntStorage": np.int32, "BoolStorage": np.bool_, "DoubleStorage": np.float64}


class Node:
    """Inert stand-in for a scripted module: attributes only."""
    def __setstate__(self, state): self.__dict__.update(state)
    def __getitem__(self, i): return self.__dict__[str(i)]


def read(path):
    z = zipfile.ZipFile(path)
    root = next(n for n in z.namelist() if n.endswith("/data.pkl"))[:-len("data.pkl")]

    def tensor(storage, offset, size, stride, *_):
        n = int(np.prod(size)) if size else 1
        if n == 0: return torch.zeros(tuple(size))
        a = np.lib.stride_tricks.as_strided(storage[offset:], tuple(size), [s * storage.itemsize for s in stride])
        return torch.from_numpy(a.copy())

    class Reader(pickle.Unpickler):
        def find_class(self, module, name):
            if module.startswith("__torch__"): return type(name, (Node,), {})
            if module == "torch._utils" and name in ("_rebuild_tensor_v2", "_rebuild_parameter"):
                return tensor if name == "_rebuild_tensor_v2" else (lambda data, *_: data)
            if module == "torch.jit._pickle" and name in ("build_intlist", "build_tensorlist", "build_doublelist", "build_boollist"): return list
            if module == "torch.jit._pickle" and name == "restore_type_tag": return lambda value, *_: value
            if module == "collections" and name == "OrderedDict": return dict
            if module == "torch" and name in DTYPES: return DTYPES[name]
            raise pickle.UnpicklingError(f"refused: {module}.{name}")

        def persistent_load(self, pid):
            kind, dtype, key, _, count = pid
            assert kind == "storage" and str(key).isdigit()
            a = np.frombuffer(z.read(f"{root}data/{key}"), dtype=dtype)
            assert len(a) == count
            return a

    return Reader(io.BytesIO(z.read(root + "data.pkl"))).load()


def flatten(node, prefix="", keep=torch.Tensor):
    out = {}
    for k, v in node.__dict__.items():
        if isinstance(v, Node): out |= flatten(v, f"{prefix}{k}.", keep)
        elif isinstance(v, keep): out[prefix + k] = v
    return out
