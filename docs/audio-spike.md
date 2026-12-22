# Audio layer spike

Verdict: use it. The Rust module and the virtual microphone pass every test that needs neither a real
microphone nor an installation. Two things are still open: whether macOS loads the driver, and
capture from a real microphone. Both need you (see the end).

Measured on an Apple M5, macOS 27.3, Rust 1.100.1, 22 December 2026, while other jobs kept the
machine at a load of 17 to 31 with 8 GB of swap in use.

## What there is

| Path | Contents |
|---|---|
| `spikes/audio/` | Rust crate `vc-audio`: the reusable audio module, simulator, tests, `vc-audio-tool` |
| `driver/VoiceChangerMic.c` | The virtual microphone (AudioServerPlugIn), plain C |
| `driver/build.sh`, `test.sh` | Build and ad-hoc sign; conformance, fuzzing, stress and sanitizers |
| `driver/install.sh`, `uninstall.sh` | For you to run. Both explain, ask, and accept `--dry-run` |

```
mic IOProc -> capture ring -> worker thread -> playout ring -> resampler -> sink IOProc (virtual mic)
                              (Processor)                  \-> resampler -> monitor IOProc
```

To use the module, implement `Processor` (fixed block in, same size out), create a `Session`, set
routes, call `start()`, and call `tick()` every 20 to 50 ms on a control thread that is not the UI
thread. `latency(slot)` returns the breakdown. `Backend` is the trait the simulator and Core Audio
both implement.

## How it works, where it differs from the research notes

- **Drift is corrected from timestamps, not ring fill.** Audio captured at host time T plays at
  T + delay. Fill level jumps by a whole engine block at a time; timestamps do not.
- **The delay sets itself.** It follows the slowest recent engine block plus a 2 ms margin. One long
  stall makes one gap and does not raise the latency; three within 20 s do. Latency is given back
  during pauses in speech, otherwise by at most 1 ms per second.
- **Own resampler instead of rubato.** The control loop needs the exact read position, any block size
  and jumps. Rubato is more accurate (error -115 to -143 dB against our -87 to -103 dB, 32 taps) at a
  similar cost of 1 to 2 us per 128 frames. Ours is good enough for speech; rubato remains an option.
- **The worker is a real-time thread by default.** See the comparison below.
- **Fail-silent by construction.** Outputs can only read the ring the worker fills after `process`.
  Missing data fades out over 5 ms; NaN becomes 0; a crashed converter means silence and a notice.
- Streams of the unused direction are switched off, so playing to a headset does not open its mic.
- Our own virtual mic is never accepted as input, even when it is the system default.

## Measurements

### Simulated: 10 minutes per case, two outputs each, with drift, jitter and 3 us timestamp noise

The simulated mic has the built-in mic's 30.5 ms of hardware latency; the monitor has 2.7 ms.

| Clocks (mic / monitor) | Engine block, computing time | Total latency, virtual mic | Ring fill | Underruns | Worst residual |
|---|---|---|---|---|---|
| +200 / -200 ppm | 10 ms, 3 to 5 ms | 56.8 ms | 5.5 to 18.5 ms | 0 | -79.9 dBFS |
| -200 / +200 ppm | 40 ms, 15 to 21 ms | 100.7 ms | 6.6 to 50.3 ms | 0 | -78.0 dBFS |
| +50 / -80 ppm, wandering 20 ppm, 44.1 kHz monitor | 20 ms, 6 to 10 ms | 71.1 ms | 5.8 to 29.0 ms | 0 | -77.9 dBFS |

- Reported and true latency differ by at most 49 us. Latency moved by about 0.3 ms over each run.
- "Residual" is what remains after cancelling the test tones; a single lost sample gives more than
  -60 dBFS, which is the limit in the test.
- Start to first sound: 147 ms at most (10 ms block). No allocation happens in an audio callback.
- Also tested: engine stalls, unplug and replug, default changes, rate change, audio server restart,
  20 start/stop rounds, buffers of 15 to 4096 frames, blocks of 64 to 4096, late callbacks, NaN.

**Latency rule:** mic hardware + 3.7 ms input buffer + engine block + slowest computing time + 5 ms
(margin, worst alignment, filter) + 2.7 ms output buffer, plus the converter's own lookahead and
whatever the receiving app adds.

### Real speakers, digital silence only

| Buffer asked | Got | Overloads (2 s each) | Worst callback jitter |
|---|---|---|---|
| 15, 32, 64, 128, 256, 512 | same | 0 | 0.03 to 0.21 ms |

- Time from callback to playback equals buffer + safety offset within 0.1 ms (up to 0.3 ms at 512).
- The speaker clock runs 6 to 8 ppm slow against the host clock.
- The buffer size is per process: another process still read 512 while ours ran at 128.
- 180 rounds of opening and closing two streams: every callback freed once, slowest open 36 ms.
- A private test device was opened on arrival, closed on removal, and the session moved to the
  speakers.

