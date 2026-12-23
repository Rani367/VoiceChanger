# The first hour on a Windows PC

What to do on a real PC, in order, and what to write down. It takes about an hour. Everything that a machine
without a screen, a sound card and a graphics card can check has been checked on GitHub's Windows machines
(see the end). This hour is for the rest: how it sounds, how fast it is, how it looks and moves, and how it
gets along with games.

**You need** a PC with Windows 11 (or 10, version 2004 and newer), 2 GB of free space, headphones, a microphone,
Discord or another call app, and one game. A second person in a call helps.

## Before: make the folder on the Mac

The app comes in two parts. GitHub builds the installer. The voices (620 MB) stay on your own computers and are
never uploaded. One script on the Mac puts both into one folder:

```sh
packaging/windows/kit.sh
```

It loads the newest installer that passed its checks, checks every voice file, and makes
`out/Voice Changer for Windows` with:

| | |
|---|---|
| `voice-changer-...-voices-beside.exe` | the installer. It takes the voices from the folder beside it |
| `models` | the voices |
| `Measure this PC.cmd`, `tools` | measure this PC, step 3 |
| `Read me first.txt` | this page |

Copy the whole folder to the PC with a USB stick or over your network. Do not upload it anywhere.

*Without the Mac:* on a PC with Rust, Visual Studio with C++ and Inno Setup, `packaging\windows\build.ps1` builds
one installer with the voices inside. It wants the voices in `models\app`.

## The hour

Write the answers down as you go. "Fine" is an answer.

### 1. Install (5 minutes)

1. Open the installer. Windows says that it protected your PC, because nobody has paid for a signature: choose
   **More info**, then **Run anyway**.
2. No administrator question should appear.

- [ ] Did Windows refuse without offering "Run anyway"? Then Smart App Control is on. It has no exception for
      single programs; whether to switch it off is your decision. *Write down: which message.*
- [ ] How long did it take?

### 2. First look (5 minutes)

1. Let the installer open the app. Wait for the first picture.
2. Choose **Skip** for now. Move the mouse over the voices, scroll the list, go through all five places on top.
3. Make the window small and large, drag it to the edge of the screen, maximise it.
4. If you have two displays with different scaling, move the window from one to the other.

- [ ] Seconds from the double click to the first picture, the first time and the second time.
- [ ] Is any text or line blurred? Does anything stutter? *Write down: the refresh rate of the display
      (Settings, System, Display, Advanced display).*
- [ ] Do the three buttons at the top right work, and does the menu of window layouts appear over the middle one?
- [ ] Did another window flash up at the start?

### 3. Measure (5 minutes)

1. Quit the app: click its sign beside the clock with the right button, then **Quit**. Close games and calls. Plug a laptop in and
   switch its battery saver off: it slows the PC down, and the app does not measure while it is on.
2. Start **Measure this PC.cmd** and wait a few minutes. It plays and records nothing. It writes `This PC.txt` beside itself.

- [ ] Keep `This PC.txt`. It is the most important result of the hour. Under "the voice" stands what the app itself found
      out: the time that each kind of network took, what it chose, and what it refused and why. Under "the graphics
      card" stands a line for each size, for example `card, 8_6: half of the blocks under ... ms, 19 of 20 under ... ms, of 80 ms`,
      and whether the card's numbers are those of the processor.
- [ ] In the app, Settings, Quality: *write down what stands beside Fastest, Balanced and Best.*

### 4. Hear yourself (10 minutes)

1. Put on headphones. In Settings, choose your microphone.
2. Pick a voice, choose **Start**, then **Hear myself**. Say the same sentence with a deep, a middle and a high voice,
   and one with **Speak as me**.
3. Settings, Quality, shows the delay in milliseconds while the voice is on.

- [ ] Did Windows ask for the microphone, or say no? If the app says that it is blocked, does its button open
      the right page?
- [ ] In Windows, Settings, Privacy and security, Microphone, switch off "Let desktop apps access your microphone" while the
      voice is on, and on again. Does the app say what is wrong, and go on afterwards?
