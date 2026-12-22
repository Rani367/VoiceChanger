"""A model folder like models/app with random numbers in place of everything that was learned, for computers that must not get the models.

    stand_in.py strip             on the developer's computer: models/app -> shipped/, the layouts of the live networks. Of every learned tensor
                                  only its size, mean, spread and a checksum are kept (the checksum makes equal tensors equal again).
    stand_in.py fill OUT          anywhere: shipped/ -> OUT/rvc and OUT/files, which the program opens like the real ones
    stand_in.py fill OUT --files  the same with the two networks of the file engine that run on graphics cards
    stand_in.py speech FILE       a made-up voice as a WAV file, for `convert_live --make-check FILE --to DIR`
    stand_in.py check OUT DIR     puts what the engine made of it into OUT, for the start-up test, and writes the lists. Always the last step.

The sound is a kind of noise, but it follows voice, pitch and loudness of the input, and every kind of network must give the same.
The file engine has made-up voices and at most two of its networks, so converting files fails. Needs numpy and onnx.
"""
import hashlib, json, pathlib, re, sys, wave
import numpy as np, onnx
from onnx import TensorProto as TP, helper, numpy_helper
HERE = pathlib.Path(__file__).resolve().parent; ROOT = HERE.parents[2]; SHIPPED = HERE / "shipped"
sys.path.append(str(ROOT / "tools/ml/app")); import spec
FILES = ("cached_mf", "vocoder")
WINDOW = 0.002  # every weight of the filter for positions; see `same_everywhere`
FILTERS = re.compile(r"f\.\w+\.[ABG](/h)?$")  # the fixed matrices of fast convolution (Winograd) in the decoder


def types(t): return helper.tensor_dtype_to_np_dtype(t.data_type)
def outside(t): return {x.key: x.value for x in t.external_data} if t.data_location == TP.EXTERNAL else None


def same_everywhere(name, a):
    """The graphs for the processor and for graphics cards hold two things in different orders: the filter for positions of the content
    network and the tables of relative positions. With one number for all of it the order does not matter. -> that number, or None"""
    if a.shape in ((768, 48, 128),): return WINDOW
    if a.shape == (48, 192, 32): return 129
    if a.shape == (48, 192, 1): return WINDOW
    if name.endswith("/rows") or a.shape == (21, 96): return 0
    if a.dtype == np.uint8 and a.ndim == 3 and a.shape[1:] == (1, 32): return 128
    return None


def strip():
    """Everything of the live engine; of the file engine the two networks that may run on a graphics card"""
    app = ROOT / "models/app"; q = np.load(app / "rvc/quiet.npz"); rvc = sorted((app / "rvc").glob("*.onnx")); files = [app / "files" / f"{n}.onnx" for n in FILES]
    more = dict(speakers=np.load(app / "rvc/speakers48.npy").shape, prior=np.load(app / "rvc/front_prior.npy").shape, quiet={k: q[k].shape for k in q.files})
    strip_folder(app / "rvc", rvc, SHIPPED, more); strip_folder(app / "files", files, SHIPPED / "files", {})


