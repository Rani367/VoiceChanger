//! The hardware abstraction. `coreaudio::CoreAudio` on macOS, `wasapi::Wasapi` on Windows and
//! [`crate::sim::SimBackend`] implement it.
//!
//! Real-time rules for [`InputSink::capture`] and [`OutputSource::render`]: they run on the device's
//! IO thread, so no locks, allocation, logging or system calls. Everything else runs on ordinary
//! threads.

use crate::{VIRTUAL_MIC_UID, VIRTUAL_SINK_UID};
use std::{fmt, sync::Arc, sync::mpsc::Receiver, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    BuiltIn,
    Usb,
    Bluetooth,
    Virtual,
    Aggregate,
    Other(u32),
}

/// One direction of a device. Frame counts are at the device's nominal rate.
#[derive(Clone, Debug, PartialEq)]
pub struct Endpoint {
    pub channels: u32,
    pub device_latency: u32,
    pub safety_offset: u32,
    pub stream_latency: u32,
    pub buffer_frames: u32,
    pub buffer_range: (u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    /// Stable identity. Store this, never the HAL's numeric id.
    pub uid: String,
    pub name: String,
    pub manufacturer: String,
    pub transport: Transport,
    pub hidden: bool,
    pub rate: f64,
    /// Devices with the same non-zero domain share one clock.
    pub clock_domain: u32,
    pub input: Option<Endpoint>,
    pub output: Option<Endpoint>,
}

impl DeviceInfo {
    pub fn endpoint(&self, d: Direction) -> Option<&Endpoint> {
        match d {
            Direction::Input => self.input.as_ref(),
            Direction::Output => self.output.as_ref(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct StreamConfig {
    pub uid: String,
    pub buffer_frames: u32,
    /// Which input channel carries the voice, from 0. Outputs play to the preferred stereo pair.
    pub channel: u32,
}

/// What an open stream really got.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamInfo {
    pub uid: String,
    pub name: String,
    pub direction: Direction,
    pub transport: Transport,
    pub rate: f64,
    pub clock_domain: u32,
    pub endpoint: Endpoint,
    /// How the stream was opened, for diagnostics: mode, sample format, what had to be given up.
    pub detail: String,
}

impl StreamInfo {
    pub fn seconds(&self, frames: u32) -> f64 {
        frames as f64 / self.rate
    }
    /// Fixed latency beyond the timestamps: converters, DSP and radio links.
    pub fn hardware_latency(&self) -> f64 {
        self.seconds(self.endpoint.device_latency + self.endpoint.stream_latency)
    }
}

/// Timing of one IO block. Times are seconds of the host clock.
#[derive(Clone, Copy, Debug)]
pub struct BlockTime {
    /// The device's own frame counter for the first frame.
    pub sample_time: f64,
    /// When the first frame is captured or played (excluding [`StreamInfo::hardware_latency`]).
    pub host_time: f64,
    /// When the callback started.
    pub now: f64,
}

pub trait InputSink: Send {
    fn capture(&mut self, time: &BlockTime, mono: &[f32]);
}

pub trait OutputSource: Send {
    /// Must fill all of `mono`.
    fn render(&mut self, time: &BlockTime, mono: &mut [f32]);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StreamStats {
    pub callbacks: u64,
    pub frames: u64,
    /// Deadlines missed according to the device.
    pub overloads: u64,
    /// Blocks refused because the format was not what was negotiated, or during close.
    pub rejected: u64,
    pub max_callback_seconds: f64,
    /// Largest deviation of the time between two callbacks from the nominal period.
    pub max_jitter_seconds: f64,
    pub last_block_frames: u32,
}

/// A running stream. Dropping it stops IO, waits for the callback to be out, and drops the callback.
pub trait Stream: Send {
    fn info(&self) -> &StreamInfo;
    fn stats(&self) -> StreamStats;
}

pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Work that is split in two so a simulated backend can put simulated computing time in between.
pub trait Work: Send {
    /// Takes one block and computes. Returns false when there is not enough input.
    fn prepare(&mut self) -> bool;
    /// Makes the result of the last `prepare` visible to outputs. `now` is the host time.
    fn publish(&mut self, now: f64);
}

/// A running worker. Dropping it stops and joins it.
pub trait Worker: Send {
    fn waker(&self) -> Waker;
    /// The work panicked; nothing more will be published.
    fn failed(&self) -> bool;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceEvent {
    DevicesChanged,
    DefaultChanged(Direction),
    /// A device of an open stream disappeared.
    Died(String),
    /// Rate, channel layout or buffer size of an open stream's device changed.
    FormatChanged(String),
    /// The system audio server restarted; every stream is gone.
    ServiceRestarted,
}

pub type MakeInput<'a> = Box<dyn FnOnce(&StreamInfo) -> Box<dyn InputSink> + 'a>;
pub type MakeOutput<'a> = Box<dyn FnOnce(&StreamInfo) -> Box<dyn OutputSource> + 'a>;

/// Two ends of one software device: what is played into `sink` comes out of the microphone `mic`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cable {
    pub sink: String,
    pub mic: String,
    /// What the user picks as the microphone in other apps.
    pub name: String,
    /// Known to pass audio straight through. Others may be mixers or filters: let the user decide.
    pub known: bool,
}

/// The cable made by the driver in `driver/`, if it is installed.
pub fn own_driver<B: Backend + ?Sized>(b: &B) -> Vec<Cable> {
    let ours = Cable { sink: VIRTUAL_SINK_UID.into(), mic: VIRTUAL_MIC_UID.into(), name: "Voice Changer Mic".into(), known: true };
    b.device(&ours.sink).is_ok().then_some(ours).into_iter().collect()
}

pub trait Backend: Send + Sync + 'static {
    fn now(&self) -> f64;
    /// Lets time pass on a control thread.
    fn sleep(&self, d: Duration);
    /// Devices shown to users.
    fn devices(&self) -> Result<Vec<DeviceInfo>>;
    /// Looks a device up by UID, including hidden ones.
    fn device(&self, uid: &str) -> Result<DeviceInfo>;
    fn default_device(&self, d: Direction) -> Result<Option<String>>;
    /// Installed virtual microphones, best first. On macOS that is the driver in `driver/`, on
    /// Windows any virtual cable.
    fn cables(&self) -> Result<Vec<Cable>> {
        Ok(own_driver(self))
    }
    /// Opens and starts a stream. The callback is built once the real format is known.
    fn open_input(&self, cfg: &StreamConfig, make: MakeInput<'_>) -> Result<Box<dyn Stream>>;
    fn open_output(&self, cfg: &StreamConfig, make: MakeOutput<'_>) -> Result<Box<dyn Stream>>;
    /// `period` is the time between two blocks, seconds.
    fn spawn_worker(&self, name: &str, period: f64, work: Box<dyn Work>) -> Result<Box<dyn Worker>>;
    fn events(&self) -> Result<Receiver<DeviceEvent>>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioError {
    NoSuchDevice(String),
    /// The device has no channels in this direction.
    NoSuchDirection(String, Direction),
    Unsupported(String),
    /// The system's privacy settings keep this app from using the microphone. Windows reports it
    /// when the stream opens; macOS delivers zeros instead (see `CaptureShared::zero_run`).
    MicrophoneDenied,
    /// Another program uses this device exclusively.
    InUse(String),
    /// A system call failed with this status.
    Os(&'static str, i32),
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchDevice(u) => write!(f, "audio device not found: {u}"),
            Self::NoSuchDirection(u, Direction::Input) => write!(f, "{u} has no input"),
            Self::NoSuchDirection(u, Direction::Output) => write!(f, "{u} has no output"),
            Self::Unsupported(s) => write!(f, "unsupported: {s}"),
            Self::MicrophoneDenied => write!(f, "the system's privacy settings block the microphone for this app"),
            Self::InUse(u) => write!(f, "another program uses this device exclusively: {u}"),
            // HRESULTs have the top bit set and are known by their hexadecimal form.
            Self::Os(what, code) if (*code as u32) >> 28 == 8 => {
                write!(f, "{what} failed: 0x{:08X}", *code as u32)?;
                crate::winlogic::hresult_name(*code).map_or(Ok(()), |n| write!(f, " ({n})"))
            }
            Self::Os(what, code) => {
                let b = (*code as u32).to_be_bytes();
                write!(f, "{what} failed: {code}")?;
                if b.iter().all(|c| c.is_ascii_graphic() || *c == b' ') {
                    write!(f, " ('{}')", b.iter().map(|&c| c as char).collect::<String>())?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for AudioError {}

pub type Result<T> = std::result::Result<T, AudioError>;
