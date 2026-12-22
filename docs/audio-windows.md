# Audio on Windows

**This code has never run on Windows.** It was written on a Mac without a Windows machine. What has
been done instead:

| Part | State |
|---|---|
| `src/wasapi.rs`: every WASAPI, COM and thread call | Compiled to x86_64 Windows object code, `cargo clippy` clean, read against Microsoft's documentation (list below). Never linked, never executed |
| `src/winio.rs`: what happens at each audio event | Tested on macOS against a model of the Windows audio engine, written from the documentation. Allocates nothing per event |
| `src/winlogic.rs`: formats, periods, clock arithmetic, ids, errors, cable detection | Unit tested on macOS |
| `src/probe.rs`: the cable test | Tested on macOS with simulated devices |
| `tests/windows_live.rs`, `scripts/windows-check.ps1` | The tests compile. The script has not been run, not even by a PowerShell parser |

21 faults were planted in the tested parts; all are caught now, five of them only after the tests had
been improved. A model finds mistakes in the code, not wrong ideas about Windows. Treat the first run
of the script as the real test.

## Prove it

On a PC with Rust and the MSVC build tools, from the project folder:

```
powershell -ExecutionPolicy Bypass -File crates\vc-audio\scripts\windows-check.ps1
```

Its steps take about three minutes, plus building. It plays only silence on real devices, opens no real microphone and writes
`windows-check.log`. One test takes the default output for itself for three seconds. If VB-CABLE is
installed, a quiet tone goes through it; Windows must then allow desktop apps to use the microphone.

A GitHub runner has no sound device. With a cable it does (not tried by us; the action installs
VB-CABLE, whose licence should be checked first):

```yaml
runs-on: windows-latest
steps:
  - uses: actions/checkout@v4
  - uses: LABSN/sound-ci-helpers@v1
  - run: crates/vc-audio/scripts/windows-check.ps1 -Require output,cable -Disturb
    shell: pwsh
```

`-Disturb` restarts the audio service and removes the cable while audio runs. Do not use it on a PC
somebody is working on.

By hand, on the PC: `vc-audio-tool hotplug` while plugging headphones in and out, and one start with
Settings > Privacy & security > Microphone > "Let desktop apps access your microphone" off. The
second must report `MicrophoneDenied` and recover by itself when the switch is back on.

## How it works

```
control thread: device list, notifications, cables        one thread per stream, MMCSS "Pro Audio"
  (COM lives here, callers may be in any apartment)         event -> winio -> InputSink / OutputSource
```

- **Shared mode, shortest period.** `IAudioClient3` with the period that was asked for, rounded up to
  a legal one. If the driver has only the default period, or refuses, plain `IAudioClient` is used.
  Another program's shorter period is joined.
- **Trouble at short periods is noticed.** Firefox switched `IAudioClient3` off because some drivers
  distort or drop audio with it. Six gaps in 20 s, or a speed more than 2 % wrong for 4 s, make the
  backend reopen the device with twice the period, up to the classic 10 ms.
- **Playback queue.** One period, plus one in reserve if periods are shorter than 5 ms, plus one more
  after each interruption. A calm minute gives one back.
- **Time stamps.** Capture uses the packet's own stamp, playback computes from `IAudioClock` when a
  frame will be heard. Both are in seconds of QueryPerformanceCounter, as `Session` expects. Stamps
  that contradict each other are not believed; the cases are in the tests in `winio.rs`.
- **Identity.** The id to store is `PKEY_AudioEndpoint_StableId` where it exists (Windows 11 24H2),
  otherwise the endpoint id, which can change with a driver update. Both open the device.
- **Virtual microphone.** There is no driver of our own on Windows. `Backend::cables()` finds software
  adapters with a playback and a recording end by their device id and driver, not by name. Only
  VB-CABLE's hardware id is on the list of known ones that `Route::VirtualMic` uses by itself; others
  are offered with `known: false`.
- **Ducking is refused.** When a chat app opens a call, Windows turns other programs down by 80 % by
  default. That would hit our voice on its way into the cable.
- **Options per device** (`Wasapi::set_options`): raw mode and exclusive mode, both off. Either falls
  back when it is not possible; `StreamInfo::detail` says what was really opened.
