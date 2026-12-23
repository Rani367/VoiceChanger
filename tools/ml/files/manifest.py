"""Write engine.json for a folder made by compact.py: names, sizes and checksums of its files, and where each network runs.
usage: manifest.py DIR [--gpu tokenizer flow ...] [--threads 0 (the program decides)]
The result also belongs into crates/vc-voice/src/chatterbox/engine.json"""
import argparse, hashlib, json, pathlib

NETS = dict(
    tokenizer=("tokenizer.onnx", ["wav16", "peak"], ["tokens"], ["samples"]),
    timbre=("speaker.onnx", ["wav16"], ["xvector"], ["samples"]),
    encoder=("encoder_mf.onnx", ["tokens", "xvector"], ["mu", "spk"], ["tokens"]),
    prompt=("prompt_mf.onnx", ["x", "mu", "spk", "cond", "t", "r"], ["v", "keys", "values", "conv"], ["prompt"]),
    flow=("cached_mf.onnx", ["x", "mu", "spk", "cond", "t", "r", "keys", "values", "conv"], ["v"], ["frames", "prompt"]),
    vocoder=("vocoder.onnx", ["mel"], ["wav"], ["frames"]),
    speech=("speech.onnx", ["pitch"], ["mean", "spread", "hz"], []),
    second_ear=("ear2.onnx", ["wav16", "xvector"], ["voice", "guess"], []),
    fit=("fit.onnx", ["u", "latent", "source", "xvector", "voice"], ["alike", "slope", "g"], []))


def main():
    a = argparse.ArgumentParser(); a.add_argument("dir"); a.add_argument("--gpu", nargs="*", default=[]); a.add_argument("--threads", type=int, default=0); a = a.parse_args(); d = pathlib.Path(a.dir)
    def file(n):
        p = d / n
        return dict(file=n, bytes=p.stat().st_size, sha256=hashlib.file_digest(open(p, "rb"), "sha256").hexdigest()) if p.exists() else dict(file=n, bytes=0, sha256="")
    m = dict(weights=file("weights.bin"), voices=file("voices.bin"))
    m |= {k: dict(**file(f), device="gpu" if k in a.gpu else "cpu", threads=a.threads, inputs=i, outputs=o, free=q) for k, (f, i, o, q) in NETS.items()}
    text = "{\n" + ",\n".join(f'  "{k}": {json.dumps(v)}' for k, v in m.items()) + "\n}\n"; (d / "engine.json").write_text(text)
    print(f"{sum(p.stat().st_size for p in d.iterdir()) / 1e6:.0f} MB in {d}")


if __name__ == "__main__": main()