### Full session on the real speaker clock

Synthetic microphone, a processor that burns 30 to 39 % of each block, audio analysed in memory and
zeros sent to the speakers.

| Worker thread | Runs, 10 ms block | Underruns per run | Delay |
|---|---|---|---|
| Real-time | 3 x 15 s | 0, 0, 0 | 24.6 ms, steady |
| Highest normal priority | 3 x 15 s, at the same time as the above | 2, 1, 3 | 26 to 40 ms, moving |

Longer runs with the real-time worker and the final code, blocks of 10, 20 and 40 ms, 5 runs, 272 s:
0 underruns, largest discontinuity in our signal -83 dBFS, drift found within 6 ppm of the truth
(that is the speaker clock's own error). The device reported 2 overloads in that time. An overload can
click at the speaker, and this test cannot hear it. Repeat the run on a quiet machine.

**Memory pressure caused dropouts.** With 8 GB of swap in use, IO callbacks sometimes took 10 to
27 ms, probably because macOS had compressed ring pages that are touched only once per turn. The
rings are now locked in memory. Four paired 40 s runs, same moment, same load:

| Rings | Worst callback per run | Overloads |
|---|---|---|
| not locked | 9.8, 1.4, 26.7, 15.9 ms | 8 |
| locked | 0.02, 0.39, 0.56, 0.02 ms | 2 |

The locked session's two overloads came with callbacks that started 5 and 11 ms late. The unlocked
session next to it stalled in the same runs, which may be the cause.

Two sessions at once with two busy real-time workers gave 1 and 2 underruns in 35 s, and once a burst
of 11 overloads with 1 underrun each (both before the rings were locked). Run one session per Mac.

### Driver, loaded in a test process

- Loads through CFPlugIn as the audio server's host does; signature check passes with the host's flags.
- 138,408 property checks, then 400,000 rounds of random properties, sizes, qualifiers and pointers
  against buffers that end at an unmapped page: no failure.
- Loopback paced in real time, one sender and three mic clients with 64, 480 and 4096 frames: every
  frame exact, none silent, none wrong.
- Racing at full speed against property fuzzing and start/stop: over 580 million frames exact, 0 wrong.
- Clean under the address, undefined-behaviour and thread sanitizers and the static analyzer.
- The tests can fail: six deliberate faults in the driver were all caught, as were four in the Rust
  ring's memory ordering.

The driver itself adds no latency. The sink's and the receiving app's buffers do.

## Pitfalls

- Inference libraries bring their own threads, which do not inherit the worker's priority. Run ONNX
  Runtime with one intra-op thread, or measure again.
- The real-time worker may wait for the GPU or Neural Engine, but must not burn a core for more than
  half of a block.
- Memory pressure from models hurts audio. Keep other buffers used by IO threads small and hot, or
  lock them as `ring.rs` does.
- Do warm-up inference before `start()`; the first slow blocks would otherwise set the delay.
- `Processor` input and output have the same length and rate. A model with other rates must convert
  inside and report its delay in `latency_frames`.
- The HAL sends notifications to the main run loop by default. The backend asks for its own thread.
- An `Info.plist` with the driver's bundle id next to an executable breaks CFPlugIn loading.
- The device UIDs `dev.voicechanger.audio.mic` and `.sink` are frozen: other apps store them.
- Any process that knows the sink's UID can play into it. macOS offers no way to prevent that.

## Not tested

- Loading by macOS's audio server. Reports conflict on whether ad-hoc signed drivers load.
- Capture from any real microphone (not allowed in this spike) and the permission prompt.
- The administrator steps of the install scripts. The scripts passed 29 checks in a scratch folder.
- Changing the system default device or sample rate on real hardware (simulated only).
- Bluetooth, USB, external displays, sleep and wake, Discord, Zoom.
- Real computing on GPU or Neural Engine inside the real-time worker.

## What you need to do

1. Finish calls and recordings: all sound stops for a few seconds.
2. `cd driver && ./install.sh`. It shows what it will do, then asks for your password.
3. `cd spikes/audio && cargo run --release --bin vc-audio-tool vmic`. macOS asks for microphone access
   for your terminal. The command plays numbered samples into the hidden sink and checks that the same
   numbers come out of "Voice Changer Mic".
4. If the microphone does not appear, restart the Mac once and look again. `./uninstall.sh` removes it.

If macOS refuses the driver, the fallback is the official BlackHole 2ch package; the session only
needs its UID as the route of the virtual mic slot.

## Running the tests

```
cd spikes/audio
cargo test --release                                        # about 6 s
RUSTFLAGS="--cfg loom" cargo test --release --lib ring      # all thread interleavings of the ring
cargo run --release --bin vc-audio-tool session 20          # real speaker clock, silent
cd ../../driver
./test.sh                                                   # about 30 s
test/scripts.sh "$(mktemp -d)"
```
