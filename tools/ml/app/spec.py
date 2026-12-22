"""engine.json of the live engine: names, sizes and checksums of the files in a folder, and how the engine uses them.
usage: spec.py DIR OUT [--without-check]      the program reads crates/vc-voice/src/rvc/engine.json"""
import hashlib, json, pathlib, sys

LONG = ("block", "look", "newest", "second", "silent", "finished", "text", "quiet", "pitch")
SIZES = {"4_3": (4, 3, 6, 24, 6, 80, 180, 8, 32), "4_6": (4, 6, 6, 24, 6, 80, 180, 8, 32), "8_6": (8, 6, 8, 24, 6, 80, 180, 8, 32), "12_6": (12, 6, 12, 24, 6, 78, 180, 8, 32)}


def file(p): return dict(file=p.name, bytes=p.stat().st_size, sha256=hashlib.file_digest(open(p, "rb"), "sha256").hexdigest()) if p.exists() else dict(file=p.name, bytes=0, sha256="")


def write(folder, out):
    """one line per file: packaging/ reads them with simple tools"""
    d = pathlib.Path(folder); line = json.dumps; top = dict(weights="weights.bin", prior="front_prior.npy", speakers="speakers48.npy", quiet="quiet.npz", check="check.npz")
    graphs = ",\n".join(f'    "{p.stem}": {line(file(p))}' for p in sorted(d.glob("*.onnx"))); sizes = ",\n".join(f'    "{k}": {line(dict(zip(LONG, v)))}' for k, v in SIZES.items())
    rest = dict(fastest=["4_3", "4_6", "8_6", "12_6"], balanced=["4_6", "8_6", "12_6"], best=["8_6", "12_6"], context=118134, glide=6, noise=0.5, memory=4.0, hold=50)
    text = "{\n" + "".join(f'  "{k}": {line(file(d / v))},\n' for k, v in top.items()) + f'  "graphs": {{\n{graphs}\n  }},\n  "sizes": {{\n{sizes}\n  }},\n' + ",\n".join(f'  "{k}": {line(v)}' for k, v in rest.items()) + "\n}\n"
    json.loads(text); pathlib.Path(out).write_text(text)


if __name__ == "__main__": write(sys.argv[1], sys.argv[2])
