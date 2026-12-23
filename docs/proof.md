# What the assembled app does on this Mac

Measured on 23 December 2026, 02:40 to 05:45, and the four rows from "At rest" on until 08:00, on the M5 (10 cores, 32 GB, macOS 27.3) with the real voice engine. **Nobody has listened**: every
statement about quality is an automatic score. The microphone was a recording, and the headphones got digital silence. Other
programs ran all the time, so the load average stands beside every number. No other voice network ran, except where it says so.

## Claims and numbers

| Claim | Number | Load average |
|---|---|---|
| **The way through the app costs no quality** ("Best", 8 recordings x 6 voices, microphone to headphones) | mos 4.38, the engine alone 4.37 (+0.02 ± 0.02); similarity 0.68, alone 0.70; words changed 10.2 %, alone 11.0 % (-0.8 ± 1.1) | 2 to 5 |
| As good as the version the user approved, same 12 files | mos +0.11 ± 0.04, similarity 0.00 ± 0.01, words -1.4 ± 2.5 points | |
| No block missing in these runs | 0 in 10 x 71 s at "Best", 8 in 8 x 71 s at "Balanced" (all while a scorer ran beside it), 0 in 8 x 71 s at "Fastest" | 2 to 6 |
| Delay from the microphone to the headphones, heard in the recordings | "Best" 245 ms, "Balanced" 223 ms, "Fastest" 194 ms. The app says about 20 ms more, because it counts the devices. The last two were measured with 10 ms less spare time than the app now takes | |
| **First of the six voices after the line has been read** | **2.0 to 3.6 s** after the app has noticed the end, which takes 1.1 s of silence; so 3.1 to 4.7 s after the last word | 3 to 6 |
| The same on a new computer (empty cache), two recordings | 2.0 and 3.1 s after the end was noticed, all six after 11.6 and 18.2 s | 10 and 21 |
| Beside eight busy threads / in the worst other run, both with an earlier version of the fix | 4.0 s and 6.7 s after the end was noticed: **over 5 s** | 12 and 6 |
| All six voices | 12.5 to 21 s after the end was noticed | 3 to 6 |
| **Twenty minutes live**, 109 changes of voice in mid-sentence, 36 times muted, 22 times "Speak as me", 27 characters, 20 file conversions beside it for 5 minutes, 8 busy threads for another 5 | **7 of 15,000 blocks missing, no gap** of 10 ms or more in 533 s of loud speech, no step of extra delay needed | 2 to 9 |
| The same for 3 minutes with a new start-up test | 19 blocks missing, 15 of them beside eight busy threads, then one step of 20 ms; no gap | 1 to 5 |
| Muted means digital silence for others | loudest sample 0.000000 in 36 times | |
| The real voice comes through only with "Speak as me" | correlation with the microphone 0.94 then (middle of 14 places), otherwise 0.14 (332 places). The highest, 0.51, comes from equal pitch: its place in time wanders, a real voice would stay at the delay of 244 ms | |
| Memory of the core in these 20 minutes | 665 MB, up to 4.1 GB while natural files are converted, 870 MB a minute later and to the end | |
| Processor, voice on | 50 % of one core while somebody speaks. In silence the same few instructions take 8 % on a busy Mac and 32 % on a quiet one, which runs slower to save power. The measuring program is part of it | 2 to 5 |
| **Start to the first picture** (the packed app, hidden) | 0.15 s; 0.36 s on a computer that has never seen it. The first picture is the empty room, not yet the voices. Until the last review every start but the first took 1.3 s: the measuring script had removed what the start before had left behind | 2 to 4 |
| **At rest, started hidden** (the program with its window, not packed) | 124 MB, 0.01 s of processor time in 30 s; 147 MB after the start-up test of a new computer. Before 23 December, 07:00: 709 and 894 MB, nearly all of it the engine that waits for "Start" | 3 to 6 |
| Three minutes after the window was hidden, voice off (the core alone) | 134 MB instead of 716 MB. An engine is freed within 10 ms | 2 to 5 |
| Start to the first sound, when an engine has to be built for it | 1.16 to 1.25 s (4 times), otherwise 0.27 s. The window has an engine 0.9 s after it is shown again | 2 |
| "Measure again" | 13 s, with new numbers: 61, 62 and 44 % of the time | 2 |
| Size | 636 MB: 409 for files, 212 for live, 22 for the program, 21 for the library | |
| The new app | `out/next/Voice Changer.app` of 06:27: all 24 checks of `check.sh` and `--self-test` passed. Two networks and the library have changed since, so it has to be made again: `check.sh` refuses it now | |

