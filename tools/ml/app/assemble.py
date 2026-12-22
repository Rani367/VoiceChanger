"""Make models/app, the one model folder of the program, from what the other tools wrote, and the lists that go with it.

  models/app/rvc/            the live engine (shrink.py), one weights.bin for the processor and the graphics processor
  models/app/files/          the file engine and cloning, copied from models/onnx/files (../files/compact.py)
  models/app/rvc-approved/   only with --approved: the networks the user listened to first, 900 MB, for comparing
  models/app/manifest.json   every file with its size, checksum and licence

Also writes crates/vc-voice/src/rvc/engine.json, so build the program afterwards.
usage: assemble.py [--approved] [--keep-graphs (do not shrink again)]"""
import json, os, pathlib, shutil, subprocess, sys, tempfile
import numpy as np
import spec
ROOT = pathlib.Path(__file__).resolve().parents[3]; APP, CRATE = ROOT / "models/app", ROOT / "crates/vc-voice/src"

RVC = [dict(name="RVC v2 pretrained voice model, 48 kHz, and ContentVec", source="https://huggingface.co/lj1995/VoiceConversionWebUI", license="MIT; the project adds 'research use only'"),
       dict(name="FCPE pitch tracker", source="https://github.com/CNChTu/FCPE", license="MIT"),
       dict(name="Speech of the self-test (check.npz)", source="testdata/sources/Antoni.wav", license="CC0")]
FILES = [dict(name="Chatterbox S3Gen", source="https://github.com/resemble-ai/chatterbox", license="MIT, parts Apache-2.0"),
         dict(name="WeSpeaker ResNet34-LM", source="https://github.com/wenet-e2e/wespeaker", license="CC BY 4.0"),
         dict(name="CSTR VCTK Corpus 0.92, ten seconds of each voice (voices.bin)", source="https://doi.org/10.7488/ds/2645", license="CC BY 4.0"), RVC[0]]
OLD = [RVC[0], dict(name="RMVPE pitch tracker", source="https://huggingface.co/lj1995/VoiceConversionWebUI", license="MIT; the project adds 'research use only'")]


def copy(a, b):
    """a clone where the file system can"""
    if subprocess.run(["cp", "-c", a, b], capture_output=True).returncode: shutil.copyfile(a, b)


def make_check(folder):
    """speech, and what the engine makes of it on the processor, as 16-bit sound"""
    import soundfile as sf
    with tempfile.TemporaryDirectory() as t:
        x, rate = sf.read(ROOT / "testdata/sources/Antoni.wav", dtype="float32"); x = (x if x.ndim == 1 else x.mean(1))[rate:3 * rate + rate // 10]; sf.write(f"{t}/speech.wav", x, rate, subtype="PCM_16")
        spec.write(folder, folder / "engine.json")  # the folder's own list counts while the program has an older one
        try: subprocess.run(["cargo", "run", "-q", "-j2", "--release", "-p", "vc-voice", "--example", "convert_live", "--", "--make-check", f"{t}/speech.wav", "--to", t], cwd=ROOT, check=True, env=dict(os.environ, VC_MODELS=str(folder.parent)))
        finally: (folder / "engine.json").unlink()
        sound = lambda p: np.clip(np.rint(np.fromfile(p, np.float32) * 32768), -32768, 32767).astype(np.int16)
        made = {p.stem: sound(p) for p in sorted(pathlib.Path(t).glob("*.f32"))}; assert set(made) == {"input", *spec.SIZES} and len({len(v) for v in made.values()}) == 1; np.savez(folder / "check.npz", **made)


def listing(folder, wanted, parts):
    """checks a folder against its engine's own list"""
    found = {p.name for p in (APP / folder).iterdir()}; assert found == {w["file"] for w in wanted}, found ^ {w["file"] for w in wanted}
    rows = [spec.file(APP / folder / w["file"]) for w in wanted]; assert rows == [dict(file=w["file"], bytes=w["bytes"], sha256=w["sha256"]) for w in wanted], folder
    return dict(folder=folder, bytes=sum(r["bytes"] for r in rows), parts=parts, files=rows)


def named(x):
    """every file in an engine's list"""
    if isinstance(x, dict): return [x] if "sha256" in x else [w for v in x.values() for w in named(v)]
    return []


def main():
    rvc = APP / "rvc"; rvc.mkdir(parents=True, exist_ok=True)
    if "--keep-graphs" not in sys.argv: subprocess.run([sys.executable, pathlib.Path(__file__).with_name("shrink.py"), rvc], check=True)
    make_check(rvc); spec.write(rvc, CRATE / "rvc/engine.json"); lists = [("rvc", CRATE / "rvc/engine.json", None, RVC), ("files", CRATE / "chatterbox/engine.json", ROOT / "models/onnx/files", FILES)]
    if "--approved" in sys.argv: lists.append(("rvc-approved", CRATE / "rvc/approved/networks.json", ROOT / "models/onnx/rvc", OLD))
    out = []
    for folder, engine, source, parts in lists:
        wanted = named(json.loads(engine.read_text()))
        if source:
            shutil.rmtree(APP / folder, ignore_errors=True); (APP / folder).mkdir()
            for w in wanted: copy(source / w["file"], APP / folder / w["file"])
        out.append(listing(folder, wanted, parts)); print(f"{folder:13} {out[-1]['bytes'] / 1e6:6.0f} MB in {len(wanted)} files")
    (APP / "manifest.json").write_text(json.dumps(dict(about="Voice models of Voice Changer. Made by tools/ml/app/assemble.py.", bytes=sum(o["bytes"] for o in out), folders=out), indent=1) + "\n")


if __name__ == "__main__": main()
