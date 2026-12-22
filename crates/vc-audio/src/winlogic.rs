//! The decisions of the Windows backend as plain functions: error meaning, sample formats, periods,
//! clock arithmetic, device identity. No Windows types, so the tests run on every system.
//! `wasapi.rs` checks the constants against the `windows` crate at compile time.

use crate::backend::{AudioError, Cable, Direction, Transport};

// ---- errors -------------------------------------------------------------------------------------

/// The HRESULTs this crate gives a meaning to.
pub mod hr {
    const fn e(x: u32) -> i32 {
        x as i32
    }
    pub const ACCESS_DENIED: i32 = e(0x8007_0005);
    pub const NOT_FOUND: i32 = e(0x8007_0490);
    pub const RPC_UNAVAILABLE: i32 = e(0x8007_06BA);
    pub const RPC_CALL_FAILED: i32 = e(0x8007_06BE);
    pub const NOT_INITIALIZED: i32 = e(0x8889_0001);
    pub const ALREADY_INITIALIZED: i32 = e(0x8889_0002);
    pub const DEVICE_INVALIDATED: i32 = e(0x8889_0004);
    pub const BUFFER_TOO_LARGE: i32 = e(0x8889_0006);
    pub const OUT_OF_ORDER: i32 = e(0x8889_0007);
    pub const UNSUPPORTED_FORMAT: i32 = e(0x8889_0008);
    pub const DEVICE_IN_USE: i32 = e(0x8889_000A);
    pub const BUFFER_OPERATION_PENDING: i32 = e(0x8889_000B);
    pub const EXCLUSIVE_MODE_NOT_ALLOWED: i32 = e(0x8889_000E);
    pub const ENDPOINT_CREATE_FAILED: i32 = e(0x8889_000F);
    pub const SERVICE_NOT_RUNNING: i32 = e(0x8889_0010);
    pub const EXCLUSIVE_MODE_ONLY: i32 = e(0x8889_0012);
    pub const CPUUSAGE_EXCEEDED: i32 = e(0x8889_0017);
    pub const BUFFER_ERROR: i32 = e(0x8889_0018);
    pub const BUFFER_SIZE_NOT_ALIGNED: i32 = e(0x8889_0019);
    pub const INVALID_DEVICE_PERIOD: i32 = e(0x8889_0020);
    pub const RESOURCES_INVALIDATED: i32 = e(0x8889_0026);
    pub const RAW_MODE_UNSUPPORTED: i32 = e(0x8889_0027);
    pub const ENGINE_PERIODICITY_LOCKED: i32 = e(0x8889_0028);
    pub const ENGINE_FORMAT_LOCKED: i32 = e(0x8889_0029);
}

/// Names as in the documentation, for logs and messages.
pub fn hresult_name(code: i32) -> Option<&'static str> {
    Some(match code {
        hr::ACCESS_DENIED => "E_ACCESSDENIED",
        hr::NOT_FOUND => "E_NOTFOUND",
        hr::RPC_UNAVAILABLE => "RPC_S_SERVER_UNAVAILABLE",
        hr::RPC_CALL_FAILED => "RPC_S_CALL_FAILED",
        hr::NOT_INITIALIZED => "AUDCLNT_E_NOT_INITIALIZED",
        hr::ALREADY_INITIALIZED => "AUDCLNT_E_ALREADY_INITIALIZED",
        hr::DEVICE_INVALIDATED => "AUDCLNT_E_DEVICE_INVALIDATED",
        hr::BUFFER_TOO_LARGE => "AUDCLNT_E_BUFFER_TOO_LARGE",
        hr::OUT_OF_ORDER => "AUDCLNT_E_OUT_OF_ORDER",
        hr::UNSUPPORTED_FORMAT => "AUDCLNT_E_UNSUPPORTED_FORMAT",
        hr::DEVICE_IN_USE => "AUDCLNT_E_DEVICE_IN_USE",
        hr::BUFFER_OPERATION_PENDING => "AUDCLNT_E_BUFFER_OPERATION_PENDING",
        hr::EXCLUSIVE_MODE_NOT_ALLOWED => "AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED",
        hr::ENDPOINT_CREATE_FAILED => "AUDCLNT_E_ENDPOINT_CREATE_FAILED",
        hr::SERVICE_NOT_RUNNING => "AUDCLNT_E_SERVICE_NOT_RUNNING",
        hr::EXCLUSIVE_MODE_ONLY => "AUDCLNT_E_EXCLUSIVE_MODE_ONLY",
        hr::CPUUSAGE_EXCEEDED => "AUDCLNT_E_CPUUSAGE_EXCEEDED",
        hr::BUFFER_ERROR => "AUDCLNT_E_BUFFER_ERROR",
        hr::BUFFER_SIZE_NOT_ALIGNED => "AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED",
        hr::INVALID_DEVICE_PERIOD => "AUDCLNT_E_INVALID_DEVICE_PERIOD",
        hr::RESOURCES_INVALIDATED => "AUDCLNT_E_RESOURCES_INVALIDATED",
        hr::RAW_MODE_UNSUPPORTED => "AUDCLNT_E_RAW_MODE_UNSUPPORTED",
        hr::ENGINE_PERIODICITY_LOCKED => "AUDCLNT_E_ENGINE_PERIODICITY_LOCKED",
        hr::ENGINE_FORMAT_LOCKED => "AUDCLNT_E_ENGINE_FORMAT_LOCKED",
        _ => return None,
    })
}

/// What an error means for a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Unplugged, disabled or reconfigured. Release every interface and open again.
    Invalidated,
    /// The Windows audio service is down.
    ServiceDown,
    /// No data for this pass; wait for the next event.
    Transient,
    Denied,
    /// Another program has the device in exclusive mode.
    InUse,
    NotFound,
    Other,
}

