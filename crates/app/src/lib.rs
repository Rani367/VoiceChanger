//! Voice Changer: the window on [`vc_core`]. Commands go in, an immutable state comes out, and
//! everything here is a picture of that state. See `docs/architecture.md`.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`shell`] | the window: navigation, lights, dock, keys, and the way between places |
//! | [`screens`] | one file per screen, and what every screen is given ([`screens::Cx`]) |
//! | [`words`] | what is going on, in plain words, as functions of the state |
//! | [`widgets`] | controls that several screens share |
//! | [`art`] | forms and portraits of voices |
//! | [`platform`] | what only the operating system can do |
//! | [`testing`] | the whole app on simulated hardware, without a window |
//!
//! # Adding to it
//!
//! * **A screen** implements [`screens::Screen`]; [`screens`] says how. [`screens::welcome`] is none: it
//!   covers the window at the first start, then shares it with the stage.
//! * **Forms that move and merge**: [`screens::flow`].
//! * **Something to say**: problems and news are notices of the core and show up by themselves, on the
//!   stage, in the dock, behind the lights, or floating in ([`news`]). `ui.toast` is for small
//!   confirmations that only the interface knows about.
//! * **Words** go through the tests in [`words`]: no jargon, no exclamation marks, no dashes.
//! * **Nothing moves by itself.** Call `ui.animate()` only while something really changes.
//!
//! # Breaking it
//!
//! `tests/fuzz.rs` presses anything while devices, jobs and the core misbehave, and compares every picture with
//! the state: `UI_FUZZ=0..50 cargo test -p voice-changer --test fuzz -- --nocapture`. A seed repeats a run.
//! `tests/attack.rs` holds one test for every way in which the window has lied or got stuck, `tests/limits.rs` the
//! largest numbers, all notices and the keyboard, `tests/memory.rs` a long day (`MINUTES=30`).
//!
//! # Looking at it
//!
//! ```text
//! cargo run -p voice-changer --example shots -- out/shots/app            # every state, every size
//! cargo run -p voice-changer --example shots -- /tmp/x live large @2     # one of them
//! cargo run -p voice-changer --example shots_first -- out/shots/app      # the first start and My voices
//! cargo run -p voice-changer --example shots_places -- out/shots/app     # studio, soundboard and settings
//! cargo run -p voice-changer --example films -- /tmp/films               # every movement, twelve pictures to a sheet
//! cargo run --release -p voice-changer --example pace                    # time per picture
//! cargo run -p voice-changer -- --data /tmp/try                          # the app, with its own folder
//! cargo run --release -p voice-changer --example convert -- OUT IN.wav   # files and copies with the real engines, no window
//! ```

pub mod art;
pub mod news;
pub mod platform;
pub mod screens;
pub mod shell;
pub mod silent;
pub mod testing;
pub mod widgets;
pub mod words;
