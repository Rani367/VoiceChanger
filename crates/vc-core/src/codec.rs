//! Audio files: anything common in, WAV and FLAC out. Files with a converted voice say so.

use crate::{level::{RATE, peak}, store};
use std::{
    fmt,
    fs::File,
    io::{self, BufWriter, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use serde::{Deserialize, Serialize};
use symphonia::core::{
    codecs::{audio::AudioDecoderOptions, registry::CodecRegistry},
    common::Tier,
    errors::Error,
    formats::{TrackType, probe::Hint},
    io::MediaSourceStream,
};

/// Extensions offered in file dialogs. The content decides, not the name.
pub const READABLE: [&str; 9] = ["wav", "flac", "mp3", "m4a", "aac", "ogg", "opus", "oga", "mp4"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Wav,
    Flac,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Flac => "flac",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileError {
    Missing,
    /// Not audio, or a kind we cannot read.
    Unreadable(String),
    Empty,
    /// The disk is full.
    Full,
    Io(String),
    Cancelled,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "The file is no longer there."),
            Self::Unreadable(why) => write!(f, "This file cannot be read as audio ({why})."),
            Self::Empty => write!(f, "The file contains no sound."),
            Self::Full => write!(f, "The disk is full."),
            Self::Io(why) => write!(f, "The file system reported: {why}."),
            Self::Cancelled => write!(f, "Cancelled."),
        }
    }
}

impl From<io::Error> for FileError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => Self::Missing,
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::Full,
            _ => Self::Io(e.to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Audio {
    /// Mono.
    pub samples: Vec<f32>,
    pub rate: u32,
}

/// Rates that sound comes in. Others are damage, and a rate of 1 would ask for terabytes.
const RATES: std::ops::RangeInclusive<u32> = 2_000..=768_000;
/// As long as a WAV file of ours can be. A small damaged or malicious file could unpack without end.
const HOURS: u64 = 6;
/// Louder than full scale by up to this much is how some programs save; more is damage.
const OVER: f32 = 4.0;

/// Reads a file and mixes it to mono, -1 to 1. `progress` gets 0..1 and returns false to stop.
pub fn read(path: &Path, mut progress: impl FnMut(f32) -> bool) -> Result<Audio, FileError> {
    let unreadable = |e: Error| match e {
        Error::IoError(e) if e.kind() != io::ErrorKind::UnexpectedEof => FileError::from(e),
        // The decoder's own words mean nothing to people.
        _ => FileError::Unreadable("it is another kind of file, or damaged".into()),
    };
    let mut hint = Hint::new();
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let source = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
    let mut format = symphonia::default::get_probe().probe(&hint, source, Default::default(), Default::default()).map_err(unreadable)?;
    let track = format.default_track(TrackType::Audio).ok_or(FileError::Empty)?;
    let (id, frames) = (track.id, track.num_frames);
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or(FileError::Empty)?;
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
    let mut decoder = codecs.make_audio_decoder(params, &AudioDecoderOptions::default()).map_err(unreadable)?;

    let (mut samples, mut rate, mut interleaved) = (Vec::new(), 0, Vec::<f32>::new());
    // A damaged end is common in recordings of live streams: keep what came before it.
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else { continue };
        let channels = decoded.num_planes().max(1);
        if rate == 0 {
            rate = decoded.spec().rate();
            if !RATES.contains(&rate) {
                return Err(FileError::Unreadable(format!("its sample rate is {rate} Hz")));
            }
        } else if rate != decoded.spec().rate() {
            return Err(FileError::Unreadable("the sample rate changes in the middle".into()));
        }
        interleaved.clear();
        decoded.copy_to_vec_interleaved(&mut interleaved);
        samples.extend(interleaved.chunks_exact(channels).map(|c| c.iter().sum::<f32>() / channels as f32));
        if samples.len() as u64 > HOURS * 3600 * rate as u64 {
            return Err(FileError::Unreadable(format!("it is longer than {HOURS} hours")));
        }
        let done = frames.map_or(0.5, |n| samples.len() as f32 / n.max(1) as f32);
        if !progress(done.min(1.0)) {
            return Err(FileError::Cancelled);
        }
    }
    if samples.iter().any(|x| !x.is_finite()) {
        return Err(FileError::Unreadable("it contains invalid samples".into()));
    }
    let peak = peak(&samples);
    if peak > 1.0 {
        let gain = if peak <= OVER { 1.0 / peak } else { 1.0 };
        samples.iter_mut().for_each(|x| *x = (*x * gain).clamp(-1.0, 1.0));
    }
    if samples.is_empty() { Err(FileError::Empty) } else { Ok(Audio { samples, rate }) }
}

