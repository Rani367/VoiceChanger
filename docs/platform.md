# The operating system: `crates/app/src/platform`, `packaging/`

One interface, `Platform`, for everything that only macOS or Windows can do. `Native` implements it on
both, `fake::Fake` in tests.

**State of testing.** On this Mac, 22 December 2026, macOS 27.3:

- 44 tests and the lints pass, and `bundle.sh` built a complete app that passes `check.sh`.
- That app ran for a few seconds at a time, on scratch data. Seen: hidden start with the sign in the menu
  bar of every display, no processor time at rest, a second start that finds the first, files that start
  the app or are opened later, a click in the Dock, quitting from the Dock, all 15 suggested shortcuts
  registered and given back without any extra permission.
- Not done: nothing was installed, no administrator command ran, no permission was asked for, no app
  listened to the microphone.

The Windows side runs on GitHub's machines (Windows Server 2025, `.github/workflows/windows-app.yml`): all tests, the
installer, the installed app at rest and in sight, and its removal. No PC with a sound card, a graphics card and a
person has seen it. That hour is planned in [windows-first-hour.md](windows-first-hour.md).

## Using it

```rust
fn main() {
    let args = Args::of_process();
    if args.self_test {
        std::process::exit(platform::self_test(&args));
    }
    let Some(begun) = platform::begin(args) else { return };       // another one runs and shows itself
    let options = Options { hidden: platform::in_background, ..Default::default() };
    app::run(options, prepare, move |shaders, _, waker| {
        let config = Config { data: begun.folders.data.clone(), .. };
        let core = Arc::new(Core::start(config));
        let to_core = core.clone();
        let platform = begun.start(backend, move |c| to_core.send(c), waker);
        Shell::new(core, shaders, Rc::new(platform))
    })
}
```

`src/main.rs` is the real one.

- **Commands go straight to the core**: facts (`Command::Tell`), global shortcuts, the menu bar. While
  the window is hidden nothing is drawn, so nobody could pass them on.
- **`platform.events()`** is for the interface. Call it in every `App::ui`. It holds opened files, the
  steps of an installation, who listens, changed defaults, the system's look, and failures as sentences.
- **`platform.act(&action)`** does what the button of a notice promises. False means that the interface
  has to show something itself. Show `platform.offer()` before `InstallVirtualMic`, and ask before
  `RestartComputer`.
- **With every new state** call `set_tray(&Tray::of(&state, headline))`, `set_hotkeys(&state.hotkeys)` when
  they changed, and `set_live(state.live.on)`. The first and the last are cheap when nothing changed.
- **`App::closing`**: call `waker.hide()` and return false. The app stays in the menu bar or tray; "Quit"
  there, in the Dock and with Command Q ends it properly.
- For the voice engine: `folders.places()` and `platform::compute_thread`, both for `Runtime::open`.

## What it does

| | macOS | Windows |
|---|---|---|
| Microphone permission | `AVCaptureDevice`, asked once by the system, then its settings page | Privacy switches in the registry (not documented by Microsoft), then the settings page |
| Virtual microphone | Our driver, copied by a short script after the system's password panel | VB-CABLE, see below |
| Who listens | The sound service lists processes and their devices | Active sessions of the recording end |
| Shortcuts | `RegisterEventHotKey` through `global-hotkey`. No extra permission | `RegisterHotKey` |
| Menu bar, tray | `tray-icon`. The sign is drawn for the exact size, and its shape alone tells what others hear | The same, in the colour of the voice. A click opens the window |
| Open at login | `SMAppService`; only for the installed app | `HKCU\...\Run`, with `--background` |
| One app at a time | A socket in the user's temporary folder | A named pipe |
| Opening files | Apple events: icon in the Dock, "Open with" | Arguments, handed to the running app |
| Full speed in the background | An activity that keeps App Nap away | Power throttling refused for the process |
| Crashes | Our note after a panic, or the system's report | Our note after a panic or an exception. No memory dump: it would contain sound |
| Folders | `Application Support`, `Logs` and `Caches`, each with `Voice Changer` | `%LOCALAPPDATA%\Voice Changer` |

A thread looks once a second at the permission and at who listens, and passes on changes only.

**Folders on Windows** differ from `docs/windows.md`, which put settings into the roaming folder. The core
keeps takes and settings in one folder, and takes are far too large to be copied at every sign-in.

**Logs** hold at most four files of 512 KB. The home folder and the user's name are cut out of every line.
Who logs must leave out names of devices, voices and files.

**Very small numbers** are now treated as zero on the engine's worker thread, on Windows' audio threads and
on threads prepared with `compute_thread` (`vc_audio::common::flush_tiny_numbers`).

## Installing the microphone

`setup.rs` holds the order of things for both systems and is tested with a pretend computer: ask, install,
wait up to 20 s until apps can see the device, compare the default devices with those from before, report.

