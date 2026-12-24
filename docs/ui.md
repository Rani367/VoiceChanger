# The interface: `crates/vc-ui`

One Rust crate draws the whole interface with the GPU. The same code, shaders and font run on macOS
(Metal) and Windows (Direct3D 12), so both systems get the same picture.

State of testing: everything below runs on this Mac. The Windows side has been compile-checked and
linted for `x86_64-pc-windows-msvc`, and every shader has been translated to HLSL by a test. It has
**never run on Windows**.

## Why our own renderer

| Option | Decided against because |
|---|---|
| **winit 0.30 + wgpu 31 + taffy + parley + AccessKit** | Chosen |
| Slint 1.19 | Backdrop blur only in its Skia and FemtoVG renderers, custom shaders only as textures through features marked unstable, and the interface would be written in a second language |
| iced 0.14 | No accessibility (issue 552), no backdrop blur, no release for a year |
| gpui | The Metal side view of the first prototype has no Windows equivalent; no shader, blur or scale primitive |

What tipped it: the body of the voice, the glass and the text have to be in one scene, in one order,
with one set of transforms. wgpu 31 offers what was missing before: a Display P3 window on macOS, the
swap chain's own frame signal on Windows, and a choice of shader compiler there.

The price is that layout glue, input, focus, scrolling, text fields and accessibility are ours to keep
working. They are about 9,700 lines in `src`, shaders included, and 2,100 of tests and examples.

## A small program

```rust
use vc_ui::{app, prelude::*};

#[derive(Default)]
struct Hello { on: bool, pitch: f32 }

impl App for Hello {
    fn ui(&mut self, ui: &mut Ui, _: &mut Renderer) {
        ui.with(El::col().pad(24.0).gap(14.0).w(360.0), |ui| {
            ui.label("Voice", type_::TITLE);
            Slider::new("Pitch", -12.0..=12.0).home(0.0).show(ui, &mut self.pitch);
            if Button::new(if self.on { "Stop" } else { "Start" }).key("go").primary().show(ui).clicked() {
                self.on = !self.on;
                ui.toast(Tone::Good, "Done");
            }
        });
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    app::run(Options::default(), |_gpu| (), |_, _renderer, _waker| Hello::default())
}
```

`ui` describes the whole interface each time something changes. It is not called while nothing moves.
If a widget reports an event, `ui` runs again before anything is drawn, so the screen never lags a
frame behind the click. Because of that, do lasting work only in answer to an event (`clicked()`,
`changed`), never just because `ui` ran.

`run` takes two closures. The first compiles shaders on another thread while the window opens. The
second builds the app and receives a `Waker`, which any thread can use to ask for a frame.

## The pieces

| Module | What it holds |
|---|---|
| `app` | `run`, `App`, `Options`, `Waker`, `FrameInfo` |
| `ui` | `Ui`, `El` (one element), `Response`, `Id`, `Sense`, `Takes` |
| `widgets` | `Button`, `IconButton`, `Toggle`, `Slider`, `Segmented`, `TextField`, `Grid` (and `Grid::list`), `Dropdown`, `Popover`, `Sheet`, `Progress`, `LevelMeter`, `Waveform`, `KeyCapture`, `DropZone`, `caption_buttons`; `ui.toast`, `ui.tooltip` |
| `motion` | `Motion` presets (`QUICK`, `SNAPPY`, `FLUID`, `SMOOTH`, `BOUNCY`), springs, `Scroll` |
| `scene` | `Painter` for custom drawing: `quad`, `shadow`, `image`, `text`, `icon`, `glass`, `layer`, `shader`, `shader_cached`, clips, transforms |
| `render` | `Gpu` (shaders, images) and `Renderer` |
| `voice` | `Traits` to `Look` to picture: the body, the room, the card portraits |
| `theme` | Colours from one accent, type sizes, `Theme::glass` |
| `testing` | `Harness`: scripted input, a fixed clock, pictures without a window |

### Elements

`El::row()`, `El::col()`, `El::text(..)`, `El::icon(..)`, `El::canvas(w, h, paint)`. Layout is flexbox
(`grow`, `gap`, `pad`, `between`, `at`, `pin`). Any element takes `scale`, `rotate`, `shift`, `opacity`,
`layer(opacity, blur)`, `clip`, `fade_edges`, `glass`, `shadow` and `paint`.

`flow(motion)` makes an element glide when the layout moves it. `shared("key", motion)` makes it travel
when it turns up in another place.

### Motion

```rust
let t = ui.ease(id, open, FLUID);                          // 0..1, keeps its speed when reversed
let x = ui.springs(id, from, to, Motion::new(0.5, 1.0));   // any number of values at once
if let Some(t) = ui.presence(id, open, FLUID) { /* keep describing it until it has left */ }
```

A spring that has not arrived asks for the next frame. Nothing else does, unless the app calls
`ui.animate()` or `ui.wake_in(seconds)`. Under "reduce motion", springs with damping below 1 jump to
their end and plain fades stay.

