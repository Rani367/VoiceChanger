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
working. They are about 9,000 lines including shaders, widgets and tests.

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
`ui.animate()` or `ui.wake_in(seconds)`. Under "reduce motion", springs that would overshoot jump to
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
cargo run -p vc-ui --example shots -- /tmp/shots              # pictures of every state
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

- Give an element a `key` if its siblings come and go, or if its label changes. State follows the key.
- A cached shader must not read the time. Pass phases as numbers.
- Painting closures are `'static`: copy what they need out of the app first.
- Metal gives a process only about 30 timestamp sets, so share one `Gpu` instead of making many.
- A window that is fully covered, or on a locked screen, is not drawn at all.
- `App::graphics_reset` must register shaders and images again in the same order as at the start.
