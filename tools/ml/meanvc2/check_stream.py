"""Run stream.py once on the ONNX files and once on the PyTorch modules, with the same noise, and compare the audio.
usage: python check_stream.py VOICES.npz"""
import sys
import numpy as np, torch
from model import DiTStep, load_dit, load_encoder, load_vocos
from dsp import load16
from stream import ROOT, Models, Voice, run_file


class Torch:  # stands in for an onnxruntime session
    def __init__(s, f): s.f = f

    def run(s, _, feed):
        with torch.no_grad(): r = s.f(*(torch.from_numpy(np.array(v)) for v in feed.values()))
        return [t.numpy() for t in (r if isinstance(r, tuple) else (r,))]


torch.set_num_threads(1); v = np.load(sys.argv[1])["spk"]; enc, voc = load_encoder(), load_vocos(); noise = np.random.default_rng(1).standard_normal((1100, 80), np.float32)
for chunk in (4, 12):
    a = Models(chunk, 1); b = Models(chunk, 1); d = load_dit(f"{chunk * 10}ms")
    b.content, b.voice, b.dit, b.vocos = Torch(enc), Torch(d.voice), Torch(DiTStep(d)), Torch(voc)
    for i, s in enumerate(("Butter", "Blake")):
        x = load16(ROOT / f"testdata/sources/{s}.wav")[:16000 * 6]
        y, sa = run_file(a, Voice(a, v[i]), x, noise=noise); z, sb = run_file(b, Voice(b, v[i]), x, noise=noise)
        print(f"chunk {chunk} {s}: max abs difference {np.abs(y - z).max():.1e}, SNR {10 * np.log10((z ** 2).sum() / ((y - z) ** 2).sum()):.0f} dB, join shifts equal {np.mean(np.array(sa.shifts) == np.array(sb.shifts)):.1%}", flush=True)