- [ ] The delay in milliseconds for Fastest, Balanced and Best.
- [ ] Crackles, gaps, or a voice that suddenly goes away? *With which voice, after how long?*
- [ ] Does it sound as good as on the Mac? Which voice is worst?
- [ ] Was your own voice ever audible without **Speak as me**? That must never happen. *Write down exactly what
      you did.*

### 5. The microphone for other apps (10 minutes)

1. Finish calls. Choose **Output**, then **Add microphone**, and read what it says. Then **Load and open setup**.
2. In the window of VB-CABLE, choose **Install Driver**.

- [ ] Did the app start the setup, or did it say that the file is not genuine? *Write down the name in the message.*
- [ ] Did the microphone appear by itself, or did it want a restart?
- [ ] Afterwards, does Windows play its sound through the cable, so that you hear nothing? Did the app tell you?
- [ ] Run **Measure this PC.cmd** once more. The part about the cable shows its delay. Keep both files.

### 6. A call and a game (15 minutes)

1. In Discord choose **CABLE Output** as input device and switch its noise suppression off. Call somebody, or use
   its microphone test.
2. In the app, Settings, Shortcuts, switch on **Shortcuts work everywhere**.
3. Start a game, first in a window, then in full screen, and talk for ten minutes. Close the window of the app
   meanwhile.
4. Use Ctrl+Alt+M (mute) and Ctrl+Alt+V (start and stop) in the game.

- [ ] Frames per second of the game with the voice on and off.
- [ ] Gaps or a robotic sound? After how many minutes? Did the app say that it added delay?
- [ ] Did the shortcuts work in the game, in both modes? Does the game run as administrator?
- [ ] Does the sign beside the clock show at a glance that others hear the voice, that you are muted, and that you
      speak as yourself?
- [ ] Did the game or its anti-cheat program complain?

### 7. Things that go wrong (5 minutes)

Each of these must give silence or go on, and never your own voice:

- [ ] Pull out the microphone while you talk, then put it back.
- [ ] Pull out the headphones while **Hear myself** is on.
- [ ] Let the PC sleep for a minute while the voice is on, and wake it.
- [ ] Shut the PC down while the voice is on. Does it go down without waiting for the app?

### 8. Start and end (5 minutes)

- [ ] Settings, This app, **Open when the computer starts**: sign out and in. The sign appears beside the clock and no
      window opens.
- [ ] Right-click a sound file, Open with: is Voice Changer in the list, and does the file open in the Studio?
- [ ] Open the app a second time while it runs: the same window comes to the front.
- [ ] Remove the app under Settings, Apps. It asks about your takes. The cable stays, because other programs may use
      it; it has an entry of its own in that list.

## What to send back

1. Your answers.
2. `This PC.txt`, both of them. They name your sound devices: change those names if you like.
3. The folder `%LOCALAPPDATA%\Voice Changer\logs` (paste that into the address line of Explorer). Logs hold no sound, no
   names and no paths of your home folder.

If only ten minutes are possible: steps 1, 3 and 4.

## What was checked without a PC

On GitHub's Windows Server 2025 (build 26100, one core, no sound card, no graphics card), 23 December 2026, with random numbers in place
of the voices. `.github/workflows/windows-app.yml` does all of it again when it is started.

| Checked | Result |
|---|---|
| Tests | 697 pass, none fails. 53 of them need the real voices and say that they tested nothing there; 2 more compare with a recording of a person and were left out |
| Installer | Installs without a question and without an administrator, brings every library that Windows lacks, replaces a running app, and removes everything but takes and settings |
| At rest | The app stays in the background without using the processor and without any network connection, by Windows' own record as well, and ends within a second when asked |
| Pictures | 128 screens drawn there and on the Mac are the same, apart from words that differ on purpose and new blends, which look different every time |
| Graphs for graphics cards | Every operator of the live voice and of the conversion of files runs on DirectML, on Microsoft's software adapter, each network in one piece. The sound is 36 dB from that of the processor, that of files 111 dB. When the device is taken away, the voice goes on with the processor after four to five seconds |
| VB-CABLE | The app recognises the real package. Its setup ran there without its window; no restart was needed, and Windows switched its default devices to the cable |

What that cannot show: any real speed, any real card, how it sounds, how it moves, a real microphone, games, sleep, two displays, and
the questions that Windows asks about programs without a signature.
