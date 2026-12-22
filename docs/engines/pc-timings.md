# The live engine on real PC processors

Measured 22 December 2026 on GitHub's Windows machines with `tools/ml/pc/timing.py` (workflow `pc-speed`): the 146 ms
setting (`8_6`) of the fast engine, blocks arriving in real time for 25 s, ONNX Runtime 1.32, random weights, only the networks.
On the M5 random weights take about as long as the real ones, as far as a busy machine could show.

| Processor | cores given | weights | threads | p50 / p95 / p99 ms | front, pitch, content, latent, decoder |
|---|---|---|---|---|---|
| AMD EPYC 9V45 (Zen 5, 2.6 GHz server part) | **1**, two threads | 8-bit | 1 | 98 / 114 / 117 | 4, 7, 25, 12, 49 |
| | | 8-bit | 2 | 97 / 115 / 118 | 4, 7, 25, 12, 49 |
| | | f32 | 1 | 103 / 117 / 120 | 4, 7, 32, 10, 49 |
| Microsoft Cobalt 100 (ARM server part) | **2** | 8-bit | 1 | 229 / 283 / 614 | 15, 20, 48, 17, 128 |
| | | 8-bit | 2 | 145 / 248 / 340 | 9, 12, 31, 13, 80 |

**What follows**

- One core is not enough on any PC. Two threads on one core bring nothing; on two real cores they bring 1.6 times the speed.
- A desktop core runs faster than this server part, so four real cores should need about 30 to 45 ms of the 80 **(estimate)**. That
  is real time, but not beside a game that wants the same cores.
- So on Windows the graphics card comes first and the processor second. Without a usable card: 8-bit weights, one thread per real core up to 4,
  and the 186 ms setting (`12_6`) before anything stutters.
- The decoder is half of the work. Computing it on its own thread beside the rest (a pipeline, 80 ms more delay) is the
  next step down for slow PCs, before giving up.
- Windows on ARM: the plain decoder is slow there. Treat it as unsupported on the processor alone until somebody measures a laptop.
- Never tell a user that their PC is fast enough before the start-up test has run on it.

**Not measured:** any consumer PC, any graphics card, four or more cores.
