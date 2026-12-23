//! What is tried, in which order, and what the numbers say.

use crate::mac::Band;
use vc_voice::rvc::{Networks, Plan};

/// One way to keep the voice alive behind a game.
#[derive(Clone, Debug)]
pub struct Way {
    /// For the command line and between the two programs.
    pub key: &'static str,
    /// In the report.
    pub name: &'static str,
    pub plan: Plan,
    pub band: Band,
    /// The headphones are open, as in the app while the voice is on.
    pub sound: bool,
    /// Asks macOS for the role that an app has behind any other window.
    pub asks: bool,
}

/// Before the game: what this computer can do.
pub const BEFORE: &str = "before";
/// What decides: the app as people use it.
pub const TODAY: &str = "app";

/// In the order in which they run. Threads with a deadline come last, because they alone can bring the test to an end.
pub fn all() -> Vec<Way> {
    let plan = |networks, size: &str, wait| Plan { networks, size: size.into(), threads: 1, wait };
    let today = Way { key: TODAY, name: "The app as it is, voice on", plan: plan(Networks::Matrix, "8_6", 8), band: Band::Steady, sound: true, asks: false };
    let band = |key, name, band| Way { key, name, band, ..today.clone() };
    let with = |key, name, plan| Way { key, name, plan, ..today.clone() };
    vec![
        Way { key: BEFORE, name: "Without a game: the app as it is", ..today.clone() },
        Way { key: "alone", name: "The engine alone, headphones closed", sound: false, ..today.clone() },
        today.clone(),
        Way { key: "asks-alone", name: "The engine alone asks for its role back", sound: false, asks: true, ..today.clone() },
        Way { key: "asks", name: "The app asks for its role back", asks: true, ..today.clone() },
        with("graphics", "Voice on the graphics processor", plan(Networks::Graphics, "8_6", 8)),
        with("plain", "Networks without the matrix unit", plan(Networks::Plain, "8_6", 8)),
        with("light", "Larger blocks, 40 ms more delay", plan(Networks::Matrix, "12_6", 12)),
        band("deadline", "Threads with a deadline (real time)", Band::RealTime),
        band("device", "Deadline, work group of the headphones", Band::WithDevice),
        band("own", "Deadline, a work group of our own", Band::WithEachOther),
    ]
}

/// What one way gave.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// From handing a block over until it is converted, for half of the blocks and for 19 of 20, in milliseconds.
    pub p50: f32,
    pub p95: f32,
    /// Blocks that were not ready in time, so that the others heard a gap.
    pub missed: u32,
    pub blocks: u32,
    /// Share of the clock cycles that fast cores gave.
    pub fast: f32,
    /// The role of the program, as macOS counts them, and the priority of the threads that compute.
    pub role: i32,
    pub priority: i32,
    pub game_mode: Option<bool>,
}

impl Found {
    /// One block in fifty may be late: about one short gap in four seconds.
    pub fn keeps_up(&self) -> bool {
        self.blocks >= 20 && 50 * self.missed <= self.blocks
    }

    /// One line between the two programs.
    pub fn to_words(&self) -> String {
        let on = self.game_mode.map_or(-1, i32::from);
        format!("{} {} {} {} {} {} {} {on}", self.p50, self.p95, self.missed, self.blocks, self.fast, self.role, self.priority)
    }
    pub fn of_words(text: &str) -> Option<Self> {
        let n: Vec<f32> = text.split(' ').map(str::parse).collect::<Result<_, _>>().ok()?;
        let &[p50, p95, missed, blocks, fast, role, priority, on] = &n[..] else { return None };
        Some(Self { p50, p95, missed: missed as u32, blocks: blocks as u32, fast, role: role as i32, priority: priority as i32, game_mode: (on >= 0.0).then_some(on > 0.0) })
    }
}

/// The table with a line for every way, and at the end one sentence.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Date, computer, system and load average.
    pub head: Vec<String>,
    /// The key of a way, and what came out or why nothing did.
    pub rows: Vec<(&'static str, Result<Found, String>)>,
    /// Pictures that the game showed in a second, and the time the graphics processor took for each.
    pub game: Option<(f32, f32)>,
    /// Why the test did not come to its end.
    pub early: Option<String>,
}

