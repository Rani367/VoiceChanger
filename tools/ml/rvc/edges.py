"""What do lookahead, window length and silent padding cost? Error of the text encoder's output (the acoustic latent mean, which is what
the listener gets) against the whole-file run, as % of its variance, by distance from the newest frame. Decides window, text, look, PAD."""
from offline import *
dev = "mps"; cv = rvcnet.contentvec().to(dev); net = rvcnet.synth(48)[0].to(dev); rm = rvcnet.rmvpe().to(dev); t = lambda a: torch.from_numpy(a).to(dev)
SRC = ("Blake", "Darius", "Antoni", "english_with_german_accent", "Butter", "Midlands_Bedfordshire_Dialect"); BINS = [(0, 2), (2, 4), (4, 6), (6, 8), (8, 10), (10, 14), (14, 20)]


@torch.no_grad()
def main(variants):
    E = {v: np.zeros((len(BINS), 2)) for v in variants}
    for s in SRC:
        x = load16(ROOT / f"testdata/sources/{s}.wav"); f = dsp.decode_f0(rm(t(dsp.pad32(dsp.log_mel(np.pad(x, 512, mode="reflect")))))[0].cpu().numpy())
        ph = cv(t(x)[None]).repeat_interleave(2, 1); T = ph.shape[1]; pit = dsp.coarse(f)[:T][None]; M = net.enc_p(ph, t(pit), 0)[0][0]; mu = M.mean(1, keepdim=True)
        for k in range(155, T // 2 - 1, 13):
            memo = {}
            for v in variants:
                win, text, pad, keep = v
                if (win, pad) not in memo:
                    a = x[max(0, 320 * k - 160 * win):320 * k + 80]; memo[win, pad] = cv(t(np.pad(a, (0, 320 * pad)))[None]).repeat_interleave(2, 1)
                n = 2 * k - 2 * max(0, k - win // 2); p = pit[:, 2 * k - text:2 * k]; p = np.concatenate([p, np.ones((1, 2 * max(keep, 0)), np.int64)], 1)  # keep: silent frames the text encoder sees too
                m = net.enc_p(memo[win, pad][:, n - text:n + 2 * keep], t(p[:, :text + 2 * keep].copy()), 0)[0][0][:, :text]; m = torch.nn.functional.pad(m, (0, text - m.shape[1])); r = M[:, 2 * k - text:2 * k]
                for i, (lo, hi) in enumerate(BINS):
                    p, q = m[:, text - hi:text - lo], r[:, text - hi:text - lo]; E[v][i] += [((p - q) ** 2).sum().item(), ((q - mu) ** 2).sum().item()]
    print("window text pad keep | error % at frames behind the newest: " + "  ".join(f"{a}-{b}" for a, b in BINS))
    for v, e in E.items(): print("%6d %4d %3d %4d |" % v, "  ".join(f"{100 * a / b:5.0f}" for a, b in e), flush=True)


main([(200, 200, 0, 0), (200, 200, 10, 0), (200, 200, 10, 1), (200, 200, 10, 3), (200, 200, 10, 9), (200, 200, 10, -1), (150, 150, 10, 3), (300, 300, 10, 3), (200, 150, 10, 3)])