def strip_folder(app, graphs, out, more):
    out.mkdir(exist_ok=True); weights = np.memmap(app / "weights.bin", np.uint8, "r"); tables = {}; kept = 0
    for p in graphs:
        m = onnx.load(str(p), load_external_data=False)
        for n in m.graph.node:  # nothing learned hides in the nodes
            assert all(a.type != onnx.AttributeProto.TENSOR or np.prod(a.t.dims) < 8 or a.t.data_type == TP.INT64 for a in n.attribute), n.name
        for t in m.graph.initializer:
            e = outside(t); a = np.frombuffer(weights[int(e["offset"]):][:int(e["length"])], types(t)).reshape(tuple(t.dims)) if e else numpy_helper.to_array(t); one = same_everywhere(t.name, a)
            if one is not None: t.doc_string = json.dumps(dict(all=one))
            elif a.dtype.kind == "f" and a.ndim == 1 and a.size >= 8 and not e and len(set(np.diff(a.astype(np.float64)))) == 1: kept += a.nbytes; continue  # it only counts
            elif (a.dtype.kind == "f" and a.size >= 8 or a.dtype.kind == "u" and a.size >= 64 and not t.name.endswith("/i") or a.dtype == np.int8) and not FILTERS.match(t.name):
                v = a.astype(np.float64); two = lambda x: float(f"{x:.2g}")
                t.doc_string = json.dumps(dict(seed=int(hashlib.sha256((a.astype(np.float16) if a.dtype.kind == "f" else a).tobytes()).hexdigest()[:12], 16), mean=two(v.mean()), spread=two(v.std())))
            elif e: tables[e["offset"]] = a; continue  # positions and filters, made by a formula and not learned
            else: assert a.size < 8 or a.dtype.kind == "i" or FILTERS.match(t.name), (t.name, a.shape, a.dtype); kept += a.nbytes; continue
            if not e: t.ClearField("raw_data"); t.ClearField("float_data"); t.ClearField("int32_data")
        m.graph.ClearField("value_info"); m.ClearField("metadata_props"); m.doc_string = ""; (out / p.name).write_bytes(m.SerializeToString())
    np.savez_compressed(out / "tables.npz", **tables); (out / "sizes.json").write_text(json.dumps(dict(weights=len(weights), **more)) + "\n")
    print(f"{sum(p.stat().st_size for p in out.iterdir()) / 1e6:.1f} MB in {out}, of it {kept / 1e3:.0f} kB plain numbers inside the graphs; tables {[(k, str(v.dtype), v.shape) for k, v in tables.items() if v.dtype.kind != 'i']}")


def numbers(t):
    """the values of a tensor from its recipe"""
    r, kind, size = json.loads(t.doc_string), types(t), tuple(t.dims)
    if "all" in r: return np.full(size, r["all"], kind)
    v = np.random.default_rng(r["seed"]).standard_normal(size, np.float32) * np.float32(r["spread"]) + np.float32(r["mean"])
    # First to 16 bits, so that the same tensor in 16 and in 32 bits is the same.
    return np.rint(v).clip(0, 255).astype(np.uint8) if kind == np.uint8 else v.astype(np.float16).astype(kind)


def fill_folder(shipped, out):
    out.mkdir(parents=True, exist_ok=True); sizes = json.loads((shipped / "sizes.json").read_text()); done = set()
    with open(out / "weights.bin", "wb") as f:
        f.truncate(sizes["weights"])
        for at, a in np.load(shipped / "tables.npz").items(): f.seek(int(at)); f.write(a.tobytes())
        for p in sorted(shipped.glob("*.onnx")):
            m = onnx.load(str(p), load_external_data=False)
            for t in m.graph.initializer:
                if not t.doc_string: continue
                e = outside(t)
                if not e: t.raw_data = numbers(t).tobytes()
                elif e["offset"] not in done: done.add(e["offset"]); f.seek(int(e["offset"])); f.write(numbers(t).tobytes())
                t.doc_string = ""
            (out / p.name).write_bytes(m.SerializeToString())
    return sizes


