//! macOS HAL backend: one IOProc per device, no AudioUnit, no aggregate device.

use crate::backend::*;
use objc2_core_audio::*;
use objc2_core_audio_types::{AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, kAudioFormatFlagIsFloat, kAudioFormatLinearPCM};
use objc2_core_foundation::{CFRetained, CFString};
use std::{
    cell::UnsafeCell,
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{self, NonNull, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering::*},
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

const GLOBAL: u32 = kAudioObjectPropertyScopeGlobal;
const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;
/// Largest IO block accepted; devices report a maximum of 4096.
const MAX_FRAMES: usize = 8192;

// ---- host time ----------------------------------------------------------------------------------

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}
unsafe extern "C" {
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(t: *mut Timebase) -> i32;
}

/// Seconds per tick of `mach_absolute_time`.
fn tick() -> f64 {
    static T: AtomicU64 = AtomicU64::new(0);
    let t = f64::from_bits(T.load(Relaxed));
    if t != 0.0 {
        return t;
    }
    let mut b = Timebase { numer: 1, denom: 1 };
    // SAFETY: plain out-parameter.
    unsafe { mach_timebase_info(&mut b) };
    let t = b.numer as f64 / b.denom as f64 * 1e-9;
    T.store(t.to_bits(), Relaxed);
    t
}

/// Host clock in seconds. Same time base as [`BlockTime`].
pub fn host_now() -> f64 {
    // SAFETY: no preconditions.
    unsafe { mach_absolute_time() as f64 * tick() }
}

// ---- properties ---------------------------------------------------------------------------------

fn address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain }
}

fn check(what: &'static str, status: i32) -> Result<()> {
    if status == 0 { Ok(()) } else { Err(AudioError::Os(what, status)) }
}

/// Types whose every bit pattern is valid, as property data arrives as raw bytes.
trait Plain: Copy + Default {}
impl Plain for u32 {}
impl Plain for f64 {}
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Range {
    min: f64,
    max: f64,
}
impl Plain for Range {}

fn get<T: Plain>(o: AudioObjectID, sel: u32, scope: u32) -> Result<T> {
    let mut v = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: `size` is the size of `v`, and T accepts any bytes.
    let s = unsafe {
        AudioObjectGetPropertyData(o, NonNull::from(&mut address(sel, scope)), 0, ptr::null(), NonNull::from(&mut size), NonNull::from(&mut v).cast())
    };
    check("AudioObjectGetPropertyData", s)?;
    if size as usize != size_of::<T>() { Err(AudioError::Os("property size", size as i32)) } else { Ok(v) }
}

fn set<T: Plain>(o: AudioObjectID, sel: u32, scope: u32, v: T) -> Result<()> {
    let mut v = v;
    // SAFETY: size and pointer describe `v`.
    let s = unsafe {
        AudioObjectSetPropertyData(o, NonNull::from(&mut address(sel, scope)), 0, ptr::null(), size_of::<T>() as u32, NonNull::from(&mut v).cast())
    };
    check("AudioObjectSetPropertyData", s)
}

/// Raw property bytes in 8-byte aligned storage, and the byte count.
fn get_raw(o: AudioObjectID, sel: u32, scope: u32) -> Result<(Vec<u64>, usize)> {
    let mut a = address(sel, scope);
    let mut size = 0u32;
    // SAFETY: plain out-parameters; the buffer has at least `size` bytes.
    unsafe {
        check("AudioObjectGetPropertyDataSize", AudioObjectGetPropertyDataSize(o, NonNull::from(&mut a), 0, ptr::null(), NonNull::from(&mut size)))?;
        let mut buf = vec![0u64; (size as usize).div_ceil(8).max(1)];
        check(
            "AudioObjectGetPropertyData",
            AudioObjectGetPropertyData(o, NonNull::from(&mut a), 0, ptr::null(), NonNull::from(&mut size), NonNull::new_unchecked(buf.as_mut_ptr()).cast()),
        )?;
        let size = (size as usize).min(buf.len() * 8);
        Ok((buf, size))
    }
}

fn get_list(o: AudioObjectID, sel: u32, scope: u32) -> Result<Vec<u32>> {
    let (buf, size) = get_raw(o, sel, scope)?;
    Ok(buf.iter().flat_map(|w| [*w as u32, (*w >> 32) as u32]).take(size / 4).collect())
}

fn get_string(o: AudioObjectID, sel: u32) -> Result<String> {
    let mut p: *const CFString = ptr::null();
    let mut size = size_of::<*const CFString>() as u32;
    // SAFETY: the property is a CFString the caller must release; CFRetained does that.
    unsafe {
        check(
            "AudioObjectGetPropertyData",
            AudioObjectGetPropertyData(o, NonNull::from(&mut address(sel, GLOBAL)), 0, ptr::null(), NonNull::from(&mut size), NonNull::from(&mut p).cast()),
        )?;
        Ok(NonNull::new(p.cast_mut()).map_or(String::new(), |p| CFRetained::from_raw(p).to_string()))
    }
}