### Voices

```rust
let look = voice::look(&Traits { hz: 142.0, breath: 0.3, grit: 0.1, bright: 0.7 }, seed, semitones);
let now = Look::unpack(&ui.springs(id, look.pack(), look.pack(), Motion::new(0.55, 1.0)));
ui.theme = now.theme();                     // the whole window takes the voice's colour
art.paint_body(painter, &now, &pose, center, radius);
```

A `Look` is 34 plain numbers, so springing them sweeps the colour along the spectrum and kneads one
form into the next, and can be interrupted at any point. `Pose` carries the live level.

`art.paint_flow(painter, &blobs, pull)` draws up to eight bodies that flow into each other: closer than about
`pull` pixels they grow a neck, their colours run together, and one that has dived below the skin of another
shines through. Bodies that stand alone are the same pictures `paint_body` makes, and as cheap.

## The voices in the app

`crates/app/src/screens/voices.rs` has two pages, and the core remembers which one is open (`Command::AllVoices`):

- **Best voices**, the first thing anybody sees. A few large cards, each called by its kind ("Woman", "Deep man") with its own name below.
  Then one button to all the others. Then "Yours": what the user made, their favourites, and the last voice used that is neither, so that there
  is a way back to it (`vc_core::library::yours`). It is one row in a very wide window and two otherwise. In the smallest window all of them are seen
  without scrolling. Every list of cards is one stop for Tab, and the arrows move inside it.
- **All voices**, with search, filters and order. `/` opens it from everywhere.

