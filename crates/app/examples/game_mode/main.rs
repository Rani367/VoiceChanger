//! Game Mode Test: which way of computing keeps the live voice alive while a game fills the screen. `docs/games.md`
//! tells what it is for and what is known, `packaging/macos/game-test/build.sh` makes the app that a person starts.
//!
//! Without an app and a window, every way once, as macOS treats a program from the terminal:
//! `cargo run --release -p voice-changer --example game_mode -- --solo [--ways app,asks] [--seconds 8] [--background]`
//! `--background` gives the program the role that Game Mode gives to other apps.

#[cfg(target_os = "macos")]
mod engine;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod plan;
#[cfg(target_os = "macos")]
mod window;

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("Game Mode exists only on macOS.");
}

#[cfg(target_os = "macos")]
fn main() -> engine::Fallible<()> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| words.iter().any(|w| w == name);
    let get = |name: &str| words.iter().position(|w| w == name).and_then(|i| words.get(i + 1)).map(String::as_str);
    if let (Some(link), Some(cache)) = (get("--link"), get("--cache")) {
        return engine::serve(link.as_ref(), cache.into(), has("--rehearse"));
    }
    if has("--solo") {
        return solo(get("--ways"), get("--cache"), get("--seconds").map_or(Ok(8.0), str::parse)?, has("--background"));
    }
    let press = get("--press").and_then(|w| w.split_once('@')).and_then(|(key, at)| Some((key.to_owned(), at.parse().ok()?)));
    window::run(window::Options { rehearse: has("--rehearse"), press })
}

#[cfg(target_os = "macos")]
fn solo(keys: Option<&str>, cache: Option<&str>, seconds: f32, background: bool) -> engine::Fallible<()> {
    let mut bench = engine::Bench::open(engine::places(cache.map(AsRef::as_ref))?)?;
    let ways: Vec<_> = plan::all().into_iter().filter(|w| keys.is_none_or(|k| k.split(',').any(|k| k == w.key))).collect();
    let ready: Vec<_> = ways.iter().map(|w| bench.prepare(w, true)).collect();
    let mut report = plan::Report::default();
    for (w, ready) in ways.iter().zip(ready) {
        if background && w.key != plan::BEFORE {
            mac::go_to_background();
        }
        report.rows.push((w.key, ready.and_then(|()| bench.run(w, seconds, || ())).map_err(|e| e.to_string())));
    }
    print!("{}", report.text());
    voice_changer::platform::leave(0)
}