pub fn classify(code: i32) -> Fault {
    match code {
        hr::DEVICE_INVALIDATED | hr::RESOURCES_INVALIDATED => Fault::Invalidated,
        hr::SERVICE_NOT_RUNNING | hr::RPC_UNAVAILABLE | hr::RPC_CALL_FAILED => Fault::ServiceDown,
        hr::BUFFER_ERROR | hr::BUFFER_OPERATION_PENDING | hr::BUFFER_TOO_LARGE => Fault::Transient,
        hr::ACCESS_DENIED => Fault::Denied,
        hr::DEVICE_IN_USE => Fault::InUse,
        hr::NOT_FOUND => Fault::NotFound,
        _ => Fault::Other,
    }
}

impl Fault {
    /// Another way of opening the same device cannot help.
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Other | Self::Transient)
    }
}

/// The error the application sees when opening `uid` failed in call `what`.
pub fn audio_error(what: &'static str, code: i32, uid: &str, d: Direction) -> AudioError {
    match classify(code) {
        // Only capture is subject to the microphone privacy switch.
        Fault::Denied if d == Direction::Input => AudioError::MicrophoneDenied,
        Fault::InUse => AudioError::InUse(uid.into()),
        Fault::NotFound => AudioError::NoSuchDevice(uid.into()),
        _ => AudioError::Os(what, code),
    }
}

// ---- sample formats -----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    F32,
    I16,
    /// Three bytes per sample.
    I24,
    /// Four bytes, of which the upper `valid` bits count.
    I32 { valid: u16 },
}

impl Sample {
    pub fn bytes(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::I24 => 3,
            Self::F32 | Self::I32 { .. } => 4,
        }
    }
}

/// Interleaved PCM. Converts from and to WAVEFORMATEX / WAVEFORMATEXTENSIBLE bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub sample: Sample,
    pub channels: u16,
    pub rate: u32,
    /// SPEAKER_xxx bits, 0 if unknown.
    pub mask: u32,
}

/// Size of WAVEFORMATEX and of WAVEFORMATEXTENSIBLE.
pub const EX: usize = 18;
pub const EXTENSIBLE: usize = 40;
/// KSDATAFORMAT_SUBTYPE_xxx after the first two bytes, which hold the old format tag.
const SUBTYPE_TAIL: [u8; 14] = [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
const TAG_PCM: u16 = 1;
const TAG_FLOAT: u16 = 3;
const TAG_EXTENSIBLE: u16 = 0xFFFE;

impl Format {
    pub fn new(sample: Sample, channels: u16, rate: u32) -> Self {
        let mask = match channels {
            1 => 0x4,
            2 => 0x3,
            4 => 0x33,
            6 => 0x3F,
            8 => 0x63F,
            _ => 0,
        };
        Self { sample, channels, rate, mask }
    }

    /// Bytes per frame.
    pub fn block(&self) -> usize {
        self.sample.bytes() * self.channels as usize
    }

    /// `b` holds the structure and the `cbSize` bytes after it. `None` for anything but the PCM
    /// layouts above.
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < EX {
            return None;
        }
        let half = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let (tag, channels, rate, align, bits, extra) = (half(0), half(2), word(4), half(12), half(14), half(16));
        let (kind, valid, mask) = if tag == TAG_EXTENSIBLE {
            if extra < 22 || b.len() < EXTENSIBLE || b[26..40] != SUBTYPE_TAIL {
                return None;
            }
            (half(24), half(18), word(20))
        } else {
            (tag, bits, 0)
        };
        // Some drivers leave the number of valid bits at zero.
        let valid = if valid == 0 || valid > bits { bits } else { valid };
        let sample = match (kind, bits) {
            (TAG_FLOAT, 32) => Sample::F32,
            (TAG_PCM, 16) => Sample::I16,
            (TAG_PCM, 24) => Sample::I24,
            (TAG_PCM, 32) => Sample::I32 { valid },
            _ => return None,
        };
        let f = Self { sample, channels, rate, mask };
        (channels > 0 && rate > 0 && align as usize == f.block()).then_some(f)
    }

    /// WAVEFORMATEXTENSIBLE.
    pub fn to_bytes(&self) -> [u8; EXTENSIBLE] {
        let (tag, valid) = match self.sample {
            Sample::F32 => (TAG_FLOAT, 32),
            Sample::I16 => (TAG_PCM, 16),
            Sample::I24 => (TAG_PCM, 24),
            Sample::I32 { valid } => (TAG_PCM, valid),
        };
        let mut b = [0; EXTENSIBLE];
        let mut put = |at: usize, x: &[u8]| b[at..at + x.len()].copy_from_slice(x);
        put(0, &TAG_EXTENSIBLE.to_le_bytes());
        put(2, &self.channels.to_le_bytes());
        put(4, &self.rate.to_le_bytes());
        put(8, &(self.rate * self.block() as u32).to_le_bytes());
        put(12, &(self.block() as u16).to_le_bytes());
        put(14, &(self.sample.bytes() as u16 * 8).to_le_bytes());
        put(16, &22u16.to_le_bytes());
        put(18, &valid.to_le_bytes());
        put(20, &self.mask.to_le_bytes());
        put(24, &tag.to_le_bytes());
        put(26, &SUBTYPE_TAIL);
        b
    }

    /// Indices of front left and front right, or the first two channels. A mono device gives the
    /// same index twice.
    pub fn stereo_pair(&self) -> [usize; 2] {
        // Channels are stored in the order of the mask bits, so these two come first when present.
        let only_one_front = matches!(self.mask & 3, 1 | 2);
        [0, if only_one_front { 0 } else { (self.channels as usize - 1).min(1) }]
    }
}

