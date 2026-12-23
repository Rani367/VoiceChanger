"""Move the large tensors of the exported graphs into shared files, storing equal tensors once.
prompt_mf, cached_mf and estimator_mf hold the same weights three times; after this they reference one copy.
  weights.bin      everything the 2-step engine needs        weights_std.bin  the 10-step CFG decoder (optional download)
"""
import hashlib, pathlib, sys
import numpy as np, onnx, onnxruntime as ort
from onnx import numpy_helper, external_data_helper as ext

OUT = pathlib.Path(__file__).resolve().parents[3] / "models/onnx/chatterbox"
GROUPS = {"weights.bin": ("tokenizer", "speaker", "prompt_mel", "encoder_mf", "prompt_mf", "cached_mf", "estimator_mf", "vocoder"), "weights_std.bin": ("encoder_std", "estimator_std")}


def main(src):
    """src: directory with the self-contained graphs from export.py"""
    OUT.mkdir(parents=True, exist_ok=True)
    for blob, names in GROUPS.items():
        seen, pos = {}, 0
        with open(OUT / blob, "wb") as f:
            for n in names:
                o = ort.SessionOptions(); o.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_BASIC   # fold constants, standard ops only
                o.optimized_model_filepath = tmp = str(pathlib.Path(src) / f"{n}.basic.onnx"); o.log_severity_level = 3
                ort.InferenceSession(str(pathlib.Path(src) / f"{n}.onnx"), o, providers=["CPUExecutionProvider"])
                m = onnx.load(tmp); pathlib.Path(tmp).unlink(); own = 0
                assert {q.domain for q in m.graph.node} <= {"", "ai.onnx"}, {q.domain for q in m.graph.node}
                del m.opset_import[:]; m.opset_import.append(onnx.helper.make_opsetid("", 17))
                for t in m.graph.initializer:
                    raw = numpy_helper.to_array(t).tobytes()
                    if len(raw) < 1024: continue
                    k = (t.data_type, hashlib.sha256(raw).digest())
                    if k not in seen:
                        pos = -(-pos // 16384) * 16384 if len(raw) >= 16384 else -(-pos // 64) * 64  # page aligned so ORT can mmap
                        f.seek(pos); f.write(raw); seen[k] = pos; pos += len(raw); own += len(raw)
                    t.ClearField("float_data"); t.ClearField("int64_data"); t.raw_data = b""
                    ext.set_external_data(t, blob, seen[k], len(raw)); t.ClearField("raw_data"); t.data_location = onnx.TensorProto.EXTERNAL
                (OUT / f"{n}.onnx").write_bytes(m.SerializeToString())
                print(f"{n:14} {len(m.graph.node)} nodes, graph {(OUT / f'{n}.onnx').stat().st_size / 1e3:6.0f} kB, adds {own / 1e6:6.1f} MB to {blob}")
        for n in names:
            onnx.checker.check_model(str(OUT / f"{n}.onnx")); ort.InferenceSession(str(OUT / f"{n}.onnx"), providers=["CPUExecutionProvider"])
        print(blob, f"{(OUT / blob).stat().st_size / 1e6:.1f} MB")


if __name__ == "__main__": main(sys.argv[1])