- **Memory.** The rings are locked with `VirtualLock`, after raising the working set to make room.

## Expected latency

Computed from the documentation, **not measured**, at 48 kHz, without the converter:

| | Capture period | Playback queue | Engine | Driver's buffer | Together |
|---|---|---|---|---|---|
| Microsoft's HD Audio driver, 128 frames | 2.7 ms | 2 x 2.7 ms | 1.3 ms | 2.7 ms | about 12 ms |
| Driver with 10 ms only | 10 ms | 10 ms | 1.3 ms | 10 ms | about 31 ms |

Add the engine block, computing time and margin as on macOS, the cable, the receiving app, and what
drivers do not report. `Endpoint::device_latency` and `stream_latency` are zero on Windows for that
reason: no interface tells the delay of converters and radio links beyond the time stamps. So Windows
will show a smaller number than macOS for the same true delay.

## For the user interface

- `Notice::CableIsDefaultOutput`: after installing VB-CABLE, Windows may play everything into it, and
  listeners would hear it all. Tell the user to choose another default output.
- `AudioError::MicrophoneDenied`: open `ms-settings:privacy-microphone`. The session tries again every
  second, and reports each error once until it is solved.
- `AudioError::InUse`: another program has the device in exclusive mode.
- `probe::test_cable` answers "does my virtual microphone work" in a few seconds, including its volume.
- The cable's two volume sliders and our app's slider in the volume mixer all change what others hear.

## Contracts relied on

Read on 22 December 2026. All URLs start with `https://learn.microsoft.com/en-us/windows/win32/`
unless complete.

| What the code assumes | Where it says so |
|---|---|
| Period: a multiple of the fundamental, between minimum and maximum; the values depend on the properties set before; the only stream flag allowed is EVENTCALLBACK | `api/audioclient/nf-audioclient-iaudioclient3-initializesharedaudiostream`, `api/audioclient/nf-audioclient-iaudioclient3-getsharedmodeengineperiod` |
| The running engine's period can be asked for; the format returned is freed with CoTaskMemFree | `api/audioclient/nf-audioclient-iaudioclient3-getcurrentsharedmodeengineperiod` |
| Shared and event-driven: duration and period are 0. Exclusive and event-driven: equal and not 0. After BUFFER_SIZE_NOT_ALIGNED: ask the size, release, activate a new client, use the given formula. A failed client may not be reusable | `api/audioclient/nf-audioclient-iaudioclient-initialize` |
| The event is set after Initialize and before Start, and is not signalled at Start | `api/audioclient/nf-audioclient-iaudioclient-seteventhandle` |
| Silence is written before Start | `api/audioclient/nf-audioclient-iaudioclient-start` |
| Room in the buffer = size minus padding. Not used for exclusive event-driven streams | `api/audioclient/nf-audioclient-iaudioclient-getcurrentpadding` |
| GetBuffer and ReleaseBuffer alternate on one thread; exclusive event-driven streams move whole buffers; BUFFER_ERROR means wait for the next pass | `api/audioclient/nf-audioclient-iaudiorenderclient-getbuffer`, `coreaudio/exclusive-mode-streams` |
| The SILENT flag plays silence whatever the buffer holds | `api/audioclient/nf-audioclient-iaudiorenderclient-releasebuffer` |
| Capture: read all packets, whole or not at all; an empty buffer is a success with 0 frames; position in frames and time in 100 ns belong to the first frame; the three flags | `api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer` |
| Position divided by frequency is seconds; the time is QueryPerformanceCounter in 100 ns; the position may stay 0 at first, never goes back, and is that of the sample now playing | `api/audioclient/nf-audioclient-iaudioclock-getposition` |
| Services are released on the client's thread, before the client is really gone | `api/audioclient/nf-audioclient-iaudioclient-getservice` |
| Stream latency is a maximum and never changes | `api/audioclient/nf-audioclient-iaudioclient-getstreamlatency` |
| Default period is for shared, minimum for exclusive mode | `api/audioclient/nf-audioclient-iaudioclient-getdeviceperiod` |
| The engine always accepts its mix format; no closest match in exclusive mode | `api/audioclient/nf-audioclient-iaudioclient-isformatsupported` |
| On DEVICE_INVALIDATED release everything, then activate again | `coreaudio/recovering-from-an-invalid-device-error` |
| Converting flags for an unknown mix format | `coreaudio/audclnt-streamflags-xxx-constants` |
| Raw streams bypass effects; category Other is allowed for capture and playback | `api/audioclient/ne-audioclient-audclnt_streamoptions`, `api/audiosessiontypes/ne-audiosessiontypes-audio_stream_category` |
| Whether raw is supported | `properties/props-system-devices-audiodevice-rawprocessingsupported` |
| Opting out of ducking during stream creation | `api/audiopolicy/nf-audiopolicy-iaudiosessioncontrol2-setduckingpreference`, `coreaudio/stream-attenuation` |
| Notification methods do not block, do not unregister, do not release device objects; the enumerator does not hold a reference | `api/mmdeviceapi/nn-mmdeviceapi-immnotificationclient`, `api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-registerendpointnotificationcallback`, `api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-unregisterendpointnotificationcallback` |
| One default change arrives once per role; the id may be null | `api/mmdeviceapi/nf-mmdeviceapi-immnotificationclient-ondefaultdevicechanged` |
| No default device is E_NOTFOUND | `api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-getdefaultaudioendpoint` |
| Ids are opaque; the stable id, its cases and that GetDevice takes it | `coreaudio/endpoint-id-strings`, `coreaudio/pkey-audioendpoint-stableid`, `api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-getdevice` |
| Names, and VT_EMPTY for missing properties | `coreaudio/device-properties`, `coreaudio/pkey-audioendpoint-formfactor` |
| From endpoint to adapter through the topology | `api/devicetopology/nf-devicetopology-iconnector-getdeviceidconnectedto` |
| Hardware ids of the adapter; size first, then data | `api/cfgmgr32/nf-cfgmgr32-cm_get_devnode_propertyw` |
| "Pro Audio", index 0 at first, revert at the end | `api/avrt/nf-avrt-avsetmmthreadcharacteristicsw`, `procthread/multimedia-class-scheduler-service` |
| Execution-speed throttling can be refused per thread | `api/processthreadsapi/nf-processthreadsapi-setthreadinformation`, `procthread/quality-of-service` |
| VirtualLock is limited by the minimum working set and does not count locks; raising it needs a privilege that every user has | `api/memoryapi/nf-memoryapi-virtuallock`, `api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex` |
| Periods of 128 to 480 frames, 1.3 ms engine latency, other programs follow a shorter period | `https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/low-latency-audio` |