Scores of all three qualities, 48 files each, differences to the engine alone at "Best", file by file:

| | mos | ovrl | similarity | words changed, % | lowest mos |
|---|---|---|---|---|---|
| Engine alone | 4.37 | 3.29 | 0.70 | 11.0 | 4.02 |
| Clean-up, then the engine | 4.38 (+0.01 ± 0.01) | 3.32 (+0.02 ± 0.01) | 0.70 (0.00) | 12.3 (+1.3 ± 0.8) | 4.08 |
| **Whole app, Best** | 4.38 (+0.02 ± 0.02) | 3.32 (+0.03 ± 0.02) | 0.68 (-0.02 ± 0.01) | 10.2 (-0.8 ± 1.1) | 4.10 |
| Whole app, Balanced | 4.40 (+0.03 ± 0.02) | 3.30 (+0.01 ± 0.02) | 0.68 (-0.02 ± 0.01) | 12.1 (+1.0 ± 1.1) | 4.15 |
| Whole app, Fastest | 4.29 (-0.08 ± 0.02) | 3.23 (-0.06 ± 0.02) | 0.68 (-0.02 ± 0.01) | 14.3 (+3.2 ± 1.1) | 3.88 |

So no stage had to be repaired. The one loss, 0.02 of similarity, came from the limit on the pitch (below), and these rows were measured with it. The two hard
recordings, Deepak and Glenn, score 3.72 on average through the app and fail as they always did.

Recordings: Antoni, Andrea, Blake, Butter, Darius, Erick, Midlands, english_with_german_accent. Voices: Granite, Tundra, Mulberry, Prairie, Solstice, Tempo.
Andrea and Erick have no transcript and are left out of the words.

## What was wrong, and is not any more

| Fault | Before | Now |
|---|---|---|
| **Too little spare time after the start-up test.** It measured a quiet computer and added 5 ms. Beside other programs the processor runs slower, and a block takes 44 to 58 ms instead of 34 | 85 of 183 blocks late beside *two* busy threads, 156 beside four; 24 missing in the first two seconds of a run at load 6 | 60 instead of 40 ms: 0 beside two and four, 88 beside eight, until the first step. 20 ms more delay at "Best", 10 at the others |
| **The start-up test could choose four threads per network** instead of one on the matrix unit, for one or two milliseconds | 125 % of a core instead of 50; beside four busy threads 152 of 183 blocks late instead of 7 | more threads must be 30 % faster |
| **Quitting during the start-up test could crash** at the very end, and the next start would have reported it | 1 of 6 quits in the sixth second | 0 of 6: the program ends without the libraries' own cleaning up |
| **The first voice came late** | 8.3 s after the end was noticed, all six 36.5 s; 47.8 s on a new computer, because the start-up test ran at the same time | the engine opens while the line is read, both its threads always have work, and nothing else computes meanwhile |
| **Deep speakers got high voices too low.** The automatic pitch stopped at 14 semitones | Solstice at 163 instead of 240 Hz for a man of 77 Hz; similarity 0.46 to 0.52 | up to 24 semitones: 0.58 to 0.65, naturalness unchanged (+0.01 ± 0.02, 24 files) |

Found by the last review, on 23 December, and fixed with a test for each: `crates/vc-core/tests/attack_last.rs`, `start.rs`, and in `crates/app` `instance.rs`,
`words.rs`, `first.rs` and `places.rs`.

| Fault | Now |
|---|---|
| Three seconds after every start the start-up test reported news without any: the extra delay that the voice needed last time was forgotten, and the engine built again | the same answer changes nothing |
| "Use a lighter quality" chose "Fastest", which is heavier than "Best" on this Mac (62 instead of 44 % of the time) | offered only if there is a lighter one |
| Every start waited a second for the one before; several starts at the same moment could all take over | a lock decides: 0.15 s, and one of five stays |
| A deleted take stayed on the disk until the next start, and `speaker.wav` for good | both are gone when the app closes |
| "Delete everything" could leave the takes if a conversion was just writing, and left the login item | nothing is left |
| A program that ended in the first moments of a recording left an empty folder, reported at every start | removed |
| "Your real voice was not sent", "Others hear silence" and "Others hear nothing" were shown also while somebody spoke as themselves or a sound was playing | true in every case |
| Reasons showed paths and checksums | plain words; the details are in the log |

