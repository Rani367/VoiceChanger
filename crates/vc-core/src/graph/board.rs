//! Mixes the pads of the soundboard. Sounds are added after the voice, so they stay themselves.

use std::sync::Arc;

/// Sounds at the same time.
pub const MOST: usize = 16;
/// Ramps of 5 ms at the start, so a file that begins loud does not click, and 40 ms at the end.
const IN: f32 = 1.0 / 240.0;
const OUT: f32 = 1.0 / 1920.0;

/// One use of a pad. The audio is shared, so starting a pad copies nothing.
pub struct Shot {
    pub pad: u32,
    pub audio: Arc<[f32]>,
    pub gain: f32,
    pub looped: bool,
}

struct Playing {
    shot: Shot,
    at: usize,
    fade: f32,
    leaving: bool,
}

#[derive(Default)]
pub struct Mixer {
    playing: [Option<Playing>; MOST],
}

impl Mixer {
    /// Starts a sound; one that already plays on the same pad fades out. Gives the shot back when
    /// everything is in use.
    pub fn play(&mut self, shot: Shot) -> Option<Shot> {
        self.stop(Some(shot.pad));
        match self.playing.iter_mut().find(|p| p.is_none()) {
            Some(free) => {
                *free = Some(Playing { shot, at: 0, fade: 0.0, leaving: false });
                None
            }
            None => Some(shot),
        }
    }

    /// Fades one pad out, or all.
    pub fn stop(&mut self, pad: Option<u32>) {
        for p in self.playing.iter_mut().flatten().filter(|p| pad.is_none_or(|id| id == p.shot.pad)) {
            p.leaving = true;
        }
    }

    /// Ends everything at once, for when no sound flows.
    pub fn clear(&mut self, done: impl FnMut(Shot)) {
        self.playing.iter_mut().filter_map(Option::take).map(|p| p.shot).for_each(done);
    }

    pub fn active(&self) -> bool {
        self.playing.iter().flatten().any(|p| !p.leaving)
    }

    /// Fills `y`. `done` takes over what has ended, because freeing memory is not for this thread.
    pub fn run(&mut self, y: &mut [f32], mut done: impl FnMut(Shot)) {
        y.fill(0.0);
        for slot in &mut self.playing {
            let Some(p) = slot else { continue };
            let mut ended = p.shot.audio.is_empty();
            for y in y.iter_mut().take(if ended { 0 } else { usize::MAX }) {
                p.fade = if p.leaving { p.fade - OUT } else { p.fade + IN }.clamp(0.0, 1.0);
                *y += p.shot.audio[p.at] * p.shot.gain * p.fade;
                p.at += 1;
                if p.at == p.shot.audio.len() {
                    p.at = 0;
                    ended = !p.shot.looped;
                }
                ended |= p.leaving && p.fade == 0.0;
                if ended {
                    break;
                }
            }
            if ended && let Some(p) = slot.take() {
                done(p.shot);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(pad: u32, level: f32, len: usize, looped: bool) -> Shot {
        Shot { pad, audio: vec![level; len].into(), gain: 1.0, looped }
    }

    fn run(m: &mut Mixer, hops: usize) -> (Vec<f32>, Vec<u32>) {
        let (mut out, mut ended, mut y) = (Vec::new(), Vec::new(), [0.0; 480]);
        for _ in 0..hops {
            m.run(&mut y, |s| ended.push(s.pad));
            out.extend(y);
        }
        (out, ended)
    }

    #[test]
    fn sounds_mix_end_loop_and_stop() {
        let mut m = Mixer::default();
        assert!(m.play(shot(1, 0.2, 4800, false)).is_none() && m.play(shot(2, 0.1, 1000, true)).is_none());
        let (y, ended) = run(&mut m, 20);
        assert!((y[1000] - 0.3).abs() < 1e-6 && (y[9000] - 0.1).abs() < 1e-6);
        assert_eq!(ended, [1]);
        m.stop(None);
        assert!(!m.active());
        let (y, ended) = run(&mut m, 5);
        assert_eq!((ended, y[2000]), (vec![2], 0.0));
        assert!(y.windows(2).all(|w| (w[1] - w[0]).abs() < 1e-3), "stops without a click");
    }

    #[test]
    fn a_pad_starts_over_and_the_limit_holds() {
        let mut m = Mixer::default();
        m.play(shot(1, 0.2, 48_000, false));
        run(&mut m, 10);
        m.play(shot(1, 0.2, 48_000, false));
        let (y, _) = run(&mut m, 10);
        assert!(y.iter().all(|v| *v < 0.41) && (y[4000] - 0.2).abs() < 1e-6, "the first one fades while the second begins");
        for pad in 2..=MOST as u32 {
            assert!(m.play(shot(pad, 0.0, 48_000, false)).is_none());
        }
        assert_eq!(m.play(shot(99, 0.0, 10, false)).map(|s| s.pad), Some(99));
    }
}