## Not in Microsoft's documentation

Check these first when something is wrong on a real PC.

- **Privacy switch.** Microsoft does not say which error it causes. Firefox's audio library treats
  `E_ACCESSDENIED` from `Initialize` as "permission denied", and so do we.
- **Value of the stable id key** (`{1da5d803-d492-4edd-8c23-e0c0ffee7f0e}, 12`): from
  `mmdeviceapi.h` in Microsoft's win32metadata repository; the page names the key without its value.
- **Adapter behind an endpoint:** `PKEY_Device_InstanceId` of the connected device gives the device
  instance id. Firefox does the same.
- **VB-CABLE's hardware id** `VBAudioVACWDM`: from the LABSN sound-ci-helpers script. That its A to D
  versions begin alike is a guess. If the guess is wrong they appear with `known: false`.
- **When the event fires** relative to the engine's reading. If the reading comes later, one period in
  the queue is too tight. The backend then hears it from the clock and adds one.
- **After a restart of the audio service** the enumerator and its registration are replaced, in case
  they are dead. Whether they are is not documented.
- `VirtualUnlock` works on whole pages. Two rings that share a page would unlock it together, so all
  rings should end with the session, as they do now.

## Changes that concern both systems

- `Route::VirtualMic` is the default for the virtual microphone's output and works on both systems.
- `vc_audio::NativeBackend` is the backend of the current system; `vc_audio::native` its module.
- The session compares a device's rate with the rate it had when it was opened, because an exclusive
  stream may run at another one.
- Counters, worker thread and page locking moved to `common.rs` and `memory.rs`. The macOS tests, the
  loom test and the silent speaker tests pass as before: 0 underruns and 0 overloads in 12 s, delay
  24.6 ms, at a load of 24.