fn device_for_uid(uid: &str) -> Result<AudioObjectID> {
    let s = CFString::from_str(uid);
    let q: *const CFString = &*s;
    let mut id = kAudioObjectUnknown;
    let mut size = 4u32;
    // SAFETY: the qualifier is a CFStringRef, the result an AudioObjectID.
    let st = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM, NonNull::from(&mut address(kAudioHardwarePropertyTranslateUIDToDevice, GLOBAL)), size_of_val(&q) as u32, (&raw const q).cast(),
            NonNull::from(&mut size), NonNull::from(&mut id).cast(),
        )
    };
    check("TranslateUIDToDevice", st)?;
    if id == kAudioObjectUnknown { Err(AudioError::NoSuchDevice(uid.into())) } else { Ok(id) }
}

fn scope(d: Direction) -> u32 {
    match d {
        Direction::Input => kAudioObjectPropertyScopeInput,
        Direction::Output => kAudioObjectPropertyScopeOutput,
    }
}

fn channels(o: AudioObjectID, d: Direction) -> u32 {
    let Ok((buf, size)) = get_raw(o, kAudioDevicePropertyStreamConfiguration, scope(d)) else { return 0 };
    if size < 8 {
        return 0;
    }
    // SAFETY: the property is an AudioBufferList; the count is bounded by the bytes we got.
    unsafe {
        let list = buf.as_ptr().cast::<AudioBufferList>();
        let first = (&raw const (*list).mBuffers).cast::<objc2_core_audio_types::AudioBuffer>();
        let max = (size - 8) / size_of::<objc2_core_audio_types::AudioBuffer>();
        (0..((*list).mNumberBuffers as usize).min(max)).map(|i| (*first.add(i)).mNumberChannels).sum()
    }
}

fn endpoint(o: AudioObjectID, d: Direction) -> Option<Endpoint> {
    let n = channels(o, d);
    if n == 0 {
        return None;
    }
    let s = scope(d);
    let stream = get_list(o, kAudioDevicePropertyStreams, s).unwrap_or_default().first().copied();
    let r: Range = get(o, kAudioDevicePropertyBufferFrameSizeRange, s).unwrap_or(Range { min: 512.0, max: 512.0 });
    Some(Endpoint {
        channels: n,
        device_latency: get(o, kAudioDevicePropertyLatency, s).unwrap_or(0),
        safety_offset: get(o, kAudioDevicePropertySafetyOffset, s).unwrap_or(0),
        stream_latency: stream.and_then(|st| get(st, kAudioStreamPropertyLatency, GLOBAL).ok()).unwrap_or(0),
        buffer_frames: get(o, kAudioDevicePropertyBufferFrameSize, s).unwrap_or(0),
        buffer_range: (r.min as u32, r.max as u32),
    })
}

fn describe(o: AudioObjectID) -> Result<DeviceInfo> {
    let transport = match get::<u32>(o, kAudioDevicePropertyTransportType, GLOBAL).unwrap_or(0) {
        x if x == kAudioDeviceTransportTypeBuiltIn => Transport::BuiltIn,
        x if x == kAudioDeviceTransportTypeUSB => Transport::Usb,
        x if x == kAudioDeviceTransportTypeBluetooth || x == kAudioDeviceTransportTypeBluetoothLE => Transport::Bluetooth,
        x if x == kAudioDeviceTransportTypeVirtual => Transport::Virtual,
        x if x == kAudioDeviceTransportTypeAggregate => Transport::Aggregate,
        x => Transport::Other(x),
    };
    Ok(DeviceInfo {
        uid: get_string(o, kAudioDevicePropertyDeviceUID)?,
        name: get_string(o, kAudioObjectPropertyName).unwrap_or_default(),
        manufacturer: get_string(o, kAudioObjectPropertyManufacturer).unwrap_or_default(),
        transport,
        hidden: get::<u32>(o, kAudioDevicePropertyIsHidden, GLOBAL).unwrap_or(0) != 0,
        rate: get(o, kAudioDevicePropertyNominalSampleRate, GLOBAL)?,
        clock_domain: get(o, kAudioDevicePropertyClockDomain, GLOBAL).unwrap_or(0),
        input: endpoint(o, Direction::Input),
        output: endpoint(o, Direction::Output),
    })
}

// ---- streams ------------------------------------------------------------------------------------

type Subscribers = Arc<Mutex<Vec<Sender<DeviceEvent>>>>;

fn broadcast(subs: &Subscribers, e: DeviceEvent) {
    subs.lock().unwrap().retain(|s| s.send(e.clone()).is_ok());
}

#[derive(Default)]
struct Counters {
    callbacks: AtomicU64,
    frames: AtomicU64,
    overloads: AtomicU64,
    rejected: AtomicU64,
    max_callback: AtomicU64,
    max_jitter: AtomicU64,
    last_frames: AtomicU64,
}

