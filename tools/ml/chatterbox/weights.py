"""Load Chatterbox S3Gen weights.

std  models/src/chatterbox/s3gen.safetensors            10-step flow with CFG
mf   the same file, with every `flow.*` tensor replaced by the distilled mean-flow ones. Only that
     byte span of s3gen_meanflow.safetensors was downloaded (two files); its safetensors header is
     kept in s3gen_meanflow.header.json. Vocoder, tokenizer and speaker encoder are the same.
"""
import json, os, pathlib, sys, types
import numpy as np, torch
from safetensors.torch import load_file

ROOT = pathlib.Path(__file__).resolve().parents[3]
SRC = ROOT / "models/src/chatterbox"
# export.py, golden.py, check.py and the PyTorch backend need the upstream code: git clone https://github.com/resemble-ai/chatterbox (tested at ab55923)
CLONE = pathlib.Path(os.environ.get("CHATTERBOX_SRC", "ref/chatterbox"))
OFFICIAL = CLONE / "src/chatterbox"
SPANS = (("s3gen_meanflow.flow_decoder.bin", 976), ("s3gen_meanflow.flow_encoder.bin", 293599504))  # start in the data section


def state(kind="std"):
    sd = load_file(str(SRC / "s3gen.safetensors"))
    if kind == "std": return sd
    h = json.loads((SRC / "s3gen_meanflow.header.json").read_text())
    sd = {k: v for k, v in sd.items() if not k.startswith("flow.")}
    for f, base in SPANS:
        raw = np.fromfile(SRC / f, np.uint8)
        for k, t in h.items():
            if not k.startswith("flow."): continue
            s, e = (o - base for o in t["data_offsets"])
            if s < 0 or e > len(raw): continue
            assert t["dtype"] == "F32"
            sd[k] = torch.from_numpy(raw[s:e].view(np.float32).reshape(t["shape"]).copy())
    missing = [k for k in h if k.startswith("flow.") and k not in sd]
    assert not missing, missing
    return sd


def official(kind="std"):
    """The unmodified upstream S3Gen (needs the git clone), used only as the parity reference."""
    if not OFFICIAL.exists(): sys.exit(f"upstream code not found at {CLONE}; clone it and set CHATTERBOX_SRC")
    for name, path in (("chatterbox", OFFICIAL), ("chatterbox.models", OFFICIAL / "models")):
        m = types.ModuleType(name); m.__path__ = [str(path)]; sys.modules[name] = m  # skip __init__, which pulls in the TTS stack
    from chatterbox.models.utils import AttrDict
    sys.modules["chatterbox.models"].utils = sys.modules["chatterbox.models.utils"]
    from chatterbox.models.s3gen.s3gen import S3Token2Wav
    net = S3Token2Wav(meanflow=kind == "mf")
    r = net.load_state_dict(state(kind), strict=False)
    assert not r.unexpected_keys and all(k.startswith("tokenizer.") for k in r.missing_keys), r
    return net.eval()
