"""Write our base model and ContentVec in the file layouts that w-okada/voice-changer v3 reads.  usage: python v3_checkpoints.py OUTDIR"""
import pathlib, sys
import torch
SRC = pathlib.Path(__file__).resolve().parents[3] / "models/src/rvc"; out = pathlib.Path(sys.argv[1])

m = torch.load(SRC / "f0G48k.pth", weights_only=True, map_location="cpu")["model"]
config = [1025, 32, 192, 192, 768, 2, 6, 3, 0, "1", [3, 7, 11], [[1, 3, 5]] * 3, [12, 10, 2, 2], 512, [24, 20, 4, 4], 109, 256, 48000]
torch.save({"weight": {k: v for k, v in m.items() if not k.startswith("enc_q")}, "config": config, "info": "base", "sr": "48k", "f0": 1, "version": "v2"}, out / "base48.pth")

names = [("feature_projection.layer_norm", "layer_norm"), ("feature_projection.projection", "post_extract_proj"),
         ("encoder.pos_conv_embed.conv.parametrizations.weight.original0", "encoder.pos_conv.0.weight_g"),
         ("encoder.pos_conv_embed.conv.parametrizations.weight.original1", "encoder.pos_conv.0.weight_v"),
         ("encoder.pos_conv_embed.conv", "encoder.pos_conv.0"), ("attention.", "self_attn."), ("feed_forward.intermediate_dense", "fc1"), ("feed_forward.output_dense", "fc2")]
h = {}
for k, v in torch.load(SRC / "hubert_base/pytorch_model.bin", weights_only=True).items():
    if k.startswith("feature_extractor"): k = k.replace(".conv.", ".0.").replace(".layer_norm.", ".2.")
    elif ".layers." in k: k = k.replace(".final_layer_norm.", ".FINAL.").replace(".layer_norm.", ".self_attn_layer_norm.").replace(".FINAL.", ".final_layer_norm.")
    for a, b in names:
        if a in k and not k.startswith("feature_extractor"): k = k.replace(a, b)
    h[k] = v
torch.save({"model": h}, out / "hubert_base.pt")
