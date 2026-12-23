"""WeSpeaker embedding, identical to score.py (which cannot be imported)"""
import numpy as np, onnxruntime as ort, soxr, torch
import torchaudio.compliance.kaldi as kaldi
from offline import ROOT, load16
_o = ort.SessionOptions(); _o.intra_op_num_threads = 1
_S = ort.InferenceSession(str(ROOT / "models/eval/wespeaker_resnet34_LM.onnx"), _o, providers=["CPUExecutionProvider"])


def embed(x, sr=16000):
    x = soxr.resample(x, sr, 16000).astype(np.float32) if sr != 16000 else x
    x = x * (10 ** (-23 / 20) / (np.sqrt(np.mean(x**2)) + 1e-9))
    f = kaldi.fbank(torch.from_numpy(x * 32768)[None], num_mel_bins=80, sample_frequency=16000, window_type="hamming", dither=0.0)
    e = _S.run(None, {_S.get_inputs()[0].name: (f - f.mean(0)).numpy()[None]})[0].ravel()
    return e / np.linalg.norm(e)


def clips():
    """every VCTK reference clip -> (names, unit embeddings)"""
    n = sorted(p.stem[:-4] for p in (ROOT / "models/voices/vctk").glob("*.wav"))
    return n, np.stack([embed(load16(ROOT / f"models/voices/vctk/{c}_023.wav")) for c in n])
