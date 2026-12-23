"""Whole-file reference conversion (official infer_e2e.py order of operations).
usage: python offline.py OUTDIR VOICES.npz [--model 120ms|40ms] [--asr-chunk 4] [--cache 8] [--steps 3] [--seed 42] [--scale 1]"""
import argparse, pathlib
import numpy as np, soundfile as sf, torch
from model import ROOT, DiTStep, load_dit, load_encoder, load_vocos
from dsp import fbank, load16
from pipeline import content, convert, upsample

SOURCES, TARGETS = ("Butter", "Antoni", "Andrea", "Blake"), ("p227", "p311", "p276", "p300")

if __name__ == "__main__":
    p = argparse.ArgumentParser(); p.add_argument("out"); p.add_argument("voices"); p.add_argument("--model", default="120ms"); p.add_argument("--asr-chunk", type=int, default=4)
    p.add_argument("--cache", type=int, default=8); p.add_argument("--steps", type=int, default=3); p.add_argument("--seed", type=int, default=42); p.add_argument("--scale", type=float, default=1); a = p.parse_args()
    torch.set_num_threads(3); out = pathlib.Path(a.out); out.mkdir(parents=True, exist_ok=True)
    enc, step, voc = load_encoder(), DiTStep(load_dit(a.model)), load_vocos()
    v = np.load(a.voices); spk = dict(zip(v["ids"], torch.from_numpy(v["spk"]) * a.scale))
    for s in SOURCES:
        x = load16(ROOT / f"testdata/sources/{s}.wav"); bn = upsample(content(enc, fbank(x), a.asr_chunk, a.cache))
        noise = torch.from_numpy(np.random.default_rng(a.seed).standard_normal((1, bn.shape[1] + 16, 80), np.float32))
        for t in TARGETS:
            mel = convert(step, bn, spk[t][None], noise, a.steps)
            with torch.no_grad(): y = voc.decode(mel.transpose(1, 2)).numpy()
            sf.write(out / f"{s}__{t}.wav", y, 16000, subtype="FLOAT")