Both pages use the same card (`Card`), so listening, hearts, pages about a voice and dropped files work alike. A studio that names no best voices,
such as the invented one in most tests, has only the second page. How the best were chosen: [voices.md](voices.md#the-best-voices).

## How a frame is made

1. On macOS a `CADisplayLink` ticks at the display's full rate, only while something moves. On Windows
   each frame waits for the swap chain's latency signal.
2. The interface is described, laid out and painted into a list of instances.
3. The list is drawn into one picture in gamma-encoded Display P3. Glass and blurred layers interrupt
   it to filter what is there.
4. The last pass converts to the window: P3 on macOS, sRGB with hue-preserving compression on Windows,
   or linear scRGB when Windows is in HDR mode.

Things that keep it fast:

- **Cached shaders.** The room and the body are drawn at reduced resolution in 16-bit float and kept
  while their numbers stay the same. Scrolling therefore does not redraw them.
- **A governor.** If frames take more than 55% of a refresh on the GPU, those two are drawn with fewer
  pixels, down to 48%. This covers weak graphics chips and a GPU that is busy with a voice model.
- **No queue.** Two pictures in one refresh would leave one waiting for as long as the movement lasts,
  so one is skipped.

## Measured

See the tables at the end of this file. To repeat them:

```sh
cargo run --release -p vc-ui --example bench -- "scale 2" 5   # a real window on the Retina display
cargo run --release -p vc-ui --example gpu_cost               # GPU time, no window
cargo run --release -p voice-changer --example window         # the window of the app itself
cargo run -p vc-ui --example shots -- /tmp/shots              # pictures of every state; a few are in crates/vc-ui/shots
```

## Windows: what to check first

None of this has been run there.

1. Start `gallery`. The window should have the system's shadow and rounded corners and no title bar.
2. Hover the maximise button: Snap Layouts should appear. Drag, double-click and right-click the empty
   top strip. Resize from the top edge.
3. Start-up time. Windows' built-in shader compiler (FXC) is slow on loops like the ones in
   `voice.wgsl`. If the first start takes seconds, put `dxcompiler.dll` next to the program or build
   with `--features static-dxc`.
4. Run `cargo test -p vc-ui`. The tests need no window and also work on the software adapter.
5. Run `bench` at 125% and 150% scaling and with two displays at different rates.

## Rules for people who build on this

- **Controls are flat.** Buttons, sliders, switches, chips and progress bars have one solid colour: no gradient,
  no bevel, no coloured glow. Hover changes the colour, a press changes the size. The user asked for this. Gloss
  belongs to the voices, and to nothing else.

- **A sheet owns the keyboard.** `Sheet` takes the focus away from what lies behind it and gives it back when it
  closes. Menus do not: the pill that opened them keeps the arrow keys.
- While a sheet or a menu is open, `Ui::covered()` is true: single keys of the page must do nothing then. A screen
  reader gets only what lies in front, too (`Ui::access_tree`).
- **What lasts as long as something is held must also end without its button.** The button can leave the screen, the
  window the keyboard, and the core can be late. `Hold` and `View::let_go` in the app take care of the real voice.
- **One thing at a time.** Two layers of words must never be read through each other. What leaves is gone before
  what comes can be seen; what both have in common (a name, a form) travels.
- **Text needs 4.5:1**, measured on the real picture: `CONTRAST=1` with any of the `shots` examples of the app
  lists the words that miss it. Edges that fade out and text below a sheet show up there too.
- Colour is never the only sign. The lights are a small dot (off), a ring (getting ready), a full dot (works),
  a triangle (not as it should) and a disc with a cross (does not work).
- A button without a box at the end of a column is `flush_start()` or `flush_end()`, so that its words line up.
- `WindowCommand::Zoom` draws everything larger, and `Ui::zoom` says by how much. The smallest window grows with it.
- Give an element a `key` if its siblings come and go, or if its label changes. State follows the key.
- A cached shader must not read the time. Pass phases as numbers.
- Painting closures are `'static`: copy what they need out of the app first.
- Metal gives a process only about 30 timestamp sets, so share one `Gpu` instead of making many.
- A window that is fully covered, or on a locked screen, is not drawn at all.
- `App::graphics_reset` must register shaders and images again in the same order as at the start.

## Measurements

Apple M5, 22 December 2026, gallery window of 1240 by 800 points at scale 2 on the built-in 120 Hz
display. "On screen" is when Core Animation says each picture was shown. One refresh is 8.33 ms.

**All window numbers are provisional.** The machine was never quiet: other builds, Unity and speech
models were using the CPU and the GPU the whole time, and late frames came in the same stretches in
which our own GPU work took three to ten times as long as it does alone.

| Part of the script | Load 11 to 14: p50 / p99 / max, late | Load 69: p50 / p99 / max, late |
|---|---|---|
| Opening | 8.33 / 8.33 / 8.33 ms, 0 of 509 | 8.33 / 25.0 / 33.3 ms, 40 of 417 |
| Changing voice every 0.7 s | 8.33 / 8.33 / 25.0 ms, 2 of 589 | 8.33 / 25.0 / 41.7 ms, 109 of 439 |
| Side panel in and out | 8.33 / 8.33 / 33.3 ms, 6 of 589 | 8.33 / 25.0 / 41.7 ms, 89 of 481 |
| Scrolling | 8.33 / 16.7 / 16.7 ms, 29 of 570 | 8.33 / 25.0 / 33.3 ms, 58 of 531 |
| Speaking | 8.33 / 16.7 / 16.7 ms, 11 of 589 | 8.33 / 25.0 / 33.3 ms, 80 of 510 |

The first column is from just before the last small changes to pacing and to the body's outline; the
second is the final code.

| | |
|---|---|
| GPU per frame at scale 2, no window, load 7 to 8 | p50 1.8 to 2.1 ms, p95 2.1 to 2.2 ms |
| GPU per frame at scale 1, same run, disturbed by others | p50 1.1 to 3.2 ms |
| CPU per frame on the main thread | p50 0.8 to 1.3 ms; p99 1.3 to 5.4 ms at load 8 |
| Process CPU while everything moves at 120 Hz | 20 to 40% of one core |
| Idle | no frames, 0.00 s of CPU in 15 s |
| Launch to first frame | 108 to 294 ms usually; up to 817 ms at load 34 |
| Gallery binary | 10.1 MB, 8.5 MB stripped |
| Memory at rest | 55 to 95 MB |
| Recovery from a lost graphics device | works, one gap of 142 ms |

The window of the app, `--example window -- - 3`: 1180 by 760 points at scale 1 on the external 180 Hz display,
optimised development build, 22 December 2026, **load 27**, so this is a lower bound for how smooth it is. That
display does not report when pictures were shown; "steps" are those of the animation clock.

| Part of the script | Steps: p50 / p99 / max | CPU per frame: p50 / p99 | GPU per frame: p50 / p99 |
|---|---|---|---|
| Idle | 1 picture in 3 s, 0.1 to 0.3% of one core | | |
| Choosing a voice every 0.8 s | 7.7 / 25.2 / 38.9 ms | 1.7 / 20.6 ms | 2.0 / 11.9 ms |
| Going from place to place | 7.7 / 15.3 / 15.4 ms | 1.0 / 2.4 ms | 1.1 / 3.4 ms |
| Scrolling through the cards | 7.7 / 15.7 / 16.1 ms | 1.7 / 3.0 ms | 0.8 / 3.2 ms |
| Sound panel in and out | 7.7 / 15.8 / 16.0 ms | 1.7 / 3.9 ms | 1.9 / 3.9 ms |
| Speaking | 7.7 / 16.0 / 16.6 ms | 1.8 / 4.4 ms | 2.0 / 5.8 ms |

On the external 180 Hz display macOS handed out only 120 pictures a second to any window, an empty one
included, and with display sync off too. The window notices this and settles on an even 120. That last
step was only run on a busy machine, so its evenness is not confirmed.

### Not tested

- Anything on Windows, including the shader compiler, Snap Layouts, HDR and mixed scaling.
- By hand: trackpad momentum, dragging the window's edge, moving between displays, VoiceOver,
  real input methods. Each has code, and most have scripted tests.