fn raise(a: &AtomicU64, v: f64) {
    if v > f64::from_bits(a.load(Relaxed)) {
        a.store(v.to_bits(), Relaxed);
    }
}

enum Client {
    In(Box<dyn InputSink>, u32),
    Out(Box<dyn OutputSource>, [u32; 2]),
}

struct Io {
    client: Client,
    mono: Vec<f32>,
    last: f64,
    rate: f64,
}

/// What the HAL holds a pointer to. The HAL does not promise that a callback or listener is out
/// when `AudioDeviceStop` returns, so this small struct is never freed (about 200 bytes per opened
/// stream); the callback behind it is.
struct Gate {
    io: AtomicPtr<UnsafeCell<Io>>,
    busy: AtomicBool,
    counters: Counters,
    device: AudioObjectID,
    watch: Mutex<Option<Watch>>,
}

struct Watch {
    uid: String,
    rate: f64,
    channels: u32,
    direction: Direction,
    subs: Subscribers,
}

/// The buffers of a list as (data, channels, frames). Null for streams we switched off.
unsafe fn buffers<'a>(list: *const AudioBufferList) -> &'a [objc2_core_audio_types::AudioBuffer] {
    // SAFETY: the caller passes a list from the HAL, which holds `mNumberBuffers` entries.
    unsafe {
        if list.is_null() {
            return &[];
        }
        std::slice::from_raw_parts((&raw const (*list).mBuffers).cast(), (*list).mNumberBuffers as usize)
    }
}

fn frames_of(b: &objc2_core_audio_types::AudioBuffer) -> usize {
    b.mDataByteSize as usize / 4 / (b.mNumberChannels as usize).max(1)
}

impl Io {
    /// Real-time thread. Returns the number of frames, or `None` if the block was unusable.
    unsafe fn run(&mut self, now: f64, input: &[objc2_core_audio_types::AudioBuffer], in_time: &AudioTimeStamp, output: &[objc2_core_audio_types::AudioBuffer], out_time: &AudioTimeStamp) -> Option<usize> {
        let time = |t: &AudioTimeStamp| BlockTime { sample_time: t.mSampleTime, host_time: t.mHostTime as f64 * tick(), now };
        match &mut self.client {
            Client::In(sink, channel) => {
                let mut c = *channel as usize;
                let b = input.iter().find(|b| {
                    let here = c < b.mNumberChannels as usize;
                    if !here {
                        c -= b.mNumberChannels as usize;
                    }
                    here
                })?;
                let (n, stride) = (frames_of(b), b.mNumberChannels as usize);
                if b.mData.is_null() || n == 0 || n > self.mono.len() {
                    return None;
                }
                // SAFETY: the HAL gives `mDataByteSize` bytes of interleaved f32 (format checked on open).
                let x = unsafe { std::slice::from_raw_parts(b.mData.cast::<f32>(), n * stride) };
                for (m, f) in self.mono.iter_mut().zip(x.chunks_exact(stride)) {
                    *m = f[c];
                }
                sink.capture(&time(in_time), &self.mono[..n]);
                Some(n)
            }
            Client::Out(source, pair) => {
                let n = output.iter().find(|b| !b.mData.is_null()).map(frames_of)?;
                if n == 0 || n > self.mono.len() {
                    return None;
                }
                source.render(&time(out_time), &mut self.mono[..n]);
                let mut first = 1u32; // HAL channel numbers start at 1
                for b in output {
                    let stride = b.mNumberChannels as usize;
                    if !b.mData.is_null() && frames_of(b) == n {
                        // SAFETY: as above, writable.
                        let y = unsafe { std::slice::from_raw_parts_mut(b.mData.cast::<f32>(), n * stride) };
                        for (k, p) in pair.iter().enumerate() {
                            let mine = *p >= first && *p < first + b.mNumberChannels;
                            if mine && (k == 0 || pair[1] != pair[0]) {
                                let c = (*p - first) as usize;
                                for (f, m) in y.chunks_exact_mut(stride).zip(&self.mono) {
                                    f[c] = *m;
                                }
                            }
                        }
                    }
                    first += b.mNumberChannels;
                }
                Some(n)
            }
        }
    }
}

