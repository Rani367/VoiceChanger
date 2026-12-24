# Architecture

One Rust workspace, first-class on macOS and Windows. Platform code lives only in `vc-audio`, in the
window layer of `vc-ui`, and in `app/src/platform`. Everything else is portable and tested on both.

```text
 mic -> vc-audio -> [ clean-up -> neural voice -> shape -> character -> loudness -> limiter ] -> vc-audio -> virtual mic
                      vc-dsp      vc-voice        vc-dsp   vc-dsp       vc-dsp                          \-> headphones
                                                                      soundboard mixes in after the voice
 vc-core owns the graph, the library, files, takes, settings.   vc-ui draws.   app joins them.
```

| Crate | Owns | Must not know about |
|---|---|---|
| `vc-audio` | devices, clocks, drift, latency | voices, UI |
| `vc-dsp` | signal processing on `&mut [f32]` | threads, files, devices |
| `vc-voice` | voice types, neural engines, voice library data | devices, UI |
| `vc-core` | commands, state, jobs, persistence, the live graph | pixels, windows |
| `vc-ui` | renderer, motion, widgets | audio, voices |
| `app` | screens, windows, tray, hotkeys, packaging | DSP details |

## Rules every crate follows

1. **Never leak the real voice.** Any fault, voice switch, device change, overload or quit gives silence.
   The only path for the original voice is the explicit "Speak as me" control.
2. Audio inside the graph is mono `f32` at 48 kHz, nominal range -1..1, in blocks. No allocation, locks,
   logging or file access in anything called per block after `prepare`/`warm_up`.
3. Every processor reports its latency in samples, and a test proves the number with an impulse or a chirp.
4. Every live parameter change is smoothed (10-30 ms) or crossfaded. No clicks, tested.
5. Loudness is matched: turning any effect on or off changes loudness by at most 0.5 LU.
6. Nothing goes to the network. No accounts, telemetry or downloads at run time. One exception, on Windows: the
   app fetches VB-CABLE from vb-audio.com, only when the user clicks the button that says so.
   Libraries count too. Microsoft's own builds of ONNX Runtime report usage to `mobile.events.data.microsoft.com`.
   `ORT_DISABLE_TELEMETRY=1` stops it (checked: no queue file, no connection) and must be set before the library
   loads, in tools as well. What we ship must be a build without that code: `strings` finds no
   `events.data.microsoft`. The packaging check fails otherwise.
7. Errors are values with a cause and one action that fixes them. No `unwrap` on anything a user can cause.
8. Tests run without a microphone, speakers, a GPU or network, in seconds, on both systems.

9. **No neural network on a real-time thread.** macOS suspends a real-time thread that overruns its budget;
   the judge measured stalls of 8 to 54 seconds. Engines compute on threads of their own at
   user-interactive priority (Windows: above normal, not MMCSS "Pro Audio"). `LiveEngine::process` only hands
   over a block and takes the finished one: it returns in well under a millisecond and never waits. If the
   result is not ready it returns silence and counts a miss, so overload can be noticed and answered with more
   time or a larger block. An engine that is getting ready computes at ordinary priority until the first `process`.
10. Live pitch matching knows only the past: the stored profile of the user if there is one, otherwise the
    running median of the voiced frames heard so far (last 30 s). Never a statistic of a whole file.
11. Clean-up brings speech to about -23 dBFS before it reaches an engine. Both engines were tuned there.
12. An engine is kept ready only for somebody who may press Start: while the window is there or the microphone is open, and for
    three minutes after that. An app that starts hidden builds none. The audio thread only hands its engine over; a job frees
    it, and the input stays closed until that is done.
13. The changed voice is silent unless somebody speaks, whatever "Remove noise" says: an engine makes a voice of every key
    press. `vc_dsp::guard` decides with the time that the engine's delay gives, so it adds none. "Speak as me" and the soundboard
    do not pass through it.

## Contracts

* `vc_audio::Processor`: the live graph implements it. Two output buses are needed (what others hear,
  what I hear), because the soundboard and monitoring have separate volumes. `idle` is called between two blocks and about ten
  times a second while no input is open.
* `vc_voice::LiveEngine` / `FileEngine`: see `crates/vc-voice/src/lib.rs`. `vc-core` uses only these, so
  it is built and tested with `vc_voice::mock`.
* `vc_dsp::Block`: every in-place processor.
* `vc_core::Core`: the UI sends `Command`s, reads an immutable `Arc<State>` snapshot, reads meters from
  atomics, and gets a wake-up call when something changed. The UI never blocks on the core, the core
  never waits for the UI, and audio waits for neither. What only the window or the system knows arrives as a `Fact`, for
  example whether the window is in sight: `vc_ui::app::App::in_sight` tells when it is hidden, minimised or back. A window
  that is only covered counts as seen, because Windows does not tell.

## Product decisions

* Hue is pitch: red for deep voices, violet for high ones, everywhere.
* First run needs only the microphone: read one line, hear it in six voices, pick one. The virtual
  microphone is a separate, skippable step.
* Pitch is matched automatically from the user's median pitch to the voice's. The slider is an offset.
* "Hear myself" is off by default and guarded when sound goes to speakers.
* Bundled voices have invented names and a provenance page. Cloning asks for a consent phrase read live.
  No voices of public figures.
* Exported files carry a "synthetic voice" tag in their metadata.