impl Report {
    fn found(&self, key: &str) -> Option<&Found> {
        self.rows.iter().find(|(k, _)| *k == key)?.1.as_ref().ok()
    }
    fn behind_a_game(&self) -> impl Iterator<Item = (&'static str, &Found)> {
        self.rows.iter().filter(|(k, _)| *k != BEFORE).filter_map(|(k, f)| Some((*k, f.as_ref().ok()?)))
    }

    /// Whether Game Mode was ever on. Where the system does not say, the role does: no app gets that one without a game.
    fn was_on(&self) -> bool {
        self.behind_a_game().any(|(_, f)| f.game_mode.unwrap_or(f.role == crate::mac::BACKGROUND))
    }

    pub fn verdict(&self) -> String {
        let name = |key: &str| all().into_iter().find(|w| w.key == key).map_or("?", |w| w.name);
        let no_answer = |why: &str| format!("RESULT: no answer, because {why}. Please start the test again.");
        let Some(today) = self.found(TODAY) else {
            return no_answer(self.early.as_deref().unwrap_or("it was stopped before the app as it is had its turn"));
        };
        if !self.was_on() {
            return no_answer("Game Mode was never on. Perhaps it is switched off for this test: Command-Escape while it fills the screen, then Settings");
        }
        // Somebody may have left full screen in between.
        let counts = |f: &Found| f.game_mode != Some(false);
        if !counts(today) {
            return no_answer("the picture did not fill the screen while the app as it is had its turn");
        }
        if today.keeps_up() {
            let why = if self.found("alone").is_some_and(|f| !f.keeps_up()) { " What saves it is the open headphones: the engine alone falls behind." } else { "" };
            return format!("RESULT: the app keeps up behind a game as it is ({:.0} ms for 19 of 20 blocks of 80 ms). Nothing has to be changed.{why}", today.p95);
        }
        if self.found(BEFORE).is_some_and(|f| !f.keeps_up()) {
            return no_answer("the voice did not even keep up without a game, so other programs were in the way");
        }
        match self.behind_a_game().filter(|(_, f)| counts(f) && f.keeps_up()).min_by(|a, b| a.1.p95.total_cmp(&b.1.p95)) {
            Some((k, f)) => format!("RESULT: this keeps up behind a game: \"{}\" ({:.0} ms for 19 of 20 blocks). The app as it is does not.", name(k), f.p95),
            None if self.early.is_some() => no_answer("the app as it is falls behind, and the test ended before the other ways were tried"),
            None => "RESULT: nothing keeps up behind a game. Only switching Game Mode off for the game helps (Command-Escape in the game, then Settings).".into(),
        }
    }