/// Copies channel `ch` of interleaved `data` to `out`, both holding the same number of frames.
pub fn take_channel(f: &Format, data: &[u8], ch: usize, out: &mut [f32]) {
    let at = ch.min(f.channels as usize - 1) * f.sample.bytes();
    let frames = data.chunks_exact(f.block()).zip(out);
    match f.sample {
        Sample::F32 => frames.for_each(|(x, o)| *o = f32::from_le_bytes([x[at], x[at + 1], x[at + 2], x[at + 3]])),
        Sample::I16 => frames.for_each(|(x, o)| *o = i16::from_le_bytes([x[at], x[at + 1]]) as f32 / 32768.0),
        Sample::I24 => frames.for_each(|(x, o)| *o = (i32::from_le_bytes([0, x[at], x[at + 1], x[at + 2]]) >> 8) as f32 / 8_388_608.0),
        Sample::I32 { .. } => frames.for_each(|(x, o)| *o = i32::from_le_bytes([x[at], x[at + 1], x[at + 2], x[at + 3]]) as f32 / 2_147_483_648.0),
    }
}

/// Writes `mono` to both channels of `pair` and silence to the others. Not-a-number becomes silence.
pub fn put_pair(f: &Format, mono: &[f32], pair: [usize; 2], out: &mut [u8]) {
    fn each<const N: usize>(f: &Format, mono: &[f32], pair: [usize; 2], out: &mut [u8], code: impl Fn(f32) -> [u8; N]) {
        out.fill(0);
        for (y, m) in out.chunks_exact_mut(f.block()).zip(mono) {
            let s = code(if m.is_nan() { 0.0 } else { m.clamp(-1.0, 1.0) });
            for c in pair {
                y[c * N..(c + 1) * N].copy_from_slice(&s);
            }
        }
    }
    // Casts to integers saturate, so +1.0 becomes the largest value and does not wrap.
    match f.sample {
        Sample::F32 => each(f, mono, pair, out, |x| x.to_le_bytes()),
        Sample::I16 => each(f, mono, pair, out, |x| ((x * 32768.0).round() as i16).to_le_bytes()),
        Sample::I24 => each(f, mono, pair, out, |x| {
            let b = ((x * 8_388_608.0).round() as i32).min(8_388_607).to_le_bytes();
            [b[0], b[1], b[2]]
        }),
        Sample::I32 { valid } => {
            let keep = u32::MAX.checked_shl(32 - valid.clamp(1, 32) as u32).unwrap_or(0) as i32;
            each(f, mono, pair, out, move |x| ((x * 2_147_483_648.0) as i32 & keep).to_le_bytes())
        }
    }
}

/// Formats to try in exclusive mode, best first. `device` is what the user chose in the control
/// panel, `mix` is what the engine uses.
pub fn exclusive_candidates(mix: &Format, device: Option<Format>) -> Vec<Format> {
    let mut v: Vec<Format> = device.into_iter().collect();
    for r in [mix.rate, 48000, 44100, 96000] {
        for c in [mix.channels, 2, 1] {
            for s in [Sample::F32, Sample::I32 { valid: 32 }, Sample::I32 { valid: 24 }, Sample::I24, Sample::I16] {
                let mask = if c == mix.channels { mix.mask } else { Format::new(s, c, r).mask };
                let f = Format { sample: s, channels: c, rate: r, mask };
                if !v.contains(&f) {
                    v.push(f);
                }
            }
        }
    }
    v
}

// ---- periods ------------------------------------------------------------------------------------

/// IAudioClient3::GetSharedModeEnginePeriod, in frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Periods {
    pub default: u32,
    pub fundamental: u32,
    pub min: u32,
    pub max: u32,
}

/// The shortest legal engine period of at least `asked` frames (0 asks for the shortest). `None`
/// when that is not below the default period: then a plain IAudioClient does the same without
/// forcing a period on every other program that uses the device.
pub fn low_latency_period(asked: u32, p: &Periods) -> Option<u32> {
    if p.fundamental == 0 || p.min == 0 {
        return None;
    }
    let period = asked.max(p.min).checked_next_multiple_of(p.fundamental)?;
    (period < p.default && period <= p.max).then_some(period)
}

/// The next longer period after trouble at `period`, up to the default.
pub fn longer_period(period: u32, default: u32) -> u32 {
    period.saturating_mul(2).min(default)
}

/// REFERENCE_TIME, 100 ns units, with the rounding the documentation prescribes for the retry after
/// AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED.
pub fn frames_to_hns(frames: u32, rate: u32) -> i64 {
    (10_000.0 * 1000.0 / rate as f64 * frames as f64 + 0.5) as i64
}

pub fn hns_to_frames(hns: i64, rate: u32) -> u32 {
    (hns.max(0) as f64 * 1e-7 * rate as f64).round() as u32
}

/// Buffer length to ask for in exclusive mode.
pub fn exclusive_hns(asked: u32, minimum_hns: i64, rate: u32) -> i64 {
    frames_to_hns(asked, rate).max(minimum_hns)
}

// ---- time ---------------------------------------------------------------------------------------

/// QueryPerformanceCounter ticks to seconds. Whole seconds are split off first, so nothing is lost
/// after months of uptime.
pub fn qpc_seconds(ticks: i64, frequency: i64) -> f64 {
    (ticks / frequency) as f64 + (ticks % frequency) as f64 / frequency as f64
}

/// WASAPI reports the same clock in units of 100 ns.
pub fn hns_seconds(hns: u64) -> f64 {
    (hns / 10_000_000) as f64 + (hns % 10_000_000) as f64 * 1e-7
}

pub const FLAG_DISCONTINUITY: u32 = 1;
pub const FLAG_SILENT: u32 = 2;
pub const FLAG_TIMESTAMP_ERROR: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub sample_time: f64,
    pub host_time: f64,
    /// Capture: audio was lost before this packet. Playback: the device had run out of audio.
    pub gap: bool,
}

