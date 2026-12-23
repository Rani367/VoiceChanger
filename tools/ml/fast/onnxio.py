"""Export with fixed shapes, and compare the file with the PyTorch module."""
import os, pathlib, tempfile, warnings
import numpy as np, onnx, onnxruntime as ort, torch
warnings.filterwarnings("ignore"); OUT = pathlib.Path(__file__).resolve().parents[3] / "models/onnx/rvc-fast"
SCRATCH = pathlib.Path(os.environ.get("VC_SCRATCH") or tempfile.gettempdir()) / "rvc-fast"; SCRATCH.mkdir(parents=True, exist_ok=True)  # caches, profiles, compiled models


def export(name, net, args, inputs, outputs, folder=OUT, opset=17):
    p = pathlib.Path(folder) / f"{name}.onnx"; args = tuple(torch.from_numpy(np.array(a, order="C")) for a in args)
    with torch.no_grad(): torch.onnx.export(net.eval(), args, str(p), dynamo=False, opset_version=opset, input_names=inputs, output_names=outputs, do_constant_folding=False)
    m = onnx.load(p); onnx.checker.check_model(m); bad = [i.name for i in m.graph.initializer if i.data_type == onnx.TensorProto.DOUBLE]; assert not bad, bad
    return p


def parity(p, net, cases, inputs):
    """largest difference to the module, and the signal-to-error ratio of the first output"""
    o = ort.SessionOptions(); o.intra_op_num_threads = 2; se = ort.InferenceSession(str(p), o, providers=["CPUExecutionProvider"]); err, peak, snr = 0, 0, 1e9
    for args in cases:
        with torch.no_grad(): a = net(*(torch.from_numpy(np.array(x, order="C")) for x in args))
        a = a if isinstance(a, tuple) else (a,); b = se.run(None, dict(zip(inputs, args))); assert [tuple(x.shape) for x in a] == [x.shape for x in b]
        snr = min(snr, 10 * np.log10(np.mean(b[0].astype(np.float64) ** 2) / (np.mean((a[0].numpy() - b[0]).astype(np.float64) ** 2) + 1e-30)))
        err = max(err, max(np.abs(x.numpy() - y).max() for x, y in zip(a, b))); peak = max(peak, max(np.abs(y).max() for y in b))
    print(f"{p.name:28} {p.stat().st_size / 1e6:6.1f} MB   max |onnx - torch| {err:.1e}   peak {peak:.2f}   first output {snr:.0f} dB", flush=True); return err
