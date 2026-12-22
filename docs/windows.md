# Windows plan

How Windows becomes a first-class platform next to macOS: virtual microphone, testing without a PC,
inference, app integration, and what cannot be equal. Written 22 December 2026.

**This is the plan as it was written, before anything had run on Windows.** What runs there now is in [platform.md](platform.md),
and what a PC has to show in [windows-first-hour.md](windows-first-hour.md). It was reading and writing only. The interface and the audio
backend for Windows have their own documents and are covered here only where they touch these topics.

How to read the claims:

- A link means I read that page, or the source code of that exact version.
- **(estimate)** and **(inferred)** mark my own reasoning. Measure before relying on it.
- **(excerpt)** means I saw the statement only in a search result and did not open the page, or it refused to open.
- Microsoft Learn pages and source files were read as they are. Some other pages came through a tool that
  summarises, so check the wording before quoting them.

## Decisions

| Topic | Do this | Not this |
|---|---|---|
| Virtual mic, personal use | VB-CABLE Pack46, installed by you from the app | A driver of our own: it needs Secure Boot off |
| Virtual mic, distribution later | VB-CABLE stays. Our own driver only once a registered business or a signing programme stands behind it | Test-signed or self-signed drivers |
| Inference | `ort` rc.15, CPU by default, DirectML when a start-up measurement says so | Windows ML, CUDA and WebGPU in version 1 |
| Models | About 5 GFLOP per 100 ms of audio for the default voice engine **(estimate)** | An RVC-class model as the only engine |
| Testing | GitHub Actions on x64 and ARM64: tests, WARP screenshots, VB-CABLE loopback | Wine |
| Installer now | Inno Setup, per user, unsigned, plus a portable zip | MSIX |
| Installer later | Velopack or the Microsoft Store, signed | An EV certificate for the app |
| Hotkeys | `global-hotkey`, with raw input as an opt-in for stubborn games | Low-level keyboard hooks, injection, in-game overlays |

**A real PC is still required once.** Nothing on this Mac or in CI can show real latency, 120 Hz and faster
motion, GPU inference on common hardware, or behaviour inside games. See "First hour on a real PC".

## 1. Virtual microphone

### There is no driver-free way

- I found no Microsoft API that creates a microphone without a driver. The newest audio driver framework, ACX,
  is [kernel mode only](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/acx-audio-class-extensions-overview).