/// Turns packet positions and timestamps into the timeline `InputSink` expects. Real drivers count
/// positions wrongly, repeat them, or stamp packets with another clock, so a position step is only
/// believed when the clock agrees.
pub struct CaptureTimeline {
    rate: f64,
    sample: f64,
    /// Device position and time expected of the next packet.
    next: Option<(u64, f64)>,
}

/// Longest believable time between recording and delivery. Chromium distrusts beyond 0.5 s, too.
const MAX_AGE: f64 = 0.5;
/// Timestamps wander by less than this; a larger step is lost audio.
const REAL_GAP: f64 = 0.005;

impl CaptureTimeline {
    pub fn new(rate: f64) -> Self {
        Self { rate, sample: 0.0, next: None }
    }

    pub fn place(&mut self, frames: u32, flags: u32, position: u64, qpc_hns: u64, now: f64) -> Placed {
        let length = frames as f64 / self.rate;
        let stamped = hns_seconds(qpc_hns);
        let valid = flags & FLAG_TIMESTAMP_ERROR == 0 && (-0.001..MAX_AGE).contains(&(now - stamped));
        let mut placed = Placed { sample_time: self.sample, host_time: stamped, gap: false };
        match self.next {
            None if !valid => placed.host_time = now - length,
            None => {}
            Some((position_due, due)) => {
                let lost = position.saturating_sub(position_due) as f64;
                if !valid {
                    // Carry on from the last good packet, unless that has become absurd.
                    let next = due + lost / self.rate;
                    placed.host_time = if (now - next).abs() < MAX_AGE { next } else { now - length };
                }
                let late = placed.host_time - due;
                let agree = (late - lost / self.rate).abs() < REAL_GAP;
                let skipped = if position == position_due {
                    0.0
                } else if lost > 0.0 && agree {
                    lost
                } else if late > REAL_GAP {
                    // The clock says audio is missing and the position is of no use.
                    (late * self.rate).round()
                } else {
                    0.0
                };
                placed.gap = skipped > 0.0;
                placed.sample_time += skipped;
            }
        }
        self.sample = placed.sample_time + frames as f64;
        self.next = Some((position + frames as u64, placed.host_time + length));
        placed
    }
}

/// Predicts when a frame written now will be heard, from IAudioClock readings.
pub struct PlaybackTimeline {
    rate: f64,
    /// Units of the device position per second.
    frequency: f64,
    /// Newest reading at which the position had moved: frames played, and when.
    anchor: Option<(f64, f64)>,
    last_position: u64,
    /// Added to the frame count so that a break in the timeline is visible as a jump.
    offset: f64,
    measured: bool,
    /// Assumed time from an empty queue to the ear while the clock stands still.
    pipeline: f64,
    /// Smallest recent difference between clock and position, and by how much a new one may exceed
    /// it before we conclude that the device played nothing for a while.
    base: Option<f64>,
    stall: f64,
}

/// A position that has not moved for this long belongs to a clock that is not running.
const STALE: f64 = 0.1;
/// Wireless headsets need up to about a third of a second.
const MAX_LEAD: f64 = 1.0;
/// Two clocks differ by less than this.
const MAX_DRIFT: f64 = 1e-3;

impl PlaybackTimeline {
    /// `latency` is the assumed time from an empty queue to the ear, `stall` the pause that counts
    /// as an interruption, both in seconds.
    pub fn new(rate: f64, frequency: u64, latency: f64, stall: f64) -> Self {
        Self { rate, frequency: frequency.max(1) as f64, anchor: None, last_position: 0, offset: 0.0, measured: false, pipeline: latency, base: None, stall }
    }

    /// Time stamp for frame number `written`, the first one not in the buffer yet. `queued` frames
    /// are waiting in the buffer. `reading` is the position and its time in 100 ns.
    pub fn place(&mut self, reading: Option<(u64, u64)>, queued: u32, written: u64, now: f64) -> Placed {
        let mut stalled = false;
        if let Some((p, t)) = reading {
            // While the position stands still, the older reading is the true one: some drivers
            // update it rarely but always return the current time.
            if p > self.last_position {
                self.last_position = p;
                let t = hns_seconds(t);
                let new = ((now - t).abs() < STALE).then_some((p as f64 / self.frequency * self.rate, t));
                if let Some((f1, t1)) = new {
                    // A pause shows up in pieces, so compare with the past and not with the last reading.
                    let behind = t1 - f1 / self.rate;
                    let drift = self.anchor.map_or(0.0, |(_, t0)| (t1 - t0) * MAX_DRIFT);
                    let base = self.base.map_or(behind, |b| behind.min(b + drift));
                    stalled = behind - base > self.stall;
                    self.base = Some(if stalled { behind } else { base });
                }
                self.anchor = new;
            }
        }
        if self.anchor.is_some_and(|(_, t)| now - t > STALE) {
            self.anchor = None;
        }
        let predicted = self.anchor.map(|(frames, t)| t + (written as f64 - frames) / self.rate);
        // Everything written has been played: the stream has stopped until the next frame arrives.
        let dry = queued == 0 && predicted.is_some_and(|t| t < now);
        let good = predicted.filter(|t| !dry && (now - 0.005..now + MAX_LEAD).contains(t));
        if dry {
            (self.anchor, self.base) = (None, None);
        }
        if let Some(t) = good {
            self.pipeline = (t - now - queued as f64 / self.rate).max(0.0);
        }
        if good.is_some() != self.measured {
            self.measured = good.is_some();
            self.offset += self.rate;
        }
        let host_time = good.unwrap_or(now + queued as f64 / self.rate + self.pipeline);
        Placed { sample_time: written as f64 + self.offset, host_time, gap: dry || stalled }
    }
}