def fill(out, *more):
    """With --files also the two networks of the file engine, 400 MB"""
    rvc, files = out / "rvc", out / "files"; sizes = fill_folder(SHIPPED, rvc); rng = np.random.default_rng(1)
    np.save(rvc / "speakers48.npy", (rng.standard_normal(sizes["speakers"]) * 0.1).astype(np.float32))
    prior = np.zeros(sizes["prior"], np.float32); prior[:, 1] = 0.01; np.save(rvc / "front_prior.npy", prior)
    np.savez(rvc / "quiet.npz", **{k: np.zeros(s, np.float32) for k, s in sizes["quiet"].items()})
    if more: fill_folder(SHIPPED / "files", files)
    else: files.mkdir(exist_ok=True); (files / "weights.bin").write_bytes(bytes(64))
    library = json.loads((ROOT / "crates/vc-voice/data/voices.json").read_text())["voices"]; names = sorted({p["speaker"] for v in library for p in v["parts"]})
    with open(files / "voices.bin", "wb") as f:  # crates/vc-voice/src/chatterbox/voice.rs, `Library`
        f.write(b"VCFV1" + np.uint16(len(names)).tobytes())
        for n in names: f.write(n.encode().ljust(8) + rng.integers(0, 6561, 250, np.uint16).tobytes() + (rng.standard_normal(500 * 80) - 5).astype(np.float16).tobytes() + rng.standard_normal(192).astype(np.float16).tobytes())
    lists(out)


def lists(out):
    """engine.json in both folders, which counts more than the program's own list, and manifest.json for packaging/"""
    for old in (out / "rvc/engine.json", out / "files/engine.json"): old.unlink(missing_ok=True)
    spec.write(out / "rvc", out / "rvc/engine.json"); engine = json.loads((ROOT / "crates/vc-voice/src/chatterbox/engine.json").read_text())
    for k, name in (("weights", "weights.bin"), ("voices", "voices.bin")): engine[k] = spec.file(out / "files" / name)
    for g in engine.values(): p = out / "files" / g["file"]; g.update(spec.file(p) if p.exists() else {})
    (out / "files/engine.json").write_text(json.dumps(engine, indent=1)); folders = []
    for d in ("rvc", "files"): rows = [spec.file(p) for p in sorted((out / d).iterdir())]; folders.append(dict(folder=d, bytes=sum(r["bytes"] for r in rows), files=rows, parts=[dict(name="Random numbers, for tests", source="tools/ml/pc/stand_in.py", license="none needed")]))
    (out / "manifest.json").write_text(json.dumps(dict(about="STAND-IN: random numbers, no voices. Made by tools/ml/pc/stand_in.py.", bytes=sum(f["bytes"] for f in folders), folders=folders), indent=1) + "\n")
    print(f"{sum(f['bytes'] for f in folders) / 1e6:.0f} MB in {out}")


def speech(path):
    """2 s at 48 kHz: a gliding tone with overtones between 90 and 150 Hz, loud and soft in turn, with a pause"""
    t = np.arange(96000) / 48000; ph = np.cumsum(120 + 30 * np.sin(5 * t)) / 48000; tone = sum(np.sin(2 * np.pi * h * ph) / h for h in range(1, 40))
    y = 0.08 * tone * (0.6 + 0.4 * np.sin(2 * np.pi * 3 * t)) * ((t < 0.9) | (t > 1.2)); y = y + np.random.default_rng(3).standard_normal(len(t)) * 1e-4
    with wave.open(str(path), "wb") as w: w.setnchannels(1); w.setsampwidth(2); w.setframerate(48000); w.writeframes((y.clip(-1, 1) * 32767).astype("<i2").tobytes())


def check(out, made):
    sound = lambda p: np.clip(np.rint(np.fromfile(p, np.float32) * 32768), -32768, 32767).astype(np.int16); all_ = {p.stem: sound(p) for p in sorted(made.glob("*.f32"))}
    assert set(all_) == {"input", *spec.SIZES}, sorted(all_); np.savez(out / "rvc/check.npz", **all_); lists(out)
    print("loudest sample and level:", {k: (int(abs(v).max()), f"{20 * np.log10(v.std() / 32768 + 1e-9):.0f} dBFS") for k, v in all_.items()})


if __name__ == "__main__":
    what, *paths = sys.argv[1:] or ["help"]; paths = [pathlib.Path(p) for p in paths]
    {"strip": strip, "fill": fill, "speech": speech, "check": check}.get(what, lambda *_: sys.exit(__doc__))(*paths)