The original voice was searched for in the output of the real engine by whitened correlation: 60 s live with a change every second or so, two natural files and six voices of the first run. Nothing was
found; a copy at -30 dB would have been found live, and one at -20 dB in every file. With "Speak as me" the peak is up to ten times as high.

Three tests depended on the speed of the computer (`conversions_take_turns`, `many_voices_at_once`, `record_then_hear_it_in_another_voice`) and no longer do.

## Not tested

- **Listening.** No person has heard any of this, and no real microphone, room or headset was used.
- The virtual microphone: our driver is not installed here, so what others hear was taken from the usual output instead.
- A quiet Mac, a full-screen game (see [games.md](games.md)), any other Mac, battery power, and all of Windows. The folder for the PC in `out`
  was made before these changes.
- The packed app was started hidden and only looked at from outside. Its window was not opened, and nobody spoke to it. That hiding a window reaches the core was tried
  with a small one outside of the screen; showing it again and minimising were not. What Windows gives back of the 1.3 GB that an engine takes there was not measured.
- The time to the first voice needs a computer that is not very busy. A line longer than 6.5 s takes longer: every second of speech costs about 0.3 s.
- After quitting within the first seconds of the very first start, the program may take up to 5 s to go.
- "Balanced" and "Fastest" in the 20 minutes, and longer than 20 minutes. Memory grew by 200 MB with the first conversions and then stayed; more conversions later were not tried.
- With the longer spare time only "Best" was scored again, for four speakers; the sound does not depend on it.

## Doing it again

`BURN` is any program that keeps the given number of threads busy. Record `uptime` and `pgrep -fl "prove|speak|convert_live"` before.

```sh
cargo build --release -p voice-changer --example prove --example stages
export PROVE=$PWD/target/release/examples/prove MallocLargeCache=0 ORT_DISABLE_TELEMETRY=1; cd tools/ml
.venv/bin/python proof/scores.py run OUT best Antoni Butter       # 71 s for each recording; then: cut OUT, score.py OUT --json X, diff A.json X
.venv/bin/python proof/first.py LINE.wav OUT                      # the first run
.venv/bin/python proof/soak.py run OUT 20                         # then: read OUT 20
proof/app.sh "../../out/next/Voice Changer.app" SCRATCH           # start, memory and processor of the packed app
```

`examples/prove.rs` plays any script of commands to the whole core. An empty `VC_CACHE` folder is a computer that has not been measured. The scorer takes digital silence for a trait of a voice,
so `cut` adds a noise of one step, as the other sets have.

## A quiet Mac, on battery

23 December 2026, 08:33 to 08:45, the same M5 on battery (96 to 98 %), nothing else working (load average 1.6 to 3.3, counting this test). "Best", whole core in the test tool, one run each.

| Low Power Mode | Start-up test | Load | Blocks missing | Delay | First sound |
|---|---|---|---|---|---|
| off | not yet | 41 % | 0 in 20 s | 284 ms | 1.2 s |
| off | done on mains power | 42 % | 0 in 20 s | 264 ms | 1.1 s |
| on | not yet | 72 % | 0 in 20 s | 285 ms | 2.0 s |
| on | done in Low Power Mode | 73 % | 0 in 18 s | 296 ms | not noted |
| on | **done on mains power** | 75 % | **27 in the first 12 s**, then the run was stopped | 265, then 285 ms | not noted |

- **What was wrong:** a Mac that was measured on mains power has 60 ms to spare, and a block takes about 60 ms in Low Power Mode. So the voice stuttered after somebody
  switched it on, until the app added delay. A Mac measured in Low Power Mode kept 30 ms more delay than it needs once the mode is off.
- **Since then** the app asks the system once a second whether it saves power (`Fact::SavesPower`; Battery Saver on Windows). While it does, the engine has one step more, 20 ms at "Best",
  and the automatic start-up test waits. Tested with simulated engines (`a_computer_that_saves_power` in `crates/vc-core/tests/start.rs`), **not yet with the real one in Low Power Mode**.