**macOS.** `driver_install.sh` is part of the program and runs through `osascript`, which shows the system's
own password panel. It refuses to replace anything that is not ours, copies next to the old driver, checks
identifier and signature of that copy, exchanges the two and restarts `coreaudiod`. `driver_remove.sh`
removes it. The tests run both scripts in a scratch folder, without rights and without touching sound.

**Windows.** Only after the user agreed to the offer, which names VB-Audio, its donation model and what
happens:

1. `curl.exe` from System32 loads the official package, over HTTPS only. This is the one time the app uses
   the network, an exception to rule 6 of `docs/architecture.md` that the user has to click for.
2. `tar.exe` unpacks it. The setup's signature must be trusted by Windows, not revoked, and carry the name
   of VB-Audio. The file is held open from the check to the start, so that nobody can exchange it.
3. Its setup starts with Windows' own question. The app waits for the device or for the setup to close.
   If any of this fails, offer VB-Audio's page (`Page::Cable`) and a file from there (`Pick::Cable`, then
   `install_mic_from`).
4. If the device does not appear, a restart is offered. If Windows now plays or records through the cable,
   the interface gets the names of the devices from before.

**The name in the certificate** of Pack46 is "BUREL VINCENT Entrepreneur individuel", read by our own check on a Windows machine
on 22 December 2026; before that, the app would have refused the real file. `cable::is_genuine` accepts the owner's name in either
order and names that begin with "VB-Audio". With another name nothing is started and the message shows it. On the same
machine its setup needed no restart, and its entry in the list of apps names the setup, which the app now opens to remove it.
The address of the package is from [VB-Audio's page](https://vb-audio.com/Cable/) and changes with every new
pack; then the way over the page still works.

## Packaging

The name is in `packaging/app.env` and nowhere else. `ID`, `FOLDER` and `PROGRAM` there must stay once the
app has been used.

```sh
packaging/macos/bundle.sh               # out/Voice Changer.app, then check.sh
packaging/macos/bundle.sh --no-models   # quick, without the voices
cargo run --release -p voice-changer --example app-icon -- /tmp/icons   # the icon, and every size to look at
```

The first build takes about seven minutes, because it has a folder and flags of its own.
`check.sh` tests the finished app: names, version, signature, processor, system libraries, icon sizes,
driver, checksums of all models, no path with your name in the program, and `--self-test`.

**Signature.** Without a certificate it is "ad hoc": fine on this Mac, but macOS treats every new build as a
new app and asks for the microphone again. To avoid that, make a certificate once (Keychain Access,
Certificate Assistant, Create a Certificate, type Code Signing) and build with `SIGN_ID="its name"`. Giving
the app to others needs a paid Developer ID and notarisation.

**Windows.** GitHub builds a small installer that takes the voices from a folder beside it, and
`packaging/windows/kit.sh` on the Mac puts both into one folder for the PC. `packaging/windows/build.ps1` does the building,
also on a PC, there with the voices inside if you like. It refuses a library that reports to Microsoft and models that
are not on the list, and adds Microsoft's C++ runtime, which a new PC may lack. `packaging/windows/check.ps1` is the counterpart of
`check.sh`; it installs and removes the app, so it is for test machines.
The installer works for one user without administrator, asks a running app to end, keeps takes unless
the user says otherwise when removing the app, and never touches VB-CABLE. SmartScreen will warn, because
nothing is signed. GitHub never gets the voices: there, `tools/ml/pc/stand_in.py` puts random numbers in their place.

The icon is one voice form that carries every pitch, drawn by `packaging/icon.rs` with the app's renderer.

## To try by hand

### On this Mac

1. Finish calls. Run `packaging/macos/bundle.sh`, move the app to Applications, open it. The icon in the Dock
   should look like the others in size and shape.
2. First use of the microphone: the question shows our sentence. Say no: the app offers the settings page,
   which opens at Microphone. Allow it there: the app notices within a second, or macOS asks to reopen it.
3. "Add microphone": password panel with our sentence. Cancel once; then again with the password. All sound
   stops briefly. **Whether macOS loads an ad-hoc signed driver is the big open question.** If the microphone
   does not appear in 20 s, restart the Mac once. If it is still missing:
   `log show --last 5m --predicate 'eventMessage CONTAINS "VoiceChangerMic"'`.
4. Choose "Voice Changer Mic" in Discord and Zoom. The app should say who listens, by name.
5. Turn on shortcuts and press them with another app in front, also in full screen. One that another
   program has must be reported.
6. Close the window, use the menu bar, click the Dock icon, drop a WAV on it, open the app a second time.
7. "Open at login" on, log out and in: the sign appears in the menu bar, no window. Then off.
8. While the voice is on, cover and minimise the window for ten minutes and listen for gaps.
9. "Restart" after an installation: macOS may ask whether the app may control "loginwindow", then shows
   its own restart question.
10. Remove the microphone in the app; it disappears from the list of devices.

### On a Windows PC

[windows-first-hour.md](windows-first-hour.md), in order, with what to write down.