/// How much audio to keep queued in a shared-mode buffer: one period by nature, one more to survive
/// a late wake-up, and more after an underrun. What has not been needed for a while is given back.
#[derive(Clone, Debug)]
pub struct Queue {
    period: u32,
    buffer: u32,
    start: u32,
    target: u32,
    calm: f64,
}

/// Short periods leave little time to react; long ones are themselves the reserve.
const SPARE_BELOW_SECONDS: f64 = 0.005;
const CALM_SECONDS: f64 = 60.0;

impl Queue {
    pub fn new(period: u32, buffer: u32, rate: f64) -> Self {
        let spare = if (period as f64) < SPARE_BELOW_SECONDS * rate { period } else { 0 };
        let start = (period + spare).min(buffer);
        Self { period, buffer, start, target: start, calm: 0.0 }
    }
    pub fn target(&self) -> u32 {
        self.target
    }
    /// Frames to write in this pass. `elapsed` is the time since the last one.
    pub fn frames(&mut self, queued: u32, underrun: bool, elapsed: f64) -> u32 {
        if underrun {
            self.calm = 0.0;
            self.target = (self.target + self.period).min(self.buffer);
        } else {
            self.calm += elapsed;
            if self.calm > CALM_SECONDS {
                self.calm = 0.0;
                self.target = self.target.saturating_sub(self.period).max(self.start);
            }
        }
        self.target.saturating_sub(queued).min(self.buffer.saturating_sub(queued))
    }
}

/// Notices that a device cannot keep up with a short period. Other projects found drivers that
/// distort or drop audio only in low-latency shared mode, so this must not be left to the user.
pub struct Health {
    gaps: [f64; Self::GAPS],
    n: usize,
    started: f64,
    rate: f64,
    frames: f64,
    since: f64,
    /// Deviation in the window before.
    before: f64,
}

impl Health {
    const GAPS: usize = 6;
    const WINDOW: f64 = 20.0;
    const SETTLE: f64 = 1.0;

    pub fn new(rate: f64, now: f64) -> Self {
        Self { gaps: [f64::NEG_INFINITY; Self::GAPS], n: 0, started: now, rate, frames: 0.0, since: now + Self::SETTLE, before: 0.0 }
    }
    /// True when gaps are frequent.
    pub fn gap(&mut self, now: f64) -> bool {
        if now - self.started < Self::SETTLE {
            return false;
        }
        self.gaps[self.n % Self::GAPS] = now;
        self.n += 1;
        now - self.gaps[self.n % Self::GAPS] < Self::WINDOW
    }
    /// True when the device delivers or takes audio at a wrong speed: more than 2 % off in the same
    /// direction, twice 2 s in a row. A single stall is not that.
    pub fn speed(&mut self, frames: u32, now: f64) -> bool {
        if now < self.since {
            return false;
        }
        self.frames += frames as f64;
        let t = now - self.since;
        if t < 2.0 {
            return false;
        }
        let off = self.frames / t / self.rate - 1.0;
        let before = std::mem::replace(&mut self.before, off);
        (self.frames, self.since) = (0.0, now);
        off.min(before) > 0.02 || off.max(before) < -0.02
    }
}

// ---- identity -----------------------------------------------------------------------------------

/// Text up to the first NUL.
pub fn from_wide(x: &[u16]) -> String {
    String::from_utf16_lossy(&x[..x.iter().position(|c| *c == 0).unwrap_or(x.len())])
}

/// NUL-terminated. A NUL inside ends the text early, as Windows would read it.
pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().take_while(|c| *c != 0).chain([0]).collect()
}

