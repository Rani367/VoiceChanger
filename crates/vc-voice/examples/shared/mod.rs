//! What the examples share: WAV files, thread priority, percentiles.
#![allow(dead_code)]

use std::{error::Error, fs, path::Path};
use vc_voice::chatterbox::{SHARP, resample};

pub type Fallible<T> = Result<T, Box<dyn Error>>;

/// Any WAV file as mono, with its rate.
pub fn load(path: &Path) -> Fallible<(Vec<f32>, u32)> {
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = r.spec();
    let all: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => r.samples::<i32>().map(|s| s.map(|v| v as f32 / (1u32 << (spec.bits_per_sample - 1)) as f32)).collect::<Result<_, _>>()?,
    };
    Ok((all.chunks_exact(spec.channels.into()).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect(), spec.sample_rate))
}

pub fn load48(path: &Path) -> Fallible<Vec<f32>> {
    let (x, rate) = load(path)?;
    Ok(if rate == 48_000 { x } else { resample(&x, rate, 48_000, SHARP) })
}

pub fn save(path: &Path, y: &[f32], rate: u32) -> Fallible<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec)?;
    // Dither of one step: otherwise pauses become exact zeros, which the speaker score takes for a trait of the voice.
    let mut state = 1u32;
    let mut random = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as f32 / (1 << 24) as f32
    };
    y.iter().try_for_each(|v| w.write_sample((v * 32767.0 + random() - random()).round().clamp(-32768.0, 32767.0) as i16))?;
    Ok(w.finalize()?)
}

/// What the app does for the threads of the voice engines.
pub fn raise_priority() {
    #[cfg(target_os = "macos")]
    // SAFETY: affects only this thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

pub fn percentile(v: &mut [f32], p: f32) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(((v.len() as f32 - 1.0) * p).round() as usize).copied().unwrap_or(f32::NAN)
}

/// The load average of the last minute, to print beside timings.
pub fn busy() -> String {
    #[cfg(unix)]
    {
        let mut load = [0.0f64; 1];
        // SAFETY: writes one number into the array.
        if unsafe { libc::getloadavg(load.as_mut_ptr(), 1) } == 1 {
            return format!("load average {:.1}", load[0]);
        }
    }
    "load unknown".into()
}

/// The names after `--name`, or the default.
pub struct Options(Vec<String>);

impl Options {
    pub fn read() -> Self {
        Self(std::env::args().skip(1).collect())
    }
    pub fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|a| a.strip_prefix("--") == Some(name))
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        let at = self.0.iter().position(|a| a.strip_prefix("--") == Some(name))?;
        self.0.get(at + 1).map(String::as_str)
    }
    pub fn list(&self, name: &str, default: &str) -> Vec<String> {
        self.get(name).unwrap_or(default).split(',').map(str::to_owned).collect()
    }
    /// The arguments before the first option.
    pub fn first(&self) -> Option<&str> {
        self.0.first().filter(|a| !a.starts_with("--")).map(String::as_str)
    }
}