unsafe extern "C-unwind" fn io_proc(
    _device: AudioObjectID, _now: NonNull<AudioTimeStamp>, input: NonNull<AudioBufferList>, in_time: NonNull<AudioTimeStamp>,
    output: NonNull<AudioBufferList>, out_time: NonNull<AudioTimeStamp>, client: *mut c_void,
) -> i32 {
    let now = host_now();
    // SAFETY: `client` is a leaked Gate; list and time pointers are valid for this call.
    unsafe {
        let gate = &*client.cast::<Gate>();
        let (input, output) = (buffers(input.as_ptr()), buffers(output.as_ptr()));
        // Whatever happens below, never play leftovers.
        for b in output.iter().filter(|b| !b.mData.is_null()) {
            ptr::write_bytes(b.mData.cast::<u8>(), 0, b.mDataByteSize as usize);
        }
        // SeqCst pairs with `close`: either we see null or it sees `busy`.
        if gate.busy.swap(true, SeqCst) {
            gate.counters.rejected.fetch_add(1, Relaxed);
            return 0;
        }
        let io = gate.io.load(SeqCst);
        if !io.is_null() {
            let io = &mut *(*io).get();
            let c = &gate.counters;
            match catch_unwind(AssertUnwindSafe(|| io.run(now, input, in_time.as_ref(), output, out_time.as_ref()))) {
                Ok(Some(n)) => {
                    c.callbacks.fetch_add(1, Relaxed);
                    c.frames.fetch_add(n as u64, Relaxed);
                    c.last_frames.store(n as u64, Relaxed);
                    if io.last != 0.0 {
                        raise(&c.max_jitter, (now - io.last - n as f64 / io.rate).abs());
                    }
                    io.last = now;
                    raise(&c.max_callback, host_now() - now);
                }
                Ok(None) => {
                    c.rejected.fetch_add(1, Relaxed);
                }
                Err(_) => {
                    // Never call it again. `close` still frees it.
                    gate.io.store(null_mut(), SeqCst);
                    c.rejected.fetch_add(1, Relaxed);
                }
            }
        }
        gate.busy.store(false, SeqCst);
    }
    0
}

const WATCHED: [u32; 4] = [kAudioDeviceProcessorOverload, kAudioDevicePropertyDeviceIsAlive, kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyStreamConfiguration];

unsafe extern "C-unwind" fn stream_listener(object: AudioObjectID, n: u32, list: NonNull<AudioObjectPropertyAddress>, client: *mut c_void) -> i32 {
    // SAFETY: `client` is a leaked Gate and the list has `n` entries.
    let (gate, list) = unsafe { (&*client.cast::<Gate>(), std::slice::from_raw_parts(list.as_ptr(), n as usize)) };
    for a in list {
        // Overloads are reported on the IO thread: touch atomics only.
        if a.mSelector == kAudioDeviceProcessorOverload {
            gate.counters.overloads.fetch_add(1, Relaxed);
            continue;
        }
        let guard = gate.watch.lock().unwrap();
        let Some(w) = guard.as_ref() else { continue };
        if a.mSelector == kAudioDevicePropertyDeviceIsAlive {
            if get::<u32>(object, kAudioDevicePropertyDeviceIsAlive, GLOBAL).unwrap_or(0) == 0 {
                broadcast(&w.subs, DeviceEvent::Died(w.uid.clone()));
            }
        } else if get::<f64>(object, kAudioDevicePropertyNominalSampleRate, GLOBAL).is_ok_and(|r| r != w.rate) || channels(object, w.direction) != w.channels {
            broadcast(&w.subs, DeviceEvent::FormatChanged(w.uid.clone()));
        }
    }
    0
}

struct HalStream {
    info: StreamInfo,
    gate: &'static Gate,
    /// Owned here; the gate only borrows it.
    io: *mut UnsafeCell<Io>,
    id: AudioDeviceIOProcID,
}
// SAFETY: `io` is only touched by the IO thread through the gate, and by `drop` after that is over.
unsafe impl Send for HalStream {}

impl Stream for HalStream {
    fn info(&self) -> &StreamInfo {
        &self.info
    }
    fn stats(&self) -> StreamStats {
        let c = &self.gate.counters;
        StreamStats {
            callbacks: c.callbacks.load(Relaxed),
            frames: c.frames.load(Relaxed),
            overloads: c.overloads.load(Relaxed),
            rejected: c.rejected.load(Relaxed),
            max_callback_seconds: f64::from_bits(c.max_callback.load(Relaxed)),
            max_jitter_seconds: f64::from_bits(c.max_jitter.load(Relaxed)),
            last_block_frames: c.last_frames.load(Relaxed) as u32,
        }
    }
}

impl Drop for HalStream {
    fn drop(&mut self) {
        let g = self.gate;
        *g.watch.lock().unwrap() = None;
        let client = ptr::from_ref(g).cast_mut().cast::<c_void>();
        // SAFETY: ids came from the matching create calls. Errors mean the device is already gone.
        unsafe {
            for s in WATCHED {
                AudioObjectRemovePropertyListener(g.device, NonNull::from(&mut address(s, kAudioObjectPropertyScopeWildcard)), Some(stream_listener), client);
            }
            AudioDeviceStop(g.device, self.id);
            AudioDeviceDestroyIOProcID(g.device, self.id);
        }
        g.io.store(null_mut(), SeqCst);
        while g.busy.load(SeqCst) {
            std::thread::sleep(Duration::from_micros(100));
        }
        // SAFETY: the gate no longer hands it out and no callback is inside.
        drop(unsafe { Box::from_raw(self.io) });
    }
}

