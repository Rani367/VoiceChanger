"""Check our networks and DSP against the official RVC code: python parity.py <clone of Retrieval-based-Voice-Conversion-WebUI>"""
import sys, pathlib, types
import numpy as np, torch, soundfile as sf, soxr
sys.path.insert(0, str(pathlib.Path(__file__).parent)); sys.path.insert(1, sys.argv[1])
import rvcnet, dsp
torch.set_num_threads(3)
from infer.module.models import SynthesizerTrnMs768NSFsid
from infer.rmvpe import RMVPE
from transformers import HubertModel, HubertConfig
x, sr = sf.read(rvcnet.ROOT / "testdata/sources/Antoni.wav", dtype="float32"); x = soxr.resample(x, sr, 16000)[16000:64000]
rep = lambda n, a, b: print(f"{n:32} max |err| {np.abs(np.asarray(a) - np.asarray(b)).max():.2e}   peak {np.abs(np.asarray(b)).max():.3f}")
with torch.no_grad():
    cfg = HubertConfig.from_pretrained(rvcnet.SRC / "hubert_base"); hf = HubertModel(cfg).eval()
    hf.load_state_dict({k: v.float() for k, v in torch.load(rvcnet.SRC / "hubert_base/pytorch_model.bin", weights_only=True).items() if "final_proj" not in k})
    phone = hf(torch.from_numpy(x)[None]).last_hidden_state
    rep("contentvec vs transformers", rvcnet.contentvec()(torch.from_numpy(x)[None]), phone)
    off = RMVPE(str(rvcnet.SRC / "rmvpe.pt"), False, "cpu"); mel = off.extract_mel(x)[0].numpy()
    ours = dsp.log_mel(np.pad(x, 512, mode="reflect")); rep("log mel vs official", ours, mel)
    sal = off.mel2hidden(torch.from_numpy(mel)[None])[0].numpy()
    osal = rvcnet.rmvpe()(torch.from_numpy(dsp.pad32(mel)))[0, :mel.shape[1]].numpy(); rep("rmvpe salience vs official", osal, sal)
    f0 = off.decode(sal.copy()); rep("f0 decode vs official [Hz]", dsp.decode_f0(sal), f0)
    phone = phone.repeat_interleave(2, 1); T = phone.shape[1]; f0 = dsp.fill_unvoiced(f0.astype(np.float32))[:T]; pitch = torch.from_numpy(dsp.coarse(f0))[None]
    f0[50:80] = 0  # exercise both voiced and unvoiced excitation
    for khz, spec in ((48, [12, 10, 2, 2]), (40, [10, 10, 2, 2])):
        ks = [24, 20, 4, 4] if khz == 48 else [16, 16, 4, 4]
        net = SynthesizerTrnMs768NSFsid(1025, 32, 192, 192, 768, 2, 6, 3, 0, "1", [3, 7, 11], [[1, 3, 5]] * 3, spec, 512, ks, 109, 256, khz * 1000, is_half=False)
        del net.enc_q; net.load_state_dict({k: v.float() for k, v in torch.load(rvcnet.SRC / f"f0G{khz}k.pth", weights_only=True)["model"].items()}, strict=False)
        net.eval().remove_weight_norm()
        mine, emb = rvcnet.synth(khz); head, L = 60, 30
        torch.manual_seed(0); o = net.infer(phone, torch.tensor([T]), pitch, torch.from_numpy(f0)[None], torch.tensor([27]), head, L)[0]
        torch.manual_seed(0); nz = torch.randn(1, 192, T - (head - 24)) * 0.66666; torch.rand(1, 1, 1); en = torch.randn(1, L * khz * 10, 1).numpy().ravel()
        src, _ = dsp.excitation(f0[head:head + L], khz * 10, khz * 1000, 0.0, en)
        rep(f"synth {khz}k vs official", mine(phone, pitch, emb[27][None, :, None], nz, torch.from_numpy(src)[None, None], head - 24, 24), o)