- Microsoft's new open-source low-latency audio driver is for USB interfaces and
  [has no public release yet](https://github.com/microsoft/low-latency-audio). The driver-free loopback that
  arrived in Windows in 2026 is [for MIDI](https://blogs.windows.com/windowsexperience/2026/02/17/making-music-with-midi-just-got-a-real-boost-in-windows-11/),
  not audio (excerpt).

### Options

| Option | Works with Secure Boot | Cost | Verdict |
|---|---|---|---|
| **VB-CABLE Pack46** (Nov 2026), x64 and ARM64 | Yes: its Windows 10/11 driver is [described as attestation signed](https://github.com/LABSN/sound-ci-helpers/blob/v1.0.5/windows/setup_sound.ps1) | Donationware | **Use it** |
| [AudioRoute](https://www.kvraudio.com/news/arvital-audio-updates-audioroute-to-v1-1-0---adds-native-windows-on-arm-support-and-a-windows-virtual-input-device-68044), x64 and ARM64 | Yes, attestation signed | EUR 29 | Works as a routing target, no reason to prefer it |
| [Virtual-Audio-Driver](https://github.com/VirtualDrivers/Virtual-Audio-Driver), open source | Its page asks for test signing | Free | No |
| Steam's streaming microphone | Yes **(inferred)** | Free | Steam [no longer installs it by default](https://steamcommunity.com/groups/homestream/discussions/0/595146853490654320) (excerpt). Accept it if found, never rely on it |
| Our own driver from Microsoft's samples | Only after signing by Microsoft | See below | Later, if at all |
| Emulated USB microphone through [usbip-win2](https://github.com/vadimgrn/usbip-win2/releases), whose drivers Microsoft signed | Yes | Free | Interesting experiment: our own device name without writing a driver. But its July 2026 release carried a crash warning, and the delay is unknown |

What others do: Voicemod ships its own driver (`mvvad.inf`), and
[Microsoft once revoked it in Insider builds](https://support.voicemod.net/hc/en-us/articles/5008599085586-Voicemod-Virtual-Audio-Device-warning)
(excerpt), which shows the upkeep. NVIDIA Broadcast also
[creates its own virtual devices](https://www.nvidia.com/en-us/geforce/guides/broadcast-app-setup-guide/) (excerpt).
OBS has no virtual microphone on Windows; its users route to VB-CABLE (excerpt, forum). w-okada v3
[sends to a virtual device you provide](https://github.com/w-okada/voice-changer/blob/v.3/README_en.md).

### VB-CABLE facts

- [Licence](https://vb-audio.com/Services/licensing.htm): free to use, payment expected if you find it useful,
  required for professional use. It may be shipped unchanged inside another installer, even silently, if users can
  see that it is VB-Audio's donationware and where it comes from. The A+B and C+D packs may not be bundled.
- [Install](https://vb-audio.com/Cable/VBCABLE_ReferenceManual.pdf): run `VBCABLE_Setup_x64.exe` as administrator,
  then restart. The same program removes it. Windows may make the new cable the default speaker and microphone.
- It converts any format from 44.1 to 192 kHz; the default is 48 kHz stereo.
- Its delay depends on the programs around it: the manual says it needs three buffers and that the internal pipe
  holds 7168 samples, 149 ms at 48 kHz, unless lowered in its control panel. With 10 ms buffers that means
  about 30 ms **(inferred)**. Our macOS driver adds none. Measure this first on a real PC.
- Silent install switches (`-i -h`) circulate, but VB-Audio does not document them and its developer says a driver
  cannot be installed without consent (excerpt). Do not depend on them.

### What the app must do

1. **Detect** by the adapter name, which users cannot change: `PKEY_DeviceInterface_FriendlyName` contains
   `VB-Audio Virtual Cable`. Take the playback end as our output and the recording end as "the microphone".
   Prefer the speaker-type playback end; Pack46 also has a second, 16-channel one. Store endpoint IDs, not names.
2. **Refuse** its recording end as our input. That would be a loop.
3. **Install** only from a button, never from our installer: explain, name VB-Audio, open the official page or
   download the official zip, check its signature, start its setup with an administrator prompt.
4. **Watch** for the new endpoints. If they do not appear, offer a restart. CI scripts avoid the restart by
   restarting the audio services; do not do that to a user in a call.
5. **Remember** the default devices from before and compare afterwards. If Windows switched them, say so and open
   `ms-settings:sound`. There is no public call to set the default device **(background knowledge)**.
6. **Name it** as other apps show it: "choose *CABLE Output (VB-Audio Virtual Cable)*". Microsoft says
   [apps should not write endpoint names](https://learn.microsoft.com/en-us/windows/win32/coreaudio/device-properties).
   The user can rename it by hand; `ms-settings:sound-properties?endpointId=...` opens the right page.

### A driver of our own

The code is the easy part. Microsoft's [samples](https://github.com/microsoft/Windows-driver-samples/tree/main/audio)
(simpleaudiosample, sysvad, Acx; MS-PL) need a loopback added between speaker and microphone **(inferred)**.
GitHub's ARM64 image lists the Windows Driver Kit; the x64 one lists only its Visual Studio extension. Signing is
the hard part:

| Way | What it takes | Effect on a gaming PC |
|---|---|---|
| [Test signing](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/the-testsigning-boot-configuration-option) | Free. Secure Boot off, a boot setting, a restart, a "Test Mode" watermark | Riot says [Vanguard may refuse to run](https://support.riotgames.com/riot/security/restore-windows-security-to-normal-state). BattlEye [does not support it](https://www.epicgames.com/help/technical-support-c-36624475/c-Trending_0/failed-to-initialize-battleye-service-windows-test-signing-mode-not-supported-error-a17144167) (excerpt). Battlefield 6 needs Secure Boot (excerpt) |
| [Attestation](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/driver-signing-offerings) | An EV certificate and a [Hardware Developer Program](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/hardware-program-register) account with company details, a legal contact and a questionnaire | None: loads on normal Windows 10 and 11, not on Windows Server |
| Full certification (WHCP) | The above plus the Hardware Lab Kit test run | None. The only way with a clear future |
| [OSSign](https://github.com/OSSign) | Free signing for open-source projects; has produced attestation-signed drivers. You apply, they decide | As attestation |

- EV certificates start at [$400 a year according to Microsoft](https://learn.microsoft.com/windows/apps/package-and-deploy/code-signing-options);
  resellers advertise from about $290 (excerpt). One seller offers EV to sole proprietors (excerpt). I did not
  verify that Microsoft accepts such an account.
- Microsoft now describes attestation as being for testing, although Windows still trusts it. Since April 2026
  Windows also [stops trusting old cross-signed drivers](https://techcommunity.microsoft.com/blog/windows-itpro-blog/advancing-windows-driver-security-removing-trust-for-the-cross-signed-driver-pro/4504818);
  that page does not mention attestation. The direction is stricter.
- I found no official statement from any anti-cheat vendor about VB-CABLE or voice changers. Vendor blogs
  contradict each other. A driver signed by Microsoft is the lowest-risk choice **(inferred)**.

## 2. Testing without a PC

| Method | What it can prove | What it cannot | Status |
|---|---|---|---|
| `cargo check --target x86_64-pc-windows-msvc` | Types and API signatures | Linking, C code, behaviour | Works here. Use it on every change |
| [cargo-xwin](https://github.com/rust-cross/cargo-xwin) 0.25 | A linked `.exe` from this Mac | Behaviour | Not installed. Licence question below |
| llvm-mingw | The same without Microsoft's SDK. w-okada v3 packages its Windows build this way | Behaviour. Cannot link pyke's MSVC build of ONNX Runtime **(inferred)** | Not tried |
| Wine | Start-up, files, registry | Audio timing, Direct3D 12, window effects, drivers | [11.23](https://github.com/wine-mirror/wine/blob/wine-11.23/ANNOUNCE.md) is the first release with ARM64 macOS support. Not worth the time |
| Windows 11 ARM virtual machine | Installer, prompts, tray, scaling, hotkeys, microphone settings, VB-CABLE with real apps | Smoothness, latency, GPU, anti-cheat. Parallels stops at [DirectX 11.1](https://kb.parallels.com/en/129497), so our Direct3D 12 renderer would run in software **(inferred)** | Best manual test. Your decision: it needs a licence, about 8 GB of memory **(estimate)** and a quiet Mac |
| GitHub Actions | Build, tests, installer, software-rendered screenshots, a real loopback through VB-CABLE | Latency, smoothness, common GPUs | **Do this first**. Draft: `docs/windows-ci.yml.draft` |

**cargo-xwin licence.** Using it means accepting Microsoft's terms for the SDK and build tools. Excerpts of the
SDK terms allow developing programs that run on Windows and name no forbidden host. The build tools terms
[tie use to a Visual Studio licence](https://devblogs.microsoft.com/cppblog/updates-to-visual-studio-build-tools-license-for-c-and-cpp-open-source-projects/)
(excerpt), with an exception for building open-source dependencies. I could not read the current full text. CI
runners avoid the question, so skip cargo-xwin unless waiting for CI becomes a problem.

**Virtual machine note.** ARM Windows runs x64 programs, [including AVX2](https://techcommunity.microsoft.com/blog/windowsosplatform/windows-on-arm-runs-more-apps-and-games-with-new-prism-update/4475631)
(excerpt), so one VM can test both builds of the app. Drivers must be ARM64; VB-CABLE has one.

### GitHub Actions facts

- [Images](https://github.com/actions/runner-images): `windows-2025` (Server 2025, build 26100) and `windows-11-arm`
  (Windows 11, build 26200). Both have Rust 1.100.1, Inno Setup 6.7.1 and Visual Studio 2026.
- [Machines](https://docs.github.com/en/actions/reference/runners/github-hosted-runners): 2 cores and 8 GB for private
  repositories, 4 cores and 16 GB for public ones. Public repositories are free.
- [Price](https://docs.github.com/en/billing/reference/actions-runner-pricing) for private ones: $0.010 per minute for
  both Windows types, $0.062 for macOS. The free plan
  [includes $12 a month](https://docs.github.com/en/billing/concepts/product-billing/github-actions), which is
  1,200 Windows minutes. Run macOS tests on this Mac.
- No GPU. Direct3D 12 falls back to WARP, Microsoft's
  [conformant software renderer](https://learn.microsoft.com/en-us/windows/win32/direct3darticles/directx-warp). wgpu tests
  its own Direct3D 12 backend this way. Ask wgpu for `force_fallback_adapter: true` and render to a texture.
- wgpu's CI notes that a runner working as a service, in session 0, cannot open a swapchain. The draft prints the
  session number. Offscreen rendering is not affected.
- A runner with a Tesla T4 costs $0.102 per minute. Ten minutes are enough for a first real Direct3D 12 and
  DirectML run. The draft has a manual job for it.
- **Audio works, at least for output.** The [LABSN action](https://github.com/LABSN/sound-ci-helpers) installs VB-CABLE
  Pack46, and its tests of 30 November passed on `windows-2025`, `windows-2022` and `windows-11-arm`. They check
  playback devices only. Whether *recording* is allowed there is unverified and is the first thing our draft shows.

The draft builds, lints and tests on both architectures, lists the DLLs each program needs, draws every screen
through WARP, runs the loopback and tries install, self-test and uninstall. It has never run. It needs:
a repository (your decision), a `shots` example in `vc-ui`, `vc-audio-tool vmic` on Windows, a `--self-test`
switch in the app and `packaging/windows/setup.iss`.

### First hour on a real PC

1. Start the app: no console flash, sharp text, no stutter at the monitor's full rate. Move it between two
   monitors with different scaling.
2. Install VB-CABLE from the app. Is a restart needed? Did the default devices change?
3. `vc-audio-tool vmic 10`: read the delay of the cable. Lower its pipe size and repeat.
4. Talk through Discord for ten minutes with a game in front: dropouts, delay, hotkeys in and out of the game.
5. Let the engine measurement run. Note CPU, DirectML and the chosen mode.
6. Uninstall. Look for leftovers in the app folder, `HKCU` and the autostart list.

## 3. Inference

### What `ort` 2.0.0-rc.15 offers on Windows

Read in the crate's source. All builds contain ONNX Runtime 1.31.

| Target | Prebuilt feature sets |
|---|---|
| x64 | `directml` / `webgpu` / `openvino` / `nvrtx,directml` / `cuda13,tensorrt,nvrtx,directml` |
| ARM64 | `directml` |

- Use `features = ["directml"]` on Windows. Every pyke Windows build links DirectML anyway, and Microsoft's own
  DirectML package [stopped at 1.24.4](https://www.nuget.org/packages/Microsoft.ML.OnnxRuntime.DirectML) while ONNX
  Runtime is at 1.32. So this crate is the easiest source of a current runtime with DirectML.
- **Same trap as on macOS:** each session asks for the "most efficient" device by default. Always call
  `.with_auto_device(AutoDevicePolicy::PreferCPU)` and add DirectML explicitly.
- DirectML needs `with_memory_pattern(false)` and sequential execution, allows
  [one caller at a time per session](https://onnxruntime.ai/docs/execution-providers/DirectML-ExecutionProvider.html),
  prefers fixed shapes, and supports operator sets up to 20. The models here use 17 and 18, so they qualify.
- Windows 10 may need a newer `DirectML.dll` beside the program;
  [w-okada v3 reports this](https://github.com/w-okada/voice-changer/blob/v.3/README_en.md), and that Windows 11 does not.
- Fallback if pyke's server refuses a build: Microsoft's `onnxruntime-win-x64-1.31.0.zip` or `-arm64-` with
  `load-dynamic`. I expect it to be CPU only.
- Whether the prebuilt library needs the VC++ runtime DLLs is unknown. The CI draft prints it. If it does, ship them
  beside the program. An older `msvcp140.dll` found first crashes ONNX Runtime (excerpt, several reports).

### How fast are PCs?

**No published ONNX Runtime timing exists for our models on any laptop.** What there is:

| Machine, full RVC v2 with RMVPE, one 80 ms block | Median | 99th percentile |
|---|---|---|
| Ryzen 9 7900X, CPU, ONNX Runtime (w-okada v1) | 110.0 ms | 159.9 ms |
| Ryzen 9 7900X, CPU, hand-written engine (v3) | 30.1 ms | 32.1 ms |
| Core i9-14900KF limited to 4 cores, CPU (v3, Linux) | 43.4 ms | 51.6 ms |
| Radeon RX 7900 XTX, ONNX Runtime + DirectML (v1) | 54.6 ms | 73.8 ms |
| Radeon RX 7900 XTX, hand-written DirectML (v3) | 11.2 ms | 12.4 ms |
| MacBook Air M1, Metal (v3) | 42.5 ms | 46.6 ms |

Source: [w-okada v3](https://github.com/w-okada/voice-changer/blob/v.3/README_en.md), measured by its author, 30 s each.
A plain ONNX pipeline was four to five times slower than a tuned one, and missed real time on a fast desktop CPU.

Why the M5 misleads us:

- Apple chips have a matrix unit that ordinary PC processors lack. One M4 core reached
  [1,825 GFLOPS](https://scalable.uni-jena.de/opt/sme/gemm.html) (excerpt) in matrix multiplication. One PC core with
  AVX2 peaks near 32 operations per cycle, about 130 GFLOPS at 4 GHz **(estimate)**.
- Our own floor on this M5 was 33 ms for 24 GFLOP, about 730 GFLOPS. Four AVX2 cores at half of their peak give
  about 260. So expect the smallest supported PC to need **about three times the M5's time, on four threads**
  **(estimate)**.
- General speed differs less: PassMark single thread is
  [5,782 for the M5 and 3,634 to 4,008](https://www.cpubenchmark.net/compare/6981vs6281vs6488vs6493vs6397/Apple-M5-10--vs-Intel-Ultra-7-258V-vs-Intel-Ultra-7-255U-vs-AMD-Ryzen-7-250-vs-AMD-Ryzen-AI-7-350)
  for current Intel and AMD laptop chips.

What follows for models **(estimate)**:

- Budget: half of a 100 ms block, on four modest cores, in the worst case. That is about 5 to 8 GFLOP per block.
  The RVC configuration we costed needs 24, so it needs a GPU on most laptops.
- A streaming model with 100M parameters costs about 0.2 GFLOP per frame and pass: 1 GFLOP for five frames. It fits,
  as long as sampling steps and guidance passes do not multiply it beyond the budget.
- Run all frames of a block in one pass. 100M parameters are 400 MB of weights; reading them once per frame, 50 times
  a second, is 20 GB/s of memory traffic that games also want.

**AVX-512 and VNNI:** do not require them. [Steam's November survey](https://store.steampowered.com/hwsurvey/) shows AVX2
on 95.3 % of machines, AVX-512 on 24.6 %. ONNX Runtime picks its kernels at run time **(background knowledge)**. VNNI
only helps 8-bit models, and those need a listening test first.

### Which accelerator

| Choice | State | Verdict |
|---|---|---|
| **DirectML** | [Maintenance only](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/webgpu-ep): fixes, no new work. Runs on any DirectX 12 GPU | **Version 1.** One build for NVIDIA, AMD, Intel and ARM |
| [Windows ML](https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/supported-execution-providers) | Microsoft's successor. Downloads vendor providers, needs Windows 11 24H2 for them | Next step. The models stay the same |
| CUDA, TensorRT | Fast, but the GPU download is 310 to 390 MB and helps one vendor. TensorRT for RTX needs an RTX 30 or newer | No, unless your PC has such a card and DirectML disappoints |
| WebGPU | Microsoft advises it only for special cases and not for performance-critical work | No |
| NPU | Different provider and model preparation per vendor | No |

A tuned Direct3D 12 engine like w-okada's is the real performance answer if RVC-class voices matter on Windows. It is
MIT licensed C++ with a Rust wrapper. Compare against it before optimising our own.

### Choosing at run time

1. No AVX2 (x64): offer the effects without neural voices, and say why.
2. Start on the CPU. Threads: a quarter of the performance cores, between 1 and 4.
3. In the background, run the real model for 40 blocks **paced at the real block length**, first on the CPU, then on
   each hardware GPU. Tight loops lie: on the M5 the same GPU call took 4 ms or 16 ms depending on the gaps.
4. CPU 95th percentile below 35 % of the block: stay on the CPU, which leaves the GPU to games and our animation.
   Otherwise the GPU, if its 95th percentile is below 50 %. Otherwise the CPU below 50 %. Otherwise the next longer
   block, and tell the user the delay.
5. Store the result with processor, GPU, driver version, app version and model. Measure again when one changes.
6. While live, three late blocks in 20 s mean one step up in block length and a short message. Do not switch devices
   in the middle of speech.

### Minimum PC (estimate, confirm on hardware)

| | Minimum: small streaming voices | Recommended: every voice |
|---|---|---|
| Windows | 11, version 24H2, x64 or ARM64 | same |
| CPU | AVX2 and 4 fast cores: Core i5 11th generation, Ryzen 5 5600U, Snapdragon X | 6 or more fast cores: Core Ultra 200, Ryzen 7 7840 or newer |
| Memory | 8 GB | 16 GB |
| GPU | Any with DirectX 12, for the interface | GTX 1660, RX 6600, Arc 140V or better |

Windows 10 still has 20 % of Steam. Do not block it, but do not promise it: no test covers it.

### Threads

- Windows lowers the [quality of service](https://learn.microsoft.com/en-us/windows/win32/procthread/quality-of-service) of
  processes whose window is minimised or covered, and may then
  [ignore precise timers](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setprocessinformation).
  A voice changer behind a game is exactly that. Playing audio exempts a process, but ask explicitly: while live, call
  `SetProcessInformation(ProcessPowerThrottling)` with the control mask set and the state mask zero, for execution
  speed and for timer resolution. The macOS counterpart is an activity that prevents App Nap.
- Audio threads join the [MMCSS](https://learn.microsoft.com/en-us/windows/win32/procthread/multimedia-class-scheduler-service)
  task "Pro Audio". Inference threads should not: MMCSS drops threads that use up their share. Give them the highest
  normal priority **(inferred)**.

## 4. App integration

### Crates that serve both systems

Versions from crates.io on 22 December 2026. The whole set resolves together for macOS ARM64, Windows x64 and Windows
ARM64. It was **not compiled**. "Read" means I read the Windows code of that version.

| Need | Crate | Notes |
|---|---|---|
| Hotkeys | `global-hotkey` 0.11.0 | Read. `RegisterHotKey`; detects release by checking the key every 10 ms, so hold-to-talk works |
| Tray, menu bar icon | `tray-icon` 0.28.0, `muda` 0.22.3 | Create on the main thread on both. Windows hides new icons in the overflow; tell the user once |
| Autostart | `auto-launch` 0.6.1 | Read. Set `WindowsEnableMode::CurrentUser`; the default tries the whole machine first. On macOS choose its `SMAppService` mode |
| Single instance | `interprocess` 2.4.11 | About 60 lines of ours: the second start hands its files to the first and exits. `single-instance` 0.3.3 dates from 2021 and can only say yes or no |
| File dialogs | `rfd` 0.18.0 | |
| Folders | `dirs` 7.0.0 | Read (readme) |
| Links, settings pages | `opener` 0.9.0 | |
| Crash dumps | `crash-handler` 0.8.1, `minidumper` 0.11.0 | A second process writes the dump |
| Window, scaling | `winit` 0.30.13 (already in `vc-ui`) | Read. Switches on per-monitor scaling v2 itself |
| Icon, version, manifest | `winresource` 0.1.34 | Build step for Windows only |
| Registry | `windows-registry` 0.101.0 | Windows only |

All are under MIT, Apache-2.0 or 0BSD, which fits the project's GPL-3.0-or-later.

### Global hotkeys and games

- Default: `global-hotkey`. No special rights, nothing in the game's process. F12 is reserved and one key
  combination belongs to one program, so show conflicts
  ([documentation](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey)).
- A game may switch such hotkeys off for itself (`RIDEV_NOHOTKEYS`). Raw input with `RIDEV_INPUTSINK` still
  [receives keys in the background](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-rawinputdevice).
  Offer it as "Works in more games", off by default. It also allows single keys and mouse buttons.
- Games running as administrator can hide keys from normal programs. Discord installs a
  [helper with administrator rights](https://support.discord.com/hc/en-us/articles/34853435033367-Discord-System-Helper)
  for this (excerpt). We should not. Explain it instead.
- Avoid low-level keyboard hooks. Microsoft
  [recommends raw input instead in most cases](https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelkeyboardproc) (excerpt),
  and a hook looks more like cheating software **(inferred)**. Reading memory, injecting code or drawing over the game
  is out of the question.
- Ship defaults as Ctrl+Alt on Windows and Control+Option on macOS: the same physical keys.

### Microphone permission

- Today one Windows switch covers all desktop programs. Link: `ms-settings:privacy-microphone`
  ([documented](https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-settings)).
- Coming: Windows Insiders already get
  [a prompt per desktop program](https://techcommunity.microsoft.com/blog/windows-itpro-blog/giving-you-more-control-over-camera-microphone-and-location/4559374).
  Newly installed programs are asked on first use, and unsigned ones are labelled "Unsigned". No release date found.
- So use the macOS flow on both: open the microphone only from a button, explain before, and treat both an
  access-denied error (`0x80070005`) and 1.5 s of digital silence as "blocked". What Windows really returns when
  access is denied is untested.

### Files, logs, file types

| | macOS | Windows |
|---|---|---|
| Settings, presets | `~/Library/Application Support/Voice Changer` | `%APPDATA%\Voice Changer` |
| Models, caches | same folder, `models` | `%LOCALAPPDATA%\Voice Changer\models`. Never the roaming folder, which some networks copy at sign-in |
| Recordings | `~/Music/Voice Changer` | `%USERPROFILE%\Music\Voice Changer` |
| Logs, dumps | `~/Library/Logs/Voice Changer` | `%LOCALAPPDATA%\Voice Changer\logs` |
| Opening files | `CFBundleDocumentTypes` plus `application:openURLs:` | `HKCU\Software\Classes` written by the installer; the path arrives as an argument |

Own only our preset type. For audio files appear under "Open with" and never become the default. Logs stay on the
machine; "Save report" makes a zip. If the app crashes, its audio streams end and the cable carries silence
**(inferred)**, which keeps the rule that the real voice never leaks.

### Packaging

**Now: Inno Setup 6.7.1, per user, plus a zip.** `PrivilegesRequired=lowest`
[installs without an administrator prompt](https://jrsoftware.org/ishelp/topic_setup_privilegesrequired.htm). It handles
file types, shortcuts and removal, and it is already on the CI machines.

What you will see with an unsigned build:

- SmartScreen shows "Windows protected your PC"; choose More info, then Run anyway. Every new version
  [starts at zero reputation](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation).
- **Smart App Control, if it is on, blocks unsigned programs, and there is no exception per program** (the second half
  is an excerpt). It can only be switched off as a whole. Since spring 2026 it can reportedly be switched on again
  without reinstalling Windows. That is your decision; the app should only explain it.

**Later, for other people**, in this order:

1. Microsoft Store as MSIX: free, [signed by Microsoft, no warnings](https://learn.microsoft.com/windows/apps/package-and-deploy/code-signing-options).
   Our Inno installer would have to be signed by us instead. Check the GPL and the VB-CABLE step against the Store rules first.
2. [Velopack](https://docs.velopack.io/) with automatic updates on both systems. It can
   [build Windows packages on a Mac](https://docs.velopack.io/packaging/cross-compiling) and needs the .NET SDK. Sign with
   Azure Artifact Signing, $9.99 a month: individuals only in the USA and Canada, organisations also in the EU and UK.
   SignPath Foundation is free for accepted open-source projects.
3. Do not buy an EV certificate for the app. Since 2024 it no longer avoids the warning.

MSIX for personal use is a detour: unsigned packages
[need an administrator PowerShell command](https://learn.microsoft.com/en-us/windows/msix/package/unsigned-package).

**Uninstalling cleanly:** remove program files, shortcuts, our `HKCU` keys and the autostart entry. Ask, with "keep" as
the default, about voices, settings and recordings. VB-CABLE stays unless the user ticks a box, because other programs
may use it; then start its own setup, which removes it and wants a restart.

## 5. Parity

| Feature | macOS | Windows | Equal? |
|---|---|---|---|
| Interface | `vc-ui`: wgpu on Metal | `vc-ui`: wgpu on Direct3D 12 | Yes by design. Motion on Windows is unproven until seen on a PC |
| Window look | Same drawing, traffic lights left | Same drawing, buttons right, snap layouts | Yes; buttons follow each system |
| Audio input and output | Core Audio callbacks | WASAPI, small shared buffers if the driver offers them | Nearly. Many PC drivers stay at 10 ms, which is [the driver's choice](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/low-latency-audio) |
| Virtual microphone | Our driver, "Voice Changer Mic" | VB-CABLE, "CABLE Output" | **No**: name, delay, and a visible playback end |
| Installing it | Administrator password, sound pauses | Third-party setup, administrator prompt, often a restart | **No** |
| Voice engine | `ort` on the CPU, Metal as an option | `ort` on the CPU, DirectML as an option | Same code and voices. Speed depends on the PC |
| Delay | One known machine | Measured per PC and shown | **No single number.** Same display and rules on both |
| Never leak the real voice | Fail silent | Fail silent | Yes |
| First take, voices, soundboard, studio, clones, presets | Shared code | Shared code | Yes |
| Global hotkeys | System hotkeys, no extra permission **(inferred from the crate)** | `RegisterHotKey`, raw input as an option | Nearly. Games running as administrator can block them |
| Tray | Menu bar, always visible | Notification area, hidden at first | Nearly |
| Microphone permission | Prompt per app | One switch today, prompt per app later | Same screens in our app |
| Autostart, off by default | Login item | `HKCU` Run entry | Yes |
| Single instance, opening files | System plus our socket | Our socket | Yes |
| Crash reports, local only | Yes | Yes | Yes |
| Installer without warnings | Fine on this Mac; others need notarization | Warning until signed and known | Same problem on both |
| Uninstall | Script removes app and driver | Installer removes the app, VB-CABLE separately | Nearly |
| Accessibility | VoiceOver through AccessKit | Narrator through AccessKit | Yes by design, untested |
| Automated tests | On this Mac, real GPU | CI: software rendering, virtual machine | **No** until a PC is available |

The only gap that code of ours could close is the virtual microphone, and signing blocks that, not engineering.

## Order of work

1. Create the repository and get the CI draft green on both architectures. First answers: does the project link, and
   can the runner record from the cable?
2. VB-CABLE detection, loop protection and the install page.
3. Engine measurement and device choice. Keep the default model within 5 GFLOP per 100 ms.
4. Hotkeys, tray, single instance, autostart, folders, crash dumps: one crate, both systems.
5. Inno Setup script and `--self-test`.
6. One hour on a real PC. Do not call Windows first class before that.

## Not verified

- Anything at run time on Windows, including every step of the CI draft. The crate set was resolved, not compiled.
- VB-CABLE's real delay, whether Pack46 works without a restart, and its behaviour under Smart App Control.
- Speed of our models under ONNX Runtime on any PC, on the CPU or with DirectML.
- Hotkeys inside real games, and how anti-cheat software reacts to VB-CABLE or to us.
- The Microsoft licence texts behind cargo-xwin in full, and the Store rules for this kind of app.
- Prices are list prices or search excerpts from December 2026.