/// Switches off the streams of the direction we do not use. Without this, playing to a headset would
/// also open its microphone (permission prompt, and Bluetooth call mode).
fn disable_streams(device: AudioObjectID, id: AudioDeviceIOProcID, d: Direction) -> Result<()> {
    let n = get_list(device, kAudioDevicePropertyStreams, scope(d)).unwrap_or_default().len();
    if n == 0 {
        return Ok(());
    }
    // struct { void *proc; UInt32 count; UInt32 on[count]; }
    let mut buf = vec![0u64; 1 + (1 + n).div_ceil(2)];
    buf[0] = id.map_or(0, |f| f as usize as u64);
    buf[1] = n as u64;
    let size = (8 + 4 + 4 * n) as u32;
    // SAFETY: `buf` has at least `size` bytes in the layout above.
    let s = unsafe {
        AudioObjectSetPropertyData(device, NonNull::from(&mut address(kAudioDevicePropertyIOProcStreamUsage, scope(d))), 0, ptr::null(), size, NonNull::new_unchecked(buf.as_mut_ptr()).cast())
    };
    check("set IOProcStreamUsage", s)
}

fn check_format(device: AudioObjectID, d: Direction) -> Result<()> {
    for s in get_list(device, kAudioDevicePropertyStreams, scope(d))? {
        let (buf, size) = get_raw(s, kAudioStreamPropertyVirtualFormat, GLOBAL)?;
        if size < size_of::<AudioStreamBasicDescription>() {
            return Err(AudioError::Unsupported("stream without a format".into()));
        }
        // SAFETY: checked size; plain C struct in 8-byte aligned storage.
        let f = unsafe { &*buf.as_ptr().cast::<AudioStreamBasicDescription>() };
        if f.mFormatID != kAudioFormatLinearPCM || f.mFormatFlags & kAudioFormatFlagIsFloat == 0 || f.mBitsPerChannel != 32 {
            return Err(AudioError::Unsupported("stream is not 32-bit float".into()));
        }
    }
    Ok(())
}

/// How the engine's worker thread is scheduled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkerPriority {
    /// Real-time with the block length as its period. Waiting for a GPU or Neural Engine inside
    /// `process` is fine; burning a core for more than half of the period is not.
    #[default]
    RealTime,
    /// The highest normal priority.
    UserInteractive,
}

#[derive(Clone, Default)]
pub struct CoreAudio {
    subs: Subscribers,
    pub worker_priority: WorkerPriority,
}

impl CoreAudio {
    pub fn new() -> Self {
        let mut none: usize = 0;
        // SAFETY: a null CFRunLoopRef tells the HAL to deliver notifications on its own thread, so
        // this works without a main run loop.
        unsafe {
            #[allow(deprecated)]
            AudioObjectSetPropertyData(SYSTEM, NonNull::from(&mut address(kAudioHardwarePropertyRunLoop, GLOBAL)), 0, ptr::null(), 8, NonNull::from(&mut none).cast());
        }
        Self::default()
    }

    fn open(&self, cfg: &StreamConfig, d: Direction, make: impl FnOnce(&StreamInfo) -> Client) -> Result<Box<dyn Stream>> {
        let device = device_for_uid(&cfg.uid)?;
        let before = describe(device)?;
        let e = before.endpoint(d).ok_or_else(|| AudioError::NoSuchDirection(cfg.uid.clone(), d))?;
        check_format(device, d)?;
        let frames = cfg.buffer_frames.clamp(e.buffer_range.0.max(1), e.buffer_range.1);
        // This is a per-process setting; other apps keep theirs.
        set(device, kAudioDevicePropertyBufferFrameSize, scope(d), frames)?;
        let now = describe(device)?;
        let e = now.endpoint(d).ok_or_else(|| AudioError::NoSuchDirection(cfg.uid.clone(), d))?.clone();
        if e.buffer_frames as usize > MAX_FRAMES {
            return Err(AudioError::Unsupported(format!("buffer of {} frames", e.buffer_frames)));
        }
        let info = StreamInfo { uid: now.uid.clone(), name: now.name.clone(), direction: d, transport: now.transport, rate: now.rate, clock_domain: now.clock_domain, endpoint: e };

        let io = Box::into_raw(Box::new(UnsafeCell::new(Io { client: make(&info), mono: vec![0.0; MAX_FRAMES], last: 0.0, rate: info.rate })));
        let watch = Watch { uid: info.uid.clone(), rate: info.rate, channels: info.endpoint.channels, direction: d, subs: self.subs.clone() };
        let gate: &'static Gate = Box::leak(Box::new(Gate {
            io: AtomicPtr::new(io), busy: AtomicBool::new(false), counters: Counters::default(), device, watch: Mutex::new(Some(watch)),
        }));
        let client = ptr::from_ref(gate).cast_mut().cast::<c_void>();
        // From here on `stream` cleans up on every error path.
        let mut stream = HalStream { info, gate, io, id: None };
        // SAFETY: `gate` is never freed, so the pointer the HAL keeps is always valid.
        unsafe {
            check("AudioDeviceCreateIOProcID", AudioDeviceCreateIOProcID(device, Some(io_proc), client, NonNull::from(&mut stream.id)))?;
            for s in WATCHED {
                check("AudioObjectAddPropertyListener", AudioObjectAddPropertyListener(device, NonNull::from(&mut address(s, kAudioObjectPropertyScopeWildcard)), Some(stream_listener), client))?;
            }
            disable_streams(device, stream.id, if d == Direction::Input { Direction::Output } else { Direction::Input })?;
            check("AudioDeviceStart", AudioDeviceStart(device, stream.id))?;
        }
        Ok(Box::new(stream))
    }
}