/// Machine-readable notes stored in a file. The vocabulary is IPTC's, which C2PA uses as well.
const SYNTHETIC: &str = "http://cv.iptc.org/newscodes/digitalsourcetype/compositeWithTrainedAlgorithmicMedia";
const MADE_BY: &str = "Voice Changer";
const REMARK: &str = "Synthetic voice: a real recording converted to another voice.";

/// Mono WAV at [`RATE`], written piece by piece. The header is right after every [`WavWriter::flush`],
/// so a crash loses at most what came since.
pub struct WavWriter {
    out: BufWriter<File>,
    header: u32,
    bytes: u32,
}

impl WavWriter {
    pub fn create(path: &Path, synthetic: bool) -> Result<Self, FileError> {
        let mut out = BufWriter::new(File::create(path)?);
        let mut h = Vec::from(*b"RIFF\0\0\0\0WAVEfmt ");
        h.extend(16u32.to_le_bytes());
        // Format 3: 32-bit float, so takes keep everything the engine made.
        for v in [3u16, 1] {
            h.extend(v.to_le_bytes());
        }
        h.extend(RATE.to_le_bytes());
        h.extend((RATE * 4).to_le_bytes());
        for v in [4u16, 32] {
            h.extend(v.to_le_bytes());
        }
        if synthetic {
            let mut list = Vec::from(*b"INFO");
            for (key, text) in [(b"ISFT", MADE_BY.to_owned()), (b"ICMT", format!("{REMARK} DigitalSourceType={SYNTHETIC}"))] {
                let mut text = text.into_bytes();
                // Text ends with a zero, chunks have even length.
                text.push(0);
                text.resize(text.len().next_multiple_of(2), 0);
                list.extend(key);
                list.extend((text.len() as u32).to_le_bytes());
                list.extend(text);
            }
            h.extend(b"LIST");
            h.extend((list.len() as u32).to_le_bytes());
            h.extend(list);
        }
        h.extend(b"data\0\0\0\0");
        out.write_all(&h)?;
        let mut w = Self { out, header: h.len() as u32, bytes: 0 };
        w.flush()?;
        Ok(w)
    }

