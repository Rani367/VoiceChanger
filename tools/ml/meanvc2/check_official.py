"""Compare model.py with the official DiT code (streaming inference and training forward).
usage: uv run --no-sync --with x-transformers==2.2.11 python meanvc2/check_official.py <clone of ASLP-lab/MeanVC2>"""
import sys, json, pathlib
sys.path[:0] = [str(pathlib.Path(__file__).parent), sys.argv[1] + "/runtime"]
import torch
torch.jit.script = lambda f: f  # x-transformers 2.2.11 only uses it as a decorator; torch 2.16 removed it
from safetensors.torch import load_file
from model import load_dit, DiTStep, SRC
from src.dit import DiT as Official
torch.set_num_threads(3); torch.manual_seed(0)
for name in ("120ms", "40ms"):
    off = Official(**json.load(open(SRC / f"config_{name}_40ms.json"))["model"]).eval()
    print(name, off.load_state_dict(load_file(SRC / f"meanvc2_{name}_40ms.safetensors"), strict=False))
    mine = load_dit(name); step = DiTStep(mine); C = mine.chunk; T = C + 4
    spk, N = torch.randn(1, 256), 9
    bn, x0 = torch.randn(1, N * C + 4, 256), torch.randn(1, N * C + 4, 80)
    kv, cache, bias, worst = None, torch.zeros(4, 2, 2, 2 * C, 64), torch.full((2 * C,), -1e9), 0
    with torch.no_grad():
        tk, tv = mine.voice(spk)
        for k in range(N):
            a = b = x0[:, k * C:k * C + T]; c = bn[:, k * C:k * C + T]
            for t, r in ((1.0, 0.5), (0.5, 0.0)):
                t, r = torch.tensor([t]), torch.tensor([r])
                u, nkv = off(a, t, r, cond=c, spks=spk, offset=k * C, is_inference=True, kv_cache=kv)
                w, ncache = step(b, t, r, c, spk, tk, tv, cache, bias)
                worst = max(worst, (u - w).abs().max().item()); a, b = a - 0.5 * u, b - 0.5 * w
            kv, cache = nkv, ncache; bias = torch.cat([bias[C:], torch.zeros(C)])
        t, r = torch.tensor([0.7]), torch.tensor([0.2]); n = 5 * C + 3
        full = off(x0[:, :n], t, r, cond=bn[:, :n], spks=spk)[0]; me = mine.full(x0[:, :n], t, r, bn[:, :n], spk)
        unc = off(x0[:, :n], t, r, cond=bn[:, :n], spks=spk, is_uncondition=True)[0]; mu = mine.full(x0[:, :n], t, r, bn[:, :n], spk, True)
    print(f"{name}: streaming max error {worst:.2e} over {N} chunks x 2 steps, full {(full - me).abs().max():.2e}, unconditional {(unc - mu).abs().max():.2e}, output rms {u.pow(2).mean().sqrt():.2f}")