/// A REG_MULTI_SZ: strings, each with its NUL, then an empty one.
pub fn from_wide_list(x: &[u16]) -> Vec<String> {
    x.split(|c| *c == 0).take_while(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

/// The identity to remember. Endpoint ids change with driver and Windows updates; since Windows 11
/// 24H2 there is a second id that should survive them, and `GetDevice` accepts both. Neither may be
/// parsed or changed.
pub fn uid(stable: Option<String>, endpoint: String) -> String {
    stable.filter(|s| !s.is_empty()).unwrap_or(endpoint)
}

/// EndpointFormFactor values used below.
const FORM_REMOTE: u32 = 0;
const FORM_SPDIF: u32 = 8;
const FORM_DISPLAY: u32 = 9;

/// The enumerator (bus) part of a device instance id, in capitals.
fn bus(instance: &str) -> String {
    instance.split('\\').next().unwrap_or("").to_ascii_uppercase()
}

/// `adapter` is the device instance id of the audio adapter behind an endpoint.
pub fn transport(adapter: &str, form: u32) -> Transport {
    let b = bus(adapter);
    match b.as_str() {
        "HDAUDIO" | "INTELAUDIO" | "SOUNDWIRE" | "ACPI" | "PCI" if form != FORM_SPDIF && form != FORM_DISPLAY => Transport::BuiltIn,
        "USB" => Transport::Usb,
        "ROOT" | "SWD" | "SW" => Transport::Virtual,
        _ if b.starts_with("BTH") => Transport::Bluetooth,
        _ if form == FORM_REMOTE => Transport::Virtual,
        _ => Transport::Other(form),
    }
}

/// What cable detection looks at.
#[derive(Clone, Debug, PartialEq)]
pub struct EndpointFacts {
    pub uid: String,
    pub direction: Direction,
    /// "CABLE Output (VB-Audio Virtual Cable)". Users can change it.
    pub name: String,
    /// "CABLE Output". Users can change it.
    pub description: String,
    /// Device instance id of the adapter. Both ends of a cable have the same.
    pub adapter: String,
    /// From the driver's INF file; nobody changes these.
    pub hardware_ids: Vec<String>,
}

/// Hardware ids, lower case, of drivers known to pass playback straight to their microphone.
/// VB-CABLE's is VBAudioVACWDM; its A to D siblings share the first part.
const KNOWN_CABLES: [&str; 1] = ["vbaudiovac"];

fn is_known_cable(ids: &[String]) -> bool {
    ids.iter().any(|h| {
        let h = h.rsplit('\\').next().unwrap_or("").to_ascii_lowercase();
        KNOWN_CABLES.iter().any(|k| h.starts_with(k))
    })
}

/// A description without the words that tell the two ends apart.
fn stem(description: &str) -> String {
    let lower = description.to_lowercase();
    let words = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    words.filter(|w| !["input", "output", "in", "out", "speakers", "speaker", "microphone", "mic", "line"].contains(w)).collect::<Vec<_>>().join(" ")
}

/// Finds software adapters with a playback and a recording end, by who installed them and not by
/// what they are called. The known ones come first; the others may be mixers or noise filters, so
/// they are only offered, never chosen automatically.
pub fn find_cables(all: &[EndpointFacts]) -> Vec<Cable> {
    let mut found = Vec::new();
    for mic in all.iter().filter(|e| e.direction == Direction::Input && transport(&e.adapter, 1) == Transport::Virtual) {
        let same = |e: &&EndpointFacts| e.adapter.eq_ignore_ascii_case(&mic.adapter);
        let sinks: Vec<_> = all.iter().filter(same).filter(|e| e.direction == Direction::Output).collect();
        let mics = all.iter().filter(same).filter(|e| e.direction == Direction::Input).count();
        let known = is_known_cable(&mic.hardware_ids);
        let sink = match sinks.as_slice() {
            [one] if mics == 1 => Some(*one),
            // Several ends on one adapter: go by the description. A known driver with a single
            // microphone feeds it from every end: take the plain one, and always the same one,
            // because Windows lists them in any order.
            many => {
                let named = many.iter().find(|s| stem(&s.description) == stem(&mic.description));
                let plain = || many.iter().min_by_key(|s| (s.description.contains("16"), &s.uid)).filter(|_| known && mics == 1);
                named.or_else(plain).copied()
            }
        };
        if let Some(s) = sink {
            found.push(Cable { sink: s.uid.clone(), mic: mic.uid.clone(), name: mic.name.clone(), known });
        }
    }
    found.sort_by(|a, b| (!a.known, &a.name).cmp(&(!b.known, &b.name)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_survive_the_wire() {
        for sample in [Sample::F32, Sample::I16, Sample::I24, Sample::I32 { valid: 32 }, Sample::I32 { valid: 24 }] {
            for (channels, rate) in [(1, 44100), (2, 48000), (6, 96000), (8, 192000), (3, 48000)] {
                let f = Format::new(sample, channels, rate);
                assert_eq!(Format::parse(&f.to_bytes()), Some(f));
            }
        }
    }

    #[test]
    fn known_format_bytes() {
        // The usual mix format: 32-bit float, stereo, 48 kHz, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT.
        let b = [
            0xFE, 0xFF, 2, 0, 0x80, 0xBB, 0, 0, 0x00, 0xDC, 5, 0, 8, 0, 32, 0, 22, 0, 32, 0, 3, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71,
        ];
        assert_eq!(Format::new(Sample::F32, 2, 48000).to_bytes(), b);
        // Plain WAVEFORMATEX, 16 bit, mono, 44.1 kHz.
        let b = [1, 0, 1, 0, 0x44, 0xAC, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0, 0, 0];
        assert_eq!(Format::parse(&b), Some(Format { sample: Sample::I16, channels: 1, rate: 44100, mask: 0 }));
        assert_eq!(Format::parse(&b[..17]), None);
        let edit = |i: usize, x: u8| { let mut b = b; b[i] = x; Format::parse(&b) };
        assert_eq!((edit(0, 0x55), edit(14, 8), edit(12, 4), edit(2, 0)), (None, None, None, None), "MP3, 8 bit, wrong frame size, no channels");
        // Extensible, but not PCM (an AC-3 passthrough subtype), or cut short.
        let mut x = Format::new(Sample::I16, 2, 48000).to_bytes();
        assert_eq!(Format::parse(&x[..30]), None);
        x[30] = 9;
        assert_eq!(Format::parse(&x), None);
        // Zero valid bits, as some drivers write.
        let mut x = Format::new(Sample::I32 { valid: 24 }, 2, 48000).to_bytes();
        x[18] = 0;
        assert_eq!(Format::parse(&x).unwrap().sample, Sample::I32 { valid: 32 });
    }

    #[test]
    fn samples_go_to_the_right_channel_with_the_right_value() {
        let x = [0.0f32, 0.5, -0.5, 1.0, -1.0, 0.123_456_7, f32::NAN, 9.0];
        for (sample, step) in [(Sample::F32, 0.0f32), (Sample::I16, 1.0 / 32768.0), (Sample::I24, 2.0 / 8_388_608.0), (Sample::I32 { valid: 24 }, 2.0 / 8_388_608.0), (Sample::I32 { valid: 32 }, 1e-7)] {
            for channels in [1u16, 2, 6] {
                let f = Format::new(sample, channels, 48000);
                let mut b = vec![0xAA; x.len() * f.block()];
                put_pair(&f, &x, f.stereo_pair(), &mut b);
                let mut y = [9.0f32; 8];
                for c in 0..channels as usize {
                    take_channel(&f, &b, c, &mut y);
                    for (a, b) in x.iter().zip(y) {
                        let want = if c > 1 || a.is_nan() { 0.0 } else { a.clamp(-1.0, 1.0) };
                        assert!((want - b).abs() <= step, "{sample:?} {channels} channels, channel {c}: {want} became {b}");
                    }
                }
            }
        }
        let f = Format::new(Sample::I32 { valid: 24 }, 1, 48000);
        let mut b = [0u8; 4];
        put_pair(&f, &[0.3], [0, 0], &mut b);
        assert_eq!(b[0], 0, "bits beyond the valid ones stay clear");
        put_pair(&Format::new(Sample::I24, 1, 48000), &[1.0], [0, 0], &mut b[..3]);
        assert_eq!(&b[..3], [0xFF, 0xFF, 0x7F], "full scale does not wrap");
    }

    #[test]
    fn stereo_pairs() {
        let pair = |channels, mask| Format { sample: Sample::F32, channels, rate: 48000, mask }.stereo_pair();
        assert_eq!((pair(1, 4), pair(2, 3), pair(8, 0x63F), pair(2, 0), pair(1, 0)), ([0, 0], [0, 1], [0, 1], [0, 1], [0, 0]));
        // Front left only, then low frequency: the subwoofer gets nothing.
        assert_eq!(pair(2, 0x9), [0, 0]);
    }

    #[test]
    fn exclusive_formats_start_with_the_users_choice() {
        let mix = Format::new(Sample::F32, 2, 48000);
        let chosen = Format::new(Sample::I24, 2, 96000);
        let v = exclusive_candidates(&mix, Some(chosen));
        assert_eq!((v[0], v[1]), (chosen, mix));
        assert!(v.contains(&Format::new(Sample::I16, 1, 44100)));
        let mut seen = Vec::new();
        assert!(v.iter().all(|f| { let new = !seen.contains(f); seen.push(*f); new }), "no format twice");
    }

    #[test]
    fn periods() {
        // The example in the documentation, 44.1 kHz.
        let doc = Periods { default: 448, fundamental: 4, min: 48, max: 448 };
        assert_eq!(low_latency_period(0, &doc), Some(48));
        assert_eq!(low_latency_period(98, &doc), Some(100));
        assert_eq!(low_latency_period(128, &doc), Some(128));
        assert_eq!(low_latency_period(448, &doc), None, "the default needs no special stream");
        assert_eq!(low_latency_period(1000, &doc), None);
        // The inbox HD Audio driver.
        let hda = Periods { default: 480, fundamental: 32, min: 128, max: 480 };
        assert_eq!((low_latency_period(0, &hda), low_latency_period(130, &hda), low_latency_period(470, &hda)), (Some(128), Some(160), None));
        // A driver with one period only, and nonsense.
        assert_eq!(low_latency_period(0, &Periods { default: 480, fundamental: 480, min: 480, max: 480 }), None);
        assert_eq!(low_latency_period(0, &Periods { default: 480, fundamental: 0, min: 0, max: 0 }), None);
        assert_eq!(low_latency_period(u32::MAX, &hda), None);
        assert_eq!((longer_period(128, 480), longer_period(256, 480), longer_period(480, 480)), (256, 480, 480));
    }

    #[test]
    fn durations() {
        assert_eq!((frames_to_hns(480, 48000), frames_to_hns(128, 48000), frames_to_hns(441, 44100), frames_to_hns(144, 44100)), (100_000, 26_667, 100_000, 32_653));
        for rate in [44100, 48000, 88200, 96000, 192000] {
            for n in 1..5000 {
                assert_eq!(hns_to_frames(frames_to_hns(n, rate), rate), n);
            }
        }
        assert_eq!((exclusive_hns(0, 30_000, 48000), exclusive_hns(480, 30_000, 48000)), (30_000, 100_000));
        assert_eq!(hns_to_frames(-5, 48000), 0);
    }

    #[test]
    fn both_clocks_agree_after_a_year() {
        // 10 MHz as on most PCs, 24 MHz as on ARM, 3.6 GHz as on old ones.
        for f in [10_000_000i64, 24_000_000, 3_579_545, 3_600_000_000] {
            let ticks = f * 86400 * 365 + f / 3;
            let hns = (ticks as i128 * 10_000_000 / f as i128) as u64;
            assert!((qpc_seconds(ticks, f) - hns_seconds(hns)).abs() < 2e-7);
            assert!(qpc_seconds(ticks + f / 10_000, f) - qpc_seconds(ticks, f) > 0.99e-4);
        }
    }

    #[test]
    fn errors_say_what_to_do() {
        let e = |code, d| audio_error("IAudioClient::Initialize", code, "id", d);
        assert_eq!(e(hr::ACCESS_DENIED, Direction::Input), AudioError::MicrophoneDenied);
        assert_eq!(e(hr::ACCESS_DENIED, Direction::Output), AudioError::Os("IAudioClient::Initialize", hr::ACCESS_DENIED));
        assert_eq!(e(hr::DEVICE_IN_USE, Direction::Output), AudioError::InUse("id".into()));
        assert_eq!(e(hr::NOT_FOUND, Direction::Output), AudioError::NoSuchDevice("id".into()));
        assert_eq!(e(hr::DEVICE_INVALIDATED, Direction::Output).to_string(), "IAudioClient::Initialize failed: 0x88890004 (AUDCLNT_E_DEVICE_INVALIDATED)");
        assert_eq!(AudioError::Os("x", 0x7768_6F3F).to_string(), "x failed: 2003332927 ('who?')");
        assert!(classify(hr::SERVICE_NOT_RUNNING).is_final() && !classify(hr::ENGINE_PERIODICITY_LOCKED).is_final());
        assert_eq!((classify(hr::BUFFER_ERROR), classify(hr::RESOURCES_INVALIDATED)), (Fault::Transient, Fault::Invalidated));
    }

    #[test]
    fn identity() {
        assert_eq!(from_wide(&to_wide("{0.0.1.00000000}.{ä}")), "{0.0.1.00000000}.{ä}");
        assert_eq!((from_wide(&[]), to_wide("a\0b"), from_wide(&[0x61, 0, 0x62])), (String::new(), vec![0x61, 0], "a".to_string()));
        let list: Vec<u16> = "USB\\A\0USB\\B\0\0".encode_utf16().collect();
        assert_eq!(from_wide_list(&list), ["USB\\A", "USB\\B"]);
        assert!(from_wide_list(&[]).is_empty() && from_wide_list(&[0, 0]).is_empty());
        assert_eq!((uid(Some("s".into()), "e".into()), uid(None, "e".into()), uid(Some("".into()), "e".into())), ("s".into(), "e".into(), "e".to_string()));
        for (id, form, want) in [
            ("HDAUDIO\\FUNC_01&VEN_10EC\\4&1", 1, Transport::BuiltIn), ("HDAUDIO\\FUNC_01&VEN_8086\\4&1", 9, Transport::Other(9)), ("INTELAUDIO\\X\\1", 4, Transport::BuiltIn),
            ("USB\\VID_0D8C&PID_0014&MI_00\\7&2", 4, Transport::Usb), ("BTHENUM\\{0000110b}\\7&1", 3, Transport::Bluetooth), ("BTHHFENUM\\BthHFPAudio\\8&1", 5, Transport::Bluetooth),
            ("root\\media\\0000", 1, Transport::Virtual), ("", 0, Transport::Virtual), ("", 1, Transport::Other(1)),
        ] {
            assert_eq!(transport(id, form), want, "{id}");
        }
    }

    fn end(d: Direction, uid: &str, name: &str, adapter: &str, hw: &str) -> EndpointFacts {
        let description = name.split(" (").next().unwrap().into();
        EndpointFacts { uid: uid.into(), direction: d, name: name.into(), description, adapter: adapter.into(), hardware_ids: vec![hw.into()] }
    }

    #[test]
    fn cables_are_found_by_their_driver() {
        use Direction::*;
        let mut all = vec![
            end(Output, "spk", "Speakers (Realtek(R) Audio)", "HDAUDIO\\FUNC_01\\4&1", "HDAUDIO\\FUNC_01"),
            end(Input, "mic", "Microphone (Realtek(R) Audio)", "HDAUDIO\\FUNC_01\\4&1", "HDAUDIO\\FUNC_01"),
            end(Input, "nvm", "Microphone (NVIDIA Broadcast)", "ROOT\\MEDIA\\0001", "ROOT\\NVBROADCAST"),
            end(Output, "nvs", "Speakers (NVIDIA Broadcast)", "ROOT\\MEDIA\\0001", "ROOT\\NVBROADCAST"),
            end(Output, "ci", "CABLE Input (VB-Audio Virtual Cable)", "ROOT\\MEDIA\\0000", "VBAudioVACWDM"),
            end(Output, "ci16", "CABLE In 16ch (VB-Audio Virtual Cable)", "ROOT\\MEDIA\\0000", "VBAudioVACWDM"),
            end(Input, "co", "CABLE Output (VB-Audio Virtual Cable)", "root\\media\\0000", "VBAudioVACWDM"),
        ];
        let c = find_cables(&all);
        assert_eq!(c.len(), 2, "a sound card is not a cable: {c:?}");
        assert_eq!(c[0], Cable { sink: "ci".into(), mic: "co".into(), name: "CABLE Output (VB-Audio Virtual Cable)".into(), known: true });
        assert!(c[1].mic == "nvm" && c[1].sink == "nvs" && !c[1].known, "offered, never chosen automatically");
        // Renamed by the user, both ends: still found.
        all[4] = end(Output, "ci", "Stimme", "ROOT\\MEDIA\\0000", "VBAudioVACWDM");
        all[6] = end(Input, "co", "Discord (x)", "ROOT\\MEDIA\\0000", "VBAudioVACWDM");
        assert!(matches!(&find_cables(&all)[0], Cable { sink, mic, known: true, .. } if sink == "ci" && mic == "co"));
        // VB-CABLE Pack46 as Windows Server 2025 really lists it, in both orders seen.
        let pack46 = |first: usize| {
            let ends = [("Speakers (VB-Audio Virtual Cable)", "z"), ("CABLE In 16 Ch (VB-Audio Virtual Cable)", "a")];
            let (x, y) = (ends[first], ends[1 - first]);
            [(Output, x.1, x.0), (Output, y.1, y.0), (Input, "co", "CABLE Output (VB-Audio Virtual Cable)")].map(|(d, id, n)| end(d, id, n, "ROOT\\MEDIA\\0000", "VBAudioVACWDM"))
        };
        assert_eq!((find_cables(&pack46(0))[0].sink.as_str(), find_cables(&pack46(1))[0].sink.as_str()), ("z", "z"));
        // Three cables on one adapter, in any order.
        let lines: Vec<_> = [3, 1, 2]
            .iter()
            .map(|n| end(Output, &format!("o{n}"), &format!("Line {n} (Virtual Audio Cable)"), "ROOT\\MEDIA\\0003", "V"))
            .chain([2, 3, 1].iter().map(|n| end(Input, &format!("i{n}"), &format!("Line {n} (Virtual Audio Cable)"), "ROOT\\MEDIA\\0003", "V")))
            .collect();
        let c = find_cables(&lines);
        assert_eq!(c.iter().map(|c| (c.sink.as_str(), c.mic.as_str())).collect::<Vec<_>>(), [("o1", "i1"), ("o2", "i2"), ("o3", "i3")]);
        // A mixer whose ends do not belong together, and one end alone.
        let mixer = [end(Output, "a", "Voicemeeter Input (V)", "ROOT\\MEDIA\\0004", "V"), end(Input, "b", "Voicemeeter Out B1 (V)", "ROOT\\MEDIA\\0004", "V"), end(Input, "c", "Voicemeeter Out B2 (V)", "ROOT\\MEDIA\\0004", "V")];
        assert!(find_cables(&mixer).is_empty() && find_cables(&mixer[..1]).is_empty() && find_cables(&mixer[1..]).is_empty());
    }
}