    pub fn write(&mut self, x: &[f32]) -> Result<(), FileError> {
        // The format counts bytes in 32 bits: six hours.
        let more = (x.len() * 4) as u32;
        self.bytes = self.bytes.checked_add(more).filter(|b| *b < u32::MAX - 4096).ok_or(FileError::Io("a WAV file cannot be longer than six hours".into()))?;
        x.iter().try_for_each(|v| self.out.write_all(&v.to_le_bytes()))?;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<(), FileError> {
        for (at, n) in [(4, self.header - 8 + self.bytes), (self.header as u64 - 4, self.bytes)] {
            self.out.seek(SeekFrom::Start(at))?;
            self.out.write_all(&n.to_le_bytes())?;
        }
        self.out.seek(SeekFrom::End(0))?;
        self.out.flush()?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), FileError> {
        self.flush()?;
        self.out.get_ref().sync_all()?;
        Ok(())
    }
}

/// Writes mono audio at [`RATE`]. A file with this name is always complete.
pub fn write(path: &Path, x: &[f32], format: Format, synthetic: bool) -> Result<(), FileError> {
    store::into_place(path, |part| match format {
        Format::Wav => {
            let mut w = WavWriter::create(part, synthetic)?;
            w.write(x)?;
            w.finish()
        }
        Format::Flac => write_flac(part, x, synthetic),
    })
}

/// The same into a folder, under a name that nobody else uses.
pub fn export(folder: &Path, name: &str, x: &[f32], format: Format, synthetic: bool) -> Result<PathBuf, FileError> {
    std::fs::create_dir_all(folder)?;
    let path = store::free_name(folder, name, format.extension())?;
    write(&path, x, format, synthetic).inspect_err(|_| _ = std::fs::remove_file(&path))?;
    Ok(path)
}

fn write_flac(path: &Path, x: &[f32], synthetic: bool) -> Result<(), FileError> {
    use flac_codec::encode::{FlacSampleWriter, Options};
    let failed = |e: flac_codec::Error| match e {
        flac_codec::Error::Io(e) => FileError::from(e),
        e => FileError::Io(e.to_string()),
    };
    let mut options = Options::default();
    if synthetic {
        options = options.tag("ENCODER", MADE_BY).tag("COMMENT", REMARK).tag("DIGITALSOURCETYPE", SYNTHETIC);
    }
    const FULL: f32 = 8_388_607.0;
    let mut w = FlacSampleWriter::new(BufWriter::new(File::create(path)?), options, RATE, 24, 1, Some(x.len() as u64)).map_err(failed)?;
    let mut ints = Vec::with_capacity(48_000);
    for part in x.chunks(48_000) {
        ints.clear();
        ints.extend(part.iter().map(|v| (v.clamp(-1.0, 1.0) * FULL).round() as i32));
        w.write(&ints).map_err(failed)?;
    }
    w.finalize().map_err(failed)
}

/// Whether the file says that its voice is synthetic. Any program can remove the note.
pub fn is_synthetic(path: &Path) -> Result<bool, FileError> {
    use std::io::Read;
    const NOTES: u64 = 64 * 1024;
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut ends = Vec::new();
    // In front of the audio, as we write it, or behind it, as other programs do.
    for from in [0, len.saturating_sub(NOTES)] {
        f.seek(SeekFrom::Start(from))?;
        (&mut f).take(NOTES).read_to_end(&mut ends)?;
    }
    Ok(ends.windows(SYNTHETIC.len()).any(|w| w == SYNTHETIC.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{store::Scratch, testing::speech};

    #[test]
    fn what_is_written_can_be_read_and_is_marked() {
        let dir = Scratch::new("codec");
        let x = speech(140.0, 2.0, 0.5, 1);
        for (format, tolerance) in [(Format::Wav, 0.0), (Format::Flac, 1.3e-7)] {
            for synthetic in [true, false] {
                let p = dir.path().join(format!("a.{}", format.extension()));
                write(&p, &x, format, synthetic).unwrap();
                let y = read(&p, |_| true).unwrap();
                assert_eq!((y.rate, y.samples.len()), (RATE, x.len()));
                let worst = x.iter().zip(&y.samples).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(worst <= tolerance, "{format:?}: {worst}");
                assert_eq!(is_synthetic(&p).unwrap(), synthetic);
            }
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "no temporary files stay");
    }

    #[test]
    fn a_crash_while_recording_keeps_what_was_flushed() {
        let dir = Scratch::new("crash");
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, true).unwrap();
        w.write(&[0.25; 48_000]).unwrap();
        w.flush().unwrap();
        w.write(&[0.5; 100]).unwrap();
        std::mem::forget(w);
        assert_eq!(read(&p, |_| true).unwrap().samples, vec![0.25; 48_000]);
    }

    /// One second of 500 Hz, made by other programs.
    #[test]
    fn reads_what_people_have() {
        for name in ["tone.mp3", "tone.m4a", "tone.ogg", "tone.opus", "tone.flac"] {
            let a = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files").join(name), |_| true).unwrap();
            let seconds = a.samples.len() as f32 / a.rate as f32;
            assert!((seconds - 1.0).abs() < 0.06, "{name}: {seconds} s");
            let middle = &a.samples[a.samples.len() / 4..a.samples.len() * 3 / 4];
            let turns = middle.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32;
            assert!((turns / (middle.len() as f32 / a.rate as f32) - 500.0).abs() < 5.0, "{name}");
        }
    }

    #[test]
    fn problems_have_names() {
        let dir = Scratch::new("bad");
        let p = dir.path().join("a.mp3");
        assert_eq!(read(&p, |_| true), Err(FileError::Missing));
        std::fs::write(&p, "this is not music".repeat(100)).unwrap();
        assert!(matches!(read(&p, |_| true), Err(FileError::Unreadable(_))));
        write(&p, &[0.1; 480_000], Format::Wav, false).unwrap();
        assert_eq!(read(&p, |_| false), Err(FileError::Cancelled));
    }
}