    pub fn text(&self) -> String {
        let mut lines = self.head.clone();
        lines.push(String::new());
        lines.push(format!("{:41} {:>8} {:>8}   {:14} {:>5}  {:10} {:>8}  {}", "way", "p50 ms", "p95 ms", "missed blocks", "fast", "role", "priority", "Game Mode"));
        for (key, found) in &self.rows {
            let name = all().into_iter().find(|w| w.key == *key).map_or("?", |w| w.name);
            lines.push(match found {
                Ok(f) => {
                    let on = f.game_mode.map_or("not told", |on| if on { "on" } else { "off" });
                    let missed = format!("{} of {}", f.missed, f.blocks);
                    format!("{name:41} {:8.1} {:8.1}   {missed:14} {:4.0}%  {:10} {:8}  {on}", f.p50, f.p95, 100.0 * f.fast, crate::mac::role_name(f.role), f.priority)
                }
                Err(why) => format!("{name:41} not measured: {why}"),
            });
        }
        lines.push(String::new());
        lines.push("p50, p95: half of the blocks, and 19 of 20, were ready after so many milliseconds. A block that is not ready in time is missed: a gap.".into());
        lines.push("fast: share of the work done by fast cores. role, priority: what macOS gave the program that computes. A way with a deadline that misses twelve blocks in a row is ended early.".into());
        if let Some((pictures, gpu)) = self.game {
            lines.push(format!("The game showed {pictures:.0} pictures a second, {gpu:.1} ms of the graphics processor for each."));
        }
        if let Some(why) = &self.early {
            lines.push(format!("The test ended early: {why}."));
        }
        lines.push(String::new());
        lines.push(self.verdict());
        lines.join("\n") + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(p95: f32, missed: u32, on: Option<bool>, role: i32) -> Result<Found, String> {
        Ok(Found { p50: p95 * 0.9, p95, missed, blocks: 90, fast: 1.0, role, priority: 63, game_mode: on })
    }
    fn report(rows: Vec<(&'static str, Result<Found, String>)>) -> Report {
        Report { rows, ..Report::default() }
    }

    #[test]
    fn a_line_between_the_programs_comes_back_whole() {
        for f in [found(40.25, 3, Some(true), 2), found(f32::INFINITY, 90, None, 8), found(1.0, 0, Some(false), 0)] {
            let f = f.unwrap();
            assert_eq!(Found::of_words(&f.to_words()), Some(f));
        }
        assert_eq!(Found::of_words("1 2 3"), None);
        assert_eq!(Found::of_words("a b c d e f g h"), None);
    }

    #[test]
    fn the_last_line_names_what_keeps_up() {
        let before = || (BEFORE, found(40.0, 0, Some(false), 2));
        let on = Some(true);
        // The app does it by itself.
        let r = report(vec![before(), ("alone", found(700.0, 88, on, 8)), (TODAY, found(42.0, 1, on, 2)), ("asks", found(38.0, 0, on, 2))]);
        assert!(r.verdict().contains("as it is (42 ms") && r.verdict().contains("open headphones"), "{}", r.verdict());
        // Something else does, and the fastest is named.
        let r = report(vec![before(), (TODAY, found(700.0, 88, on, 8)), ("light", found(90.0, 0, on, 8)), ("asks", found(38.0, 0, on, 2))]);
        assert!(r.verdict().contains("The app asks for its role back") && r.verdict().contains("38 ms"), "{}", r.verdict());
        // Nothing does.
        let r = report(vec![before(), (TODAY, found(700.0, 88, on, 8)), ("own", Err("refused".into()))]);
        assert!(r.verdict().contains("nothing keeps up"), "{}", r.verdict());
        // The last line of the file is the sentence.
        assert_eq!(r.text().trim_end().lines().last(), Some(&*r.verdict()));
    }

    #[test]
    fn it_does_not_claim_what_was_not_tested() {
        let before = || (BEFORE, found(40.0, 0, Some(false), 2));
        let says = |rows, part: &str| {
            let v = report(rows).verdict();
            assert!(v.contains(part), "{v}");
        };
        says(vec![], "no answer, because it was stopped");
        says(vec![before()], "no answer, because it was stopped");
        says(vec![before(), ("alone", found(700.0, 88, Some(true), 8))], "no answer, because it was stopped");
        says(vec![before(), (TODAY, Err("no headphones".into()))], "no answer");
        let (on, off) = (Some(true), Some(false));
        says(vec![before(), (TODAY, found(40.0, 0, off, 2))], "never on");
        says(vec![before(), ("alone", found(700.0, 88, on, 8)), (TODAY, found(40.0, 0, off, 2))], "did not fill the screen");
        // A system that says nothing is judged by the role.
        says(vec![before(), (TODAY, found(40.0, 0, None, 2))], "never on");
        says(vec![before(), ("alone", found(700.0, 88, None, 8)), (TODAY, found(700.0, 88, None, 8))], "nothing keeps up");
        says(vec![before(), ("alone", found(700.0, 88, None, 8)), (TODAY, found(40.0, 0, None, 2))], "as it is (40 ms");
        // A computer that was too busy anyway, and a test that broke off.
        says(vec![(BEFORE, found(120.0, 60, off, 2)), (TODAY, found(700.0, 88, on, 8))], "even keep up without");
        let r = Report { early: Some("it hung".into()), ..report(vec![before(), (TODAY, found(700.0, 88, on, 8))]) };
        assert!(r.verdict().contains("before the other ways") && r.text().contains("ended early: it hung."), "{}", r.text());
    }

    #[test]
    fn every_way_has_its_own_key_and_fits_the_table() {
        let ways = all();
        for (i, w) in ways.iter().enumerate() {
            assert!(ways[i + 1..].iter().all(|o| o.key != w.key && o.name != w.name), "{}", w.key);
            assert!(w.name.chars().count() <= 41, "{}", w.name);
        }
        // Only the last ones may hold a core against the system's will.
        let first = ways.iter().position(|w| w.band != Band::Steady).unwrap();
        assert!(ways[first..].iter().all(|w| w.band != Band::Steady));
    }
}
