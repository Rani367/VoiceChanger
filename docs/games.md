# The voice behind a game in full screen (macOS)

A game in full screen turns Game Mode on, and on 22 December one block of 80 ms took 582 / 712 ms there (p50 / p95) instead of 54 / 67.
**That number was true for a program from the terminal, not for the app.** The app opens a sound device while the voice is on, and macOS spares an app that does.
What is still missing is one run of the test below by a person, and the finished app itself behind a game.

## What was measured

**Behind a real game.** 23 December 2026, 07:03, M5, macOS 27.3, load average 12 to 13. Somebody happened to play a Unity game in full screen, Game Mode on, while the test below was tried without its own
full screen. The voice ran in an app of its own, as ours does; 5 to 7.5 s for each line, blocks of 80 ms with 80 ms to compute.

| Way | p50 / p95, ms | Missed blocks | Work on fast cores | Role from macOS |
|---|---|---|---|---|
| The app as it is, headphones open, three runs | 38 / 50, **38 / 38**, 38 / 43 | 1 of 62, 0 of 93, 0 of 93 | 99 to 100 % | behind |
| The same engine, headphones closed | 236 / 294 | 92 of 93 | 0 % | background |

The third run also asked for its role back, which changed nothing. The program had put itself into the role "background" before each line, because this was meant as a rehearsal; macOS had done so before it, and lifted it by itself. The system's log shows the cause. At the moment the output opens, the process that hands out roles notes `AudioHAL` and `Set darwin role to: UserInteractiveNonFocal`.
When it closes: `Set darwin role to: Background`. The packaged app got the same note on 22 December, when it used sound; the program of the old measurement (`speak`, by the log) opened the same device and did not, most likely because it is no app.

What the finished test measures when no game is there (07:44, load average 3 to 5): the app 35 / 36 ms, none of 87 blocks missed; threads with a deadline 34 to 35 / 34 to 36; graphics processor 31 / 36; without the matrix unit 50 / 51;
blocks of 120 ms 45 / 46. So a deadline gains nothing on a Mac with time to spare. Behind a game that needs all fast cores it might: the test has the rows for that.

**Without a game**, but with the role that Game Mode gives, load average 2.7, 5 s each. This is what remains when macOS does not spare a program:

| Way | p50 / p95, ms | Missed blocks |
|---|---|---|
| No such role, for comparison | 34 / 34 | 0 of 62 |
| Fixed high priority, as today | 354 / 564 | 61 of 62 |
| Threads with a deadline (real time), 32 ms of computing within 68 of every 80 ms | 340 / 542 | 12 of 13, then stopped |
| The same in the work group of the output device | 341 / 453 | 12 of 13, then stopped |
| The same in a work group of our own | 352 / 540 | 12 of 13, then stopped |
| Voice on the graphics processor, which nobody else used | 135 / 148 | 48 of 62 |
| Networks without the matrix unit | 309 / 446 | 61 of 62 |
| Blocks of 120 ms (`12_6`) | 441 / 564 | 40 of 41 |
| The program asks for its role back (`task_policy_set`) | 33 / 36 | 0 of 62 |

- **The role of the program decides, not its threads.** Every thread falls to priority 4 and to the slow cores, real-time ones too. So no thread policy, work group or lighter setting is prepared in the runtime: none can win.
- **Asking for the role back is no way out either.** Behind the real game a program from the terminal got the role and stayed at priority 4, because macOS holds down the whole group of programs around it.
  Whether that also happens to an app of its own, the test tells ("The engine alone asks for its role back").
- The Neural Engine: the network for graphics processors alone takes 46 / 51 ms there and 167 / 181 ms in that role, after 62 s of compiling (load average 7 to 14). On the graphics processor it takes 22 / 24 and 69 / 81 ms.
  Slower than the processor without a game and too slow behind one, so it is not part of the test.

## What is documented, what was read off this Mac, what is a guess

