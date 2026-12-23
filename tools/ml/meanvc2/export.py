"""Export the ONNX graphs to models/onnx/meanvc2 and check them against PyTorch. usage: python export.py"""
import warnings; warnings.filterwarnings("ignore")
import numpy as np, onnx, onnxruntime as ort, torch, torch.nn as nn
from torch.export import Dim
from model import ROOT, DiTStep, load_dit, load_encoder, load_vocos

OUT = ROOT / "models/onnx/meanvc2"; OUT.mkdir(parents=True, exist_ok=True)


def session(name, threads=1):
    o = ort.SessionOptions(); o.intra_op_num_threads = threads
    return ort.InferenceSession(str(OUT / name), o, providers=["CPUExecutionProvider"])


def export(name, module, cases, inputs, outputs, dynamic=None):
    """cases: list of input tuples; the first is used for tracing, all are used for the parity check."""
    with torch.no_grad():
        torch.onnx.export(module, cases[0], str(OUT / name), input_names=inputs, output_names=outputs, dynamic_shapes=dynamic,
                          opset_version=18, dynamo=True, external_data=False, verbose=False)
    m = onnx.load(str(OUT / name)); onnx.checker.check_model(m)
    s, worst = session(name), [0.0] * len(outputs)
    for c in cases:
        with torch.no_grad(): ref = module(*c)
        ref = ref if isinstance(ref, tuple) else (ref,)
        got = s.run(None, {k: v.numpy() for k, v in zip(inputs, c)})
        worst = [max(w, float(np.abs(r.numpy() - g).max())) for w, r, g in zip(worst, ref, got)]
    show = lambda vs: ", ".join(f"{v.name}{v.shape}:{v.type[7:-1]}" for v in vs)
    print(f"{name} {(OUT / name).stat().st_size / 1e6:.1f} MB opset {m.opset_import[0].version}\n  in  {show(s.get_inputs())}\n  out {show(s.get_outputs())}\n  max abs error {dict(zip(outputs, (f'{w:.1e}' for w in worst)))}", flush=True)


class Named(nn.Module):  # gives every graph input the documented name
    def __init__(s, m): super().__init__(); s.m = m


class Content(Named):
    def forward(s, fbank, offset, att_cache, cnn_cache): return s.m(fbank, offset, att_cache, cnn_cache)


class Voice(Named):
    def forward(s, spk): return s.m.voice(spk)


class Vocoder(Named):
    def forward(s, mel): return s.m(mel)


if __name__ == "__main__":
    torch.set_num_threads(3); torch.manual_seed(0); r = torch.randn
    fb = lambda n: r(1, n, 80) * 3 + 10  # fbank-like range
    export("content.onnx", Content(load_encoder()),
           [(fb(4 * t + 3), torch.tensor(o), r(6, 4, c, 128), r(6, 1, 256, 8)) for t, c, o in ((3, 8, 11), (4, 8, 8), (1, 4, 3990), (2, 4, 6), (13, 16, 16))],
           ["fbank", "offset", "att_cache", "cnn_cache"], ["bn", "att_cache_out", "cnn_cache_out"],
           dict(fbank={1: Dim("frames", min=7, max=400)}, offset=None, att_cache={2: Dim("history", min=2, max=64)}, cnn_cache=None))
    for name in ("120ms", "40ms"):
        d = load_dit(name); C = d.chunk; T = C + 4
        if name == "120ms": wa = d.voice
        export(f"voice_{name[:-2]}.onnx", Voice(d), [(r(1, 256) * k,) for k in (0.3, 1, 0)], ["spk"], ["timbre_k", "timbre_v"])
        cases = []
        for t, q, filled in ((1.0, 0.5, 1), (0.5, 0.0, 0), (1.0, 0.0, 2)):
            tk, tv = d.voice(r(1, 256) * 0.3); bias = torch.zeros(2 * C); bias[:(2 - filled) * C] = -1e9
            cases.append((r(1, T, 80), torch.tensor([t]), torch.tensor([q]), r(1, T, 256) * 1.7, r(1, 256) * 0.3, tk.detach(), tv.detach(), r(4, 2, 2, 2 * C, 64), bias))
        export(f"dit_{name[:-2]}.onnx", DiTStep(d), cases, ["x", "t", "r", "bn", "spk", "timbre_k", "timbre_v", "cache", "cache_bias"], ["u", "cache_out"])
    export("vocos.onnx", Vocoder(load_vocos()), [(r(1, 80, n).clamp(-1, 1),) for n in (39, 16, 100)], ["mel"], ["frames"], dict(mel={2: Dim("frames", min=2, max=3000)}))