impl Backend for CoreAudio {
    fn now(&self) -> f64 {
        host_now()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
    fn devices(&self) -> Result<Vec<DeviceInfo>> {
        // A device may vanish between the two calls; skip it.
        Ok(get_list(SYSTEM, kAudioHardwarePropertyDevices, GLOBAL)?.into_iter().filter_map(|o| describe(o).ok()).filter(|d| !d.hidden).collect())
    }
    fn device(&self, uid: &str) -> Result<DeviceInfo> {
        describe(device_for_uid(uid)?)
    }
    fn default_device(&self, d: Direction) -> Result<Option<String>> {
        let sel = match d {
            Direction::Input => kAudioHardwarePropertyDefaultInputDevice,
            Direction::Output => kAudioHardwarePropertyDefaultOutputDevice,
        };
        let id: u32 = get(SYSTEM, sel, GLOBAL)?;
        if id == kAudioObjectUnknown { Ok(None) } else { get_string(id, kAudioDevicePropertyDeviceUID).map(Some) }
    }
    fn open_input(&self, cfg: &StreamConfig, make: MakeInput<'_>) -> Result<Box<dyn Stream>> {
        self.open(cfg, Direction::Input, |i| Client::In(make(i), cfg.channel.min(i.endpoint.channels - 1)))
    }
    fn open_output(&self, cfg: &StreamConfig, make: MakeOutput<'_>) -> Result<Box<dyn Stream>> {
        let pair = device_for_uid(&cfg.uid).and_then(|o| get_list(o, kAudioDevicePropertyPreferredChannelsForStereo, scope(Direction::Output)));
        self.open(cfg, Direction::Output, |i| {
            let last = i.endpoint.channels;
            let p = match pair.as_deref() {
                Ok([l, r]) if (1..=last).contains(l) && (1..=last).contains(r) => [*l, *r],
                _ => [1, last.min(2)],
            };
            Client::Out(make(i), p)
        })
    }
    fn spawn_worker(&self, name: &str, period: f64, work: Box<dyn Work>) -> Result<Box<dyn Worker>> {
        Ok(Box::new(ThreadWorker::spawn(name, period, self.worker_priority, work)?))
    }
    fn events(&self) -> Result<Receiver<DeviceEvent>> {
        let (tx, rx) = channel();
        let mut list = self.subs.lock().unwrap();
        list.push(tx);
        drop(list);
        // One set of system listeners per process and backend, for the life of the process.
        static INSTALLED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        let key = Arc::as_ptr(&self.subs) as usize;
        let mut done = INSTALLED.lock().unwrap();
        if !done.contains(&key) {
            // Deliberately leaked: the HAL keeps the pointer, and the address stays unique as a key.
            let client = Arc::into_raw(self.subs.clone()).cast_mut().cast::<c_void>();
            for s in SYSTEM_WATCHED {
                // SAFETY: `client` is never freed.
                check("AudioObjectAddPropertyListener", unsafe { AudioObjectAddPropertyListener(SYSTEM, NonNull::from(&mut address(s, GLOBAL)), Some(system_listener), client) })?;
            }
            done.push(key);
        }
        Ok(rx)
    }
}

const SYSTEM_WATCHED: [u32; 4] =
    [kAudioHardwarePropertyDevices, kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyServiceRestarted];

unsafe extern "C-unwind" fn system_listener(_: AudioObjectID, n: u32, list: NonNull<AudioObjectPropertyAddress>, client: *mut c_void) -> i32 {
    // SAFETY: `client` is the leaked subscriber list; `list` has `n` entries.
    let (subs, list) = unsafe { (std::mem::ManuallyDrop::new(Subscribers::from_raw(client.cast())), std::slice::from_raw_parts(list.as_ptr(), n as usize)) };
    for a in list {
        let e = match a.mSelector {
            x if x == kAudioHardwarePropertyDefaultInputDevice => DeviceEvent::DefaultChanged(Direction::Input),
            x if x == kAudioHardwarePropertyDefaultOutputDevice => DeviceEvent::DefaultChanged(Direction::Output),
            x if x == kAudioHardwarePropertyServiceRestarted => DeviceEvent::ServiceRestarted,
            _ => DeviceEvent::DevicesChanged,
        };
        broadcast(&subs, e);
    }
    0
}

// ---- threads ------------------------------------------------------------------------------------

struct ThreadWorker {
    thread: Option<std::thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

impl ThreadWorker {
    fn spawn(name: &str, period: f64, priority: WorkerPriority, mut work: Box<dyn Work>) -> Result<Self> {
        let (stop, failed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (s, f) = (stop.clone(), failed.clone());
        let body = move || {
            // SAFETY: affects only this thread.
            unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
            if priority == WorkerPriority::RealTime {
                // The kernel accepts at most 50 ms of computation per period.
                make_real_time(period, (0.5 * period).min(0.05));
            }
            let r = catch_unwind(AssertUnwindSafe(|| {
                while !s.load(Relaxed) {
                    while !s.load(Relaxed) && work.prepare() {
                        work.publish(host_now());
                    }
                    std::thread::park_timeout(Duration::from_millis(100));
                }
            }));
            f.store(r.is_err(), Relaxed);
        };
        let thread = std::thread::Builder::new().name(name.into()).spawn(body).map_err(|e| AudioError::Os("thread", e.raw_os_error().unwrap_or(-1)))?;
        Ok(Self { thread: Some(thread), stop, failed })
    }
}

impl Worker for ThreadWorker {
    fn waker(&self) -> Waker {
        // On macOS this is an atomic swap, plus a semaphore signal when the thread sleeps.
        let t = self.thread.as_ref().unwrap().thread().clone();
        Arc::new(move || t.unpark())
    }
    fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }
}

impl Drop for ThreadWorker {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

/// Gives the calling thread real-time scheduling for short periodic work. Seconds.
pub fn make_real_time(period: f64, computation: f64) -> bool {
    let t = |s: f64| (s / tick()) as u32;
    let mut p = libc::thread_time_constraint_policy_data_t { period: t(period), computation: t(computation), constraint: t(period), preemptible: 1 };
    // SAFETY: the policy struct matches the flavour and count.
    unsafe {
        libc::thread_policy_set(libc::pthread_mach_thread_np(libc::pthread_self()), libc::THREAD_TIME_CONSTRAINT_POLICY as _, (&raw mut p).cast(), libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT) == 0
    }
}

// ---- test device --------------------------------------------------------------------------------

/// An aggregate device visible only to this process, for testing hotplug without hardware. It
/// contains one existing output device. Removed on drop, and by the system when the process ends.
pub struct PrivateAggregate(AudioObjectID);

impl PrivateAggregate {
    pub fn new(uid: &str, output_uid: &str) -> Result<Self> {
        use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFType};
        let key = |k: &std::ffi::CStr| CFString::from_str(k.to_str().unwrap());
        let sub = CFDictionary::<CFString, CFType>::from_slices(&[&*key(kAudioSubDeviceUIDKey)], &[CFString::from_str(output_uid).as_ref()]);
        let list = CFArray::from_objects(&[&*sub]);
        let (one, uid, name) = (CFNumber::new_i32(1), CFString::from_str(uid), CFString::from_str("Voice Changer test device"));
        let keys = [key(kAudioAggregateDeviceUIDKey), key(kAudioAggregateDeviceNameKey), key(kAudioAggregateDeviceIsPrivateKey), key(kAudioAggregateDeviceSubDeviceListKey)];
        let values: [&CFType; 4] = [uid.as_ref(), name.as_ref(), one.as_ref(), list.as_ref()];
        let d = CFDictionary::<CFString, CFType>::from_slices(&keys.each_ref().map(|k| &**k), &values);
        let mut id = kAudioObjectUnknown;
        // SAFETY: a dictionary with the documented keys and value types.
        check("AudioHardwareCreateAggregateDevice", unsafe { AudioHardwareCreateAggregateDevice(d.as_ref(), NonNull::from(&mut id)) })?;
        Ok(Self(id))
    }
}

impl Drop for PrivateAggregate {
    fn drop(&mut self) {
        // SAFETY: the id came from the matching create call.
        unsafe { AudioHardwareDestroyAggregateDevice(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_audio_types::AudioBuffer;

    /// Room for three buffers behind a list header, as the HAL lays it out.
    #[repr(C)]
    struct List {
        n: u32,
        b: [AudioBuffer; 3],
    }

    fn list(b: &mut [(&mut [f32], u32)]) -> List {
        let mut l = List { n: b.len() as u32, b: [AudioBuffer { mNumberChannels: 0, mDataByteSize: 0, mData: null_mut() }; 3] };
        for (i, (x, ch)) in b.iter_mut().enumerate() {
            l.b[i] = AudioBuffer { mNumberChannels: *ch, mDataByteSize: x.len() as u32 * 4, mData: x.as_mut_ptr().cast() };
        }
        l
    }

    fn gate(client: Client) -> (&'static Gate, *mut UnsafeCell<Io>) {
        let io = Box::into_raw(Box::new(UnsafeCell::new(Io { client, mono: vec![0.0; MAX_FRAMES], last: 0.0, rate: 48000.0 })));
        let g = Box::leak(Box::new(Gate { io: AtomicPtr::new(io), busy: AtomicBool::new(false), counters: Counters::default(), device: 0, watch: Mutex::new(None) }));
        (g, io)
    }

    fn call(g: &'static Gate, i: &mut List, o: &mut List) {
        // SAFETY: zeroed timestamps are valid, lists point at live buffers.
        unsafe {
            let mut t: AudioTimeStamp = std::mem::zeroed();
            let t = NonNull::from(&mut t);
            io_proc(0, t, NonNull::from(i).cast(), t, NonNull::from(o).cast(), t, ptr::from_ref(g).cast_mut().cast());
        }
    }

    struct Ramp;
    impl OutputSource for Ramp {
        fn render(&mut self, _: &BlockTime, m: &mut [f32]) {
            m.iter_mut().enumerate().for_each(|(i, x)| *x = i as f32 + 1.0);
        }
    }

    #[test]
    fn output_goes_to_the_stereo_pair_and_nowhere_else() {
        // Two streams: 2 channels, then 4 channels. Pair 3/4 is the first half of the second.
        let (g, io) = gate(Client::Out(Box::new(Ramp), [3, 4]));
        let (mut a, mut b) = (vec![7.0; 4 * 2], vec![7.0; 4 * 4]);
        let mut o = list(&mut [(&mut a, 2), (&mut b, 4)]);
        call(g, &mut list(&mut []), &mut o);
        assert_eq!(a, [0.0; 8]);
        assert_eq!(b, [1., 1., 0., 0., 2., 2., 0., 0., 3., 3., 0., 0., 4., 4., 0., 0.]);
        // Closed, busy, or oversized: silence.
        g.busy.store(true, SeqCst);
        b.fill(7.0);
        call(g, &mut list(&mut []), &mut list(&mut [(&mut b, 4)]));
        assert_eq!(b, [0.0; 16]);
        g.busy.store(false, SeqCst);
        let mut big = vec![7.0; (MAX_FRAMES + 1) * 2];
        call(g, &mut list(&mut []), &mut list(&mut [(&mut big, 2)]));
        assert!(big.iter().all(|x| *x == 0.0));
        assert_eq!(g.counters.rejected.load(Relaxed), 2);
        g.io.store(null_mut(), SeqCst);
        b.fill(7.0);
        call(g, &mut list(&mut []), &mut list(&mut [(&mut b, 4)]));
        assert_eq!(b, [0.0; 16]);
        drop(unsafe { Box::from_raw(io) });
    }

    #[test]
    fn input_takes_the_chosen_channel_across_streams() {
        struct Keep(Arc<Mutex<Vec<f32>>>);
        impl InputSink for Keep {
            fn capture(&mut self, _: &BlockTime, x: &[f32]) {
                self.0.lock().unwrap().extend(x);
            }
        }
        let got = Arc::new(Mutex::new(Vec::new()));
        let (g, io) = gate(Client::In(Box::new(Keep(got.clone())), 2));
        let (mut a, mut b) = (vec![1.0, 2.0, 1.0, 2.0], vec![3.0, 4.0, 5.0, 6.0]);
        call(g, &mut list(&mut [(&mut a, 2), (&mut b, 2)]), &mut list(&mut []));
        assert_eq!(*got.lock().unwrap(), [3.0, 5.0]);
        // A stream that is switched off arrives as a null pointer.
        let mut l = list(&mut [(&mut a, 2), (&mut b, 2)]);
        l.b[1].mData = null_mut();
        call(g, &mut l, &mut list(&mut []));
        assert_eq!(got.lock().unwrap().len(), 2);
        g.io.store(null_mut(), SeqCst);
        drop(unsafe { Box::from_raw(io) });
    }

    #[test]
    fn a_panicking_callback_becomes_silence() {
        struct Bomb;
        impl OutputSource for Bomb {
            fn render(&mut self, _: &BlockTime, m: &mut [f32]) {
                m.fill(1.0);
                panic!("test");
            }
        }
        let (g, io) = gate(Client::Out(Box::new(Bomb), [1, 2]));
        let mut b = vec![7.0; 8];
        for _ in 0..3 {
            call(g, &mut list(&mut []), &mut list(&mut [(&mut b, 2)]));
            assert_eq!(b, [0.0; 8]);
        }
        assert_eq!(g.counters.callbacks.load(Relaxed), 0);
        drop(unsafe { Box::from_raw(io) });
    }

    #[test]
    fn a_dead_worker_is_reported() {
        struct Dies;
        impl Work for Dies {
            fn prepare(&mut self) -> bool {
                panic!("test")
            }
            fn publish(&mut self, _: f64) {}
        }
        let w = ThreadWorker::spawn("t", 0.01, WorkerPriority::RealTime, Box::new(Dies)).unwrap();
        for _ in 0..200 {
            if w.failed() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("not reported");
    }
}