| | Source |
|---|---|
| Game Mode gives the game the first call on processor and graphics processor and less to background tasks. It needs Apple silicon, macOS 14 and full screen, and can be switched off for one game | Documented: [Apple Support](https://support.apple.com/en-us/105118) |
| A program counts as a game by `LSApplicationCategoryType`; `GCSupportsGameMode` and `LSSupportsGameMode` say whether it wants Game Mode | [Apple's answer in the forum](https://developer.apple.com/forums/thread/782343), seen through a search only |
| Real-time threads whose rhythm is not the device's belong into a work group of their own; most programs should make none | Documented: `AudioWorkInterval.h`, [WWDC 2020](https://developer.apple.com/videos/play/wwdc2020/10224/). Neither mentions Game Mode |
| In Game Mode every other app gets the role "background" and its group of programs is held down. Exempt are a list of "critical services" (OBS, FaceTime, Logitech's G Hub) and whoever holds the `AudioHAL` note | Read off macOS 27.3: the files in `/System/Library/LifecyclePolicy`, the list of `gamepolicyd`, the log. Apple can change it with any update |
| Other people's reports: [a browser's sound process at priority 4 behind a game, with gaps](https://github.com/seedds/nxnative/issues/4227), and [OBS recordings that suffer](https://obsproject.com/forum/threads/how-to-fix-lag-stuttering-on-mac-for-streaming-games.155895/) | Reports. The browser fits: the process that computes there is not the one that opens the device |
| No key in Info.plist and no activity of `NSProcessInfo` spares a program. The app has the activity anyway: without it, App Nap holds down an app without sound and windows even when no game is there | No such key was found in the same files. The activity is on in every way of the test, so the line with closed headphones shows what it is worth |
| macOS 14 to 26 treat a program with an open sound device in the same way | **Guess.** Not tried |

So one rule follows for the app: **what computes the voice must live in the process that opens the sound device.** It does today. A helper process for the engine would lose this.

## The test

`out/game-test/Game Mode Test.app`, made by `packaging/macos/game-test/build.sh`. Quit other games, double-click it, take the hands off the keyboard for two minutes.

1. A window opens and loads the voice (about 10 s). It runs for 5 s without a game.
2. The picture fills the screen, Game Mode comes on, and ten ways run for 7 s each, 100 s in all. The screen says which one, how many seconds are left, and that Escape stops it.
   The picture costs the graphics processor six tenths of the time between two pictures, and two threads compute for a part of each.
3. The answer stands on the screen for 15 s and, with the table, in `Game Mode Test result.txt` next to the app. **The last line is the answer.** A second run is added below the first.

It plays nothing: the output is opened with digital silence. The microphone is never opened, and the program has no sentence for the permission, so macOS would end it. Nothing goes to the network.
It says "Game Mode: on" from a message of the system (`com.apple.system.console_mode_changed`), and where that is missing, from the role.

**It cannot stay behind.** The voice runs in a second program. It ends when the window's program is gone, for whatever reason; the window's program ends it if it says nothing for 6 s; both end after 150 s at the latest. Threads with a
deadline promise 32 ms of computing and must be done 12 ms before the period ends, come last, and stop after twelve missed blocks in a row. `packaging/macos/game-test/check.sh` tries all of that, with Escape and Command-Q, in a
small window behind the others. All 14 checks passed on 23 December. **The way into full screen is the one part that never ran**, because it takes the screen; if the picture stays small, the window asks for a click on its green button.

Without the app: `cargo run --release -p voice-changer --example game_mode -- --solo --background`.

## What the answer means

- **"The app keeps up behind a game as it is"**: nothing to do. Try the real app behind a real game once, with a second person listening.
- **Another way is named**: that one is worth building in.
- **"Nothing keeps up"**: tell people to switch Game Mode off for that game: Command-Escape while it fills the screen, then Settings (macOS 26 and newer; before, the Game menu in the menu bar).

## Not known

- The real app with its microphone, its driver and its window behind a game. The test opens one output and no input.
- A game that uses all fast cores. An app that is spared still shares them with the game; 80 ms are twice what a block needs.
- Any other Mac and any other version of macOS, battery power, and Bluetooth headphones, whose delay Game Mode changes.
- Starting the voice in the middle of a game. Until a device is open, the engine loads at the lowest priority: eleven engines took about 20 s then.
