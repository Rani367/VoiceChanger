//! Windows backend: WASAPI, one event-driven thread per stream. Windows 10 or newer.
//!
//! * One control thread owns the device enumerator and its notifications, so callers may live in any
//!   COM apartment. Each stream's thread creates, uses and releases its own audio interfaces.
//! * Everything that is a decision and not a system call is in [`crate::winlogic`], and what happens
//!   per event is in [`crate::winio`]; both are tested without Windows.
//! * `docs/audio-windows.md` lists the documented contracts this file relies on.

use crate::{backend::*, common::*, winio::*, winlogic::*};
use std::{
    collections::HashMap,
    ffi::c_void,
    ptr::null_mut,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering::*},
        mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{CM_Get_DevNode_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_BUFFER_SMALL, CR_SUCCESS},
            FunctionDiscovery::{PKEY_Device_DeviceDesc, PKEY_Device_EnumeratorName, PKEY_Device_FriendlyName, PKEY_Device_InstanceId, PKEY_DeviceInterface_FriendlyName},
            Properties::{DEVPKEY_Device_HardwareIds, DEVPROP_TYPE_STRING_LIST, DEVPROPTYPE},
        },
        Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, PROPERTYKEY, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Media::{Audio::*, KernelStreaming::KSDATAFORMAT_SUBTYPE_PCM, Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT},
        Storage::EnhancedStorage::PKEY_Devices_AudioDevice_RawProcessingSupported,
        System::{
            Com::{CLSCTX_ALL, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ, StructuredStorage::PROPVARIANT},
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
            Threading::*,
            Variant::{VT_BLOB, VT_BOOL, VT_LPWSTR, VT_UI4},
        },
        UI::Shell::PropertiesSystem::IPropertyStore,
    },
    core::{Error, Interface, PCWSTR, PWSTR, implement, w},
};

// `winlogic` is written without this crate; make sure both mean the same.
const _: () = {
    assert!(E_ACCESSDENIED.0 == hr::ACCESS_DENIED);
    assert!(AUDCLNT_E_NOT_INITIALIZED.0 == hr::NOT_INITIALIZED && AUDCLNT_E_ALREADY_INITIALIZED.0 == hr::ALREADY_INITIALIZED);
    assert!(AUDCLNT_E_DEVICE_INVALIDATED.0 == hr::DEVICE_INVALIDATED && AUDCLNT_E_RESOURCES_INVALIDATED.0 == hr::RESOURCES_INVALIDATED);
    assert!(AUDCLNT_E_BUFFER_TOO_LARGE.0 == hr::BUFFER_TOO_LARGE && AUDCLNT_E_OUT_OF_ORDER.0 == hr::OUT_OF_ORDER);
    assert!(AUDCLNT_E_UNSUPPORTED_FORMAT.0 == hr::UNSUPPORTED_FORMAT && AUDCLNT_E_DEVICE_IN_USE.0 == hr::DEVICE_IN_USE);
    assert!(AUDCLNT_E_BUFFER_OPERATION_PENDING.0 == hr::BUFFER_OPERATION_PENDING && AUDCLNT_E_BUFFER_ERROR.0 == hr::BUFFER_ERROR);
    assert!(AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED.0 == hr::EXCLUSIVE_MODE_NOT_ALLOWED && AUDCLNT_E_EXCLUSIVE_MODE_ONLY.0 == hr::EXCLUSIVE_MODE_ONLY);
    assert!(AUDCLNT_E_ENDPOINT_CREATE_FAILED.0 == hr::ENDPOINT_CREATE_FAILED && AUDCLNT_E_SERVICE_NOT_RUNNING.0 == hr::SERVICE_NOT_RUNNING);
    assert!(AUDCLNT_E_CPUUSAGE_EXCEEDED.0 == hr::CPUUSAGE_EXCEEDED && AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED.0 == hr::BUFFER_SIZE_NOT_ALIGNED);
    assert!(AUDCLNT_E_INVALID_DEVICE_PERIOD.0 == hr::INVALID_DEVICE_PERIOD && AUDCLNT_E_RAW_MODE_UNSUPPORTED.0 == hr::RAW_MODE_UNSUPPORTED);
    assert!(AUDCLNT_E_ENGINE_PERIODICITY_LOCKED.0 == hr::ENGINE_PERIODICITY_LOCKED && AUDCLNT_E_ENGINE_FORMAT_LOCKED.0 == hr::ENGINE_FORMAT_LOCKED);
    assert!(AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 == FLAG_DISCONTINUITY && AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == FLAG_SILENT);
    assert!(AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == FLAG_TIMESTAMP_ERROR);
    assert!(size_of::<WAVEFORMATEX>() == EX && size_of::<WAVEFORMATEXTENSIBLE>() == EXTENSIBLE);
    assert!(KSDATAFORMAT_SUBTYPE_PCM.data1 == 1 && KSDATAFORMAT_SUBTYPE_IEEE_FLOAT.data1 == 3);
};

/// Windows 11 24H2. Not in the `windows` crate yet; the value is from Microsoft's mmdeviceapi.h.
const PKEY_AUDIO_ENDPOINT_STABLE_ID: PROPERTYKEY = PROPERTYKEY { fmtid: PKEY_AudioEndpoint_FormFactor.fmtid, pid: 12 };
/// EndpointFormFactor UnknownFormFactor.
const UNKNOWN_FORM: u32 = 10;
/// Longest wait for an event before asking whether the device still exists.
const WAIT_MS: u32 = 200;
/// Passes in a row that may fail with a transient error.
const MAX_STRIKES: u32 = 100;
const SERVICE_PROBE: Duration = Duration::from_millis(500);

// ---- small helpers ------------------------------------------------------------------------------

/// Host clock in seconds. Same time base as [`BlockTime`] and as every WASAPI time stamp.
pub fn host_now() -> f64 {
    static FREQUENCY: AtomicI64 = AtomicI64::new(0);
    let mut f = FREQUENCY.load(Relaxed);
    // SAFETY: plain out-parameters; both calls cannot fail since Windows XP.
    unsafe {
        if f == 0 {
            let _ = QueryPerformanceFrequency(&mut f);
            FREQUENCY.store(f, Relaxed);
        }
        let mut t = 0;
        let _ = QueryPerformanceCounter(&mut t);
        qpc_seconds(t, f)
    }
}

/// A system call and the HRESULT it failed with.
struct Fail(&'static str, i32);
type Try<T> = std::result::Result<T, Fail>;

trait At<T> {
    fn at(self, call: &'static str) -> Try<T>;
}
impl<T> At<T> for std::result::Result<T, Error> {
    fn at(self, call: &'static str) -> Try<T> {
        self.map_err(|e| Fail(call, code(e)))
    }
}

fn code(e: Error) -> i32 {
    e.code().0
}

impl From<Fail> for AudioError {
    fn from(f: Fail) -> Self {
        AudioError::Os(f.0, f.1)
    }
}

/// COM for the calling thread. Declare it before anything that holds an interface.
struct Com;
impl Com {
    fn enter() -> Try<Self> {
        // SAFETY: only used on threads this module creates; undone in `drop` on the same thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED | COINIT_DISABLE_OLE1DDE) }.ok().at("CoInitializeEx")?;
        Ok(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: pairs with the successful call in `enter`.
        unsafe { CoUninitialize() };
    }
}

/// Memory the system allocated for us.
struct CoMem<T>(*mut T);
impl<T> Drop for CoMem<T> {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a call documented to be paired with CoTaskMemFree.
        unsafe { CoTaskMemFree(Some(self.0.cast::<c_void>())) };
    }
}

fn take_string(p: PWSTR) -> String {
    let _free = CoMem(p.0);
    // SAFETY: a NUL-terminated string that lives until the end of this function.
    if p.is_null() { String::new() } else { from_wide(unsafe { p.as_wide() }) }
}

struct Event(HANDLE);
// SAFETY: event handles may be used from any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}
impl Event {
    /// Not signalled, resets itself when a wait returns.
    fn new() -> Try<Self> {
        // SAFETY: no pointers involved.
        unsafe { CreateEventW(None, false, false, None) }.map(Self).at("CreateEvent")
    }
    fn set(&self) {
        // SAFETY: the handle is open as long as `self` lives.
        let _ = unsafe { SetEvent(self.0) };
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: created in `new`, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// ---- thread priority ----------------------------------------------------------------------------

/// MMCSS registration of the current thread, undone on drop.
pub struct ProAudio(HANDLE);

impl ProAudio {
    fn enter(priority: AVRT_PRIORITY) -> Option<Self> {
        crate::common::flush_tiny_numbers();
        // SAFETY: affects only the calling thread; the structure matches class and size.
        unsafe {
            // Stay off the efficiency cores even while the app is minimised.
            let high = THREAD_POWER_THROTTLING_STATE { Version: THREAD_POWER_THROTTLING_CURRENT_VERSION, ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 };
            let _ = SetThreadInformation(GetCurrentThread(), ThreadPowerThrottling, (&raw const high).cast(), size_of_val(&high) as u32);
            match AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut 0) {
                Ok(h) => {
                    let _ = AvSetMmThreadPriority(h, priority);
                    Some(Self(h))
                }
                // The scheduler service is off. The best an ordinary thread can get:
                Err(_) => {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                    None
                }
            }
        }
    }
}
impl Drop for ProAudio {
    fn drop(&mut self) {
        // SAFETY: the handle came from the matching call on this thread (the type is not Send).
        let _ = unsafe { AvRevertMmThreadCharacteristics(self.0) };
    }
}

/// Real-time scheduling for the calling thread until the result is dropped. The arguments matter on
/// macOS only.
pub fn enter_real_time(_period: f64, _computation: f64) -> Option<ProAudio> {
    ProAudio::enter(AVRT_PRIORITY_CRITICAL)
}

// ---- devices ------------------------------------------------------------------------------------

fn new_enumerator() -> Try<IMMDeviceEnumerator> {
    // SAFETY: COM is initialised on every thread that calls this.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.at("CoCreateInstance(MMDeviceEnumerator)")
}

fn activate<T: Interface>(d: &IMMDevice) -> Try<T> {
    // SAFETY: no activation parameters.
    unsafe { d.Activate(CLSCTX_ALL, None) }.at("IMMDevice::Activate")
}

fn property(s: &IPropertyStore, key: &PROPERTYKEY) -> Option<PROPVARIANT> {
    // SAFETY: plain call. The value frees itself. A missing property arrives as VT_EMPTY.
    unsafe { s.GetValue(key) }.ok()
}
fn text(s: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    let v = property(s, key)?;
    // SAFETY: the type tag says which member is valid.
    unsafe {
        let v = &v.Anonymous.Anonymous;
        (v.vt == VT_LPWSTR && !v.Anonymous.pwszVal.is_null()).then(|| from_wide(v.Anonymous.pwszVal.as_wide()))
    }
}
fn number(s: &IPropertyStore, key: &PROPERTYKEY) -> Option<u32> {
    let v = property(s, key)?;
    // SAFETY: as above.
    unsafe { (v.Anonymous.Anonymous.vt == VT_UI4).then(|| v.Anonymous.Anonymous.Anonymous.ulVal) }
}
fn flag(s: &IPropertyStore, key: &PROPERTYKEY) -> bool {
    // SAFETY: as above.
    property(s, key).is_some_and(|v| unsafe { v.Anonymous.Anonymous.vt == VT_BOOL && v.Anonymous.Anonymous.Anonymous.boolVal.as_bool() })
}

/// The format the user chose for the device, a WAVEFORMATEX in a blob.
fn device_format(s: &IPropertyStore) -> Option<Format> {
    let v = property(s, &PKEY_AudioEngine_DeviceFormat)?;
    // SAFETY: as above; the blob states its own size.
    unsafe {
        let v = &v.Anonymous.Anonymous;
        if v.vt != VT_BLOB || v.Anonymous.blob.pBlobData.is_null() {
            return None;
        }
        Format::parse(std::slice::from_raw_parts(v.Anonymous.blob.pBlobData, v.Anonymous.blob.cbSize as usize))
    }
}

/// The engine's format as the system wrote it, and what we make of it.
fn mix_format(c: &IAudioClient) -> Try<(CoMem<WAVEFORMATEX>, Option<Format>)> {
    // SAFETY: on success the pointer is a WAVEFORMATEX followed by `cbSize` bytes.
    unsafe {
        let p = CoMem(c.GetMixFormat().at("IAudioClient::GetMixFormat")?);
        let n = EX + (*p.0).cbSize as usize;
        let f = Format::parse(std::slice::from_raw_parts(p.0.cast::<u8>(), n));
        Ok((p, f))
    }
}

fn direction(d: &IMMDevice) -> Option<Direction> {
    // SAFETY: plain call.
    match unsafe { d.cast::<IMMEndpoint>().ok()?.GetDataFlow().ok()? } {
        f if f == eCapture => Some(Direction::Input),
        f if f == eRender => Some(Direction::Output),
        _ => None,
    }
}
fn flow(d: Direction) -> EDataFlow {
    match d {
        Direction::Input => eCapture,
        Direction::Output => eRender,
    }
}

fn store(d: &IMMDevice) -> Try<IPropertyStore> {
    // SAFETY: plain call.
    unsafe { d.OpenPropertyStore(STGM_READ) }.at("IMMDevice::OpenPropertyStore")
}
fn endpoint_id(d: &IMMDevice) -> Try<String> {
    // SAFETY: plain call.
    unsafe { d.GetId() }.map(take_string).at("IMMDevice::GetId")
}
fn is_active(d: &IMMDevice) -> bool {
    // SAFETY: plain call.
    unsafe { d.GetState() }.is_ok_and(|s| s == DEVICE_STATE_ACTIVE)
}
fn find(e: &IMMDeviceEnumerator, id: &str) -> Try<IMMDevice> {
    let id = to_wide(id);
    // SAFETY: a NUL-terminated string that outlives the call.
    unsafe { e.GetDevice(PCWSTR(id.as_ptr())) }.at("IMMDeviceEnumerator::GetDevice")
}

/// The ids by which Windows matched the driver to the device.
fn hardware_ids(instance: &str) -> Vec<String> {
    let id = to_wide(instance);
    let (mut node, mut kind, mut size) = (0, DEVPROPTYPE(0), 0);
    // SAFETY: `size` is in bytes and describes the buffer passed with it.
    unsafe {
        if CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS
            || CM_Get_DevNode_PropertyW(node, &DEVPKEY_Device_HardwareIds, &mut kind, None, &mut size, 0) != CR_BUFFER_SMALL
        {
            return Vec::new();
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        let got = CM_Get_DevNode_PropertyW(node, &DEVPKEY_Device_HardwareIds, &mut kind, Some(buf.as_mut_ptr().cast()), &mut size, 0);
        if got == CR_SUCCESS && kind == DEVPROP_TYPE_STRING_LIST { from_wide_list(&buf) } else { Vec::new() }
    }
}

#[derive(Clone)]
struct Adapter {
    instance: String,
    hardware_ids: Vec<String>,
}

/// What the control thread owns.
struct Registry {
    jobs: Sender<Job>,
    enumerator: Option<IMMDeviceEnumerator>,
    /// Alive while registered: the enumerator does not count references to it.
    watcher: Option<IMMNotificationClient>,
    watch: bool,
    /// By endpoint id. An endpoint never moves to another adapter.
    adapters: HashMap<String, Adapter>,
}

impl Registry {
    fn enumerator(&mut self) -> Try<IMMDeviceEnumerator> {
        if self.enumerator.is_none() {
            self.enumerator = Some(new_enumerator()?);
        }
        if self.watch {
            // Tried again on every call; only `events` depends on it.
            let _ = self.register();
        }
        Ok(self.enumerator.clone().unwrap())
    }

    fn register(&mut self) -> Try<()> {
        self.watch = true;
        if self.enumerator.is_none() {
            self.enumerator = Some(new_enumerator()?);
        }
        if self.watcher.is_none() {
            let w: IMMNotificationClient = Watcher { jobs: self.jobs.clone() }.into();
            // SAFETY: `watcher` keeps the object alive until it is unregistered.
            unsafe { self.enumerator.as_ref().unwrap().RegisterEndpointNotificationCallback(&w) }.at("IMMDeviceEnumerator::RegisterEndpointNotificationCallback")?;
            self.watcher = Some(w);
        }
        Ok(())
    }

    fn release(&mut self) {
        if let (Some(e), Some(w)) = (self.enumerator.take(), self.watcher.take()) {
            // SAFETY: registered with this enumerator. We are not inside a notification.
            if unsafe { e.UnregisterEndpointNotificationCallback(&w) }.is_err() {
                // The system may still hold the uncounted pointer: leak both rather than crash.
                std::mem::forget((e, w));
            }
        }
    }

    /// The device behind the endpoint, as the topology knows it.
    fn adapter(&mut self, id: &str, d: &IMMDevice, s: &IPropertyStore) -> Adapter {
        if let Some(a) = self.adapters.get(id) {
            return a.clone();
        }
        let look = || -> Try<Option<String>> {
            let t: IDeviceTopology = activate(d)?;
            // SAFETY: plain calls; the string is freed by `take_string`.
            let other = unsafe { t.GetConnector(0).at("IDeviceTopology::GetConnector")?.GetDeviceIdConnectedTo() }.map(take_string).at("IConnector::GetDeviceIdConnectedTo")?;
            Ok(text(&store(&find(self.enumerator.as_ref().unwrap(), &other)?)?, &PKEY_Device_InstanceId))
        };
        if let Ok(Some(instance)) = look() {
            let a = Adapter { hardware_ids: hardware_ids(&instance), instance };
            self.adapters.insert(id.into(), a.clone());
            return a;
        }
        // The bus is better than nothing. The id keeps unrelated endpoints apart.
        let bus = text(s, &PKEY_Device_EnumeratorName).filter(|b| b != "SWD" && b != "MMDEVAPI").unwrap_or_default();
        Adapter { instance: format!("{bus}\\{id}"), hardware_ids: Vec::new() }
    }

    fn describe(&mut self, d: &IMMDevice) -> Try<DeviceInfo> {
        let (id, s) = (endpoint_id(d)?, store(d)?);
        let direction = direction(d).ok_or(Fail("IMMEndpoint::GetDataFlow", 0))?;
        let form = number(&s, &PKEY_AudioEndpoint_FormFactor).unwrap_or(UNKNOWN_FORM);
        let adapter = self.adapter(&id, d, &s);
        // Looking does not open the microphone. If even that is forbidden, the property still tells
        // the rate and the number of channels.
        let client: Try<IAudioClient> = activate(d);
        let mix = client.as_ref().ok().and_then(|c| mix_format(c).ok());
        let format = mix.as_ref().and_then(|m| m.1).or_else(|| device_format(&s)).ok_or(Fail("no usable device format", 0))?;
        let periods = match (&client, &mix) {
            (Ok(c), Some(m)) => engine_periods(c, m.0.0, format.rate),
            _ => Periods { default: 0, fundamental: 0, min: 0, max: 0 },
        };
        let e = Endpoint {
            channels: format.channels as u32,
            // Unknown until a stream runs: time stamps then contain all the system knows.
            device_latency: 0,
            safety_offset: 0,
            stream_latency: 0,
            buffer_frames: periods.default,
            buffer_range: (periods.min, periods.max),
        };
        let (input, output) = match direction {
            Direction::Input => (Some(e), None),
            Direction::Output => (None, Some(e)),
        };
        Ok(DeviceInfo {
            uid: uid(text(&s, &PKEY_AUDIO_ENDPOINT_STABLE_ID), id),
            name: text(&s, &PKEY_Device_FriendlyName).unwrap_or_default(),
            manufacturer: text(&s, &PKEY_DeviceInterface_FriendlyName).unwrap_or_default(),
            transport: transport(&adapter.instance, form),
            hidden: false,
            rate: format.rate as f64,
            clock_domain: 0,
            input,
            output,
        })
    }

    fn active(&mut self) -> Try<Vec<IMMDevice>> {
        // SAFETY: plain calls.
        unsafe {
            let all = self.enumerator()?.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE).at("IMMDeviceEnumerator::EnumAudioEndpoints")?;
            // A device may vanish between the calls; skip it.
            Ok((0..all.GetCount().at("IMMDeviceCollection::GetCount")?).filter_map(|i| all.Item(i).ok()).collect())
        }
    }

    fn device(&mut self, id: &str) -> Result<DeviceInfo> {
        let found = self.enumerator().and_then(|e| find(&e, id));
        match found {
            Ok(d) if is_active(&d) => Ok(self.describe(&d)?),
            Err(f) if classify(f.1) == Fault::ServiceDown => Err(f.into()),
            // Unplugged, disabled, unknown, or an id from another computer.
            _ => Err(AudioError::NoSuchDevice(id.into())),
        }
    }

    fn default_device(&mut self, d: Direction) -> Result<Option<String>> {
        // SAFETY: plain call.
        match unsafe { self.enumerator()?.GetDefaultAudioEndpoint(flow(d), eConsole) }.at("IMMDeviceEnumerator::GetDefaultAudioEndpoint") {
            Ok(d) => Ok(Some(uid(text(&store(&d)?, &PKEY_AUDIO_ENDPOINT_STABLE_ID), endpoint_id(&d)?))),
            Err(f) if classify(f.1) == Fault::NotFound => Ok(None),
            Err(f) => Err(f.into()),
        }
    }

    fn cables(&mut self) -> Try<Vec<Cable>> {
        let mut facts = Vec::new();
        for d in self.active()? {
            let (Ok(id), Ok(s), Some(direction)) = (endpoint_id(&d), store(&d), direction(&d)) else { continue };
            let a = self.adapter(&id, &d, &s);
            facts.push(EndpointFacts {
                uid: uid(text(&s, &PKEY_AUDIO_ENDPOINT_STABLE_ID), id),
                direction,
                name: text(&s, &PKEY_Device_FriendlyName).unwrap_or_default(),
                description: text(&s, &PKEY_Device_DeviceDesc).unwrap_or_default(),
                adapter: a.instance,
                hardware_ids: a.hardware_ids,
            });
        }
        Ok(find_cables(&facts))
    }

    /// Whether the audio service answers again after a failure.
    fn service_is_up(&mut self) -> bool {
        let probe = || -> Try<()> {
            // SAFETY: plain call.
            let d = unsafe { new_enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole) }.at("GetDefaultAudioEndpoint")?;
            mix_format(&activate(&d)?).map(|_| ())
        };
        // Any other error comes from a living service, as when there is no device at all.
        probe().err().is_none_or(|f| classify(f.1) != Fault::ServiceDown)
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.release();
    }
}

/// Periods of the shared engine. Falls back to the fixed period of older interfaces.
fn engine_periods(c: &IAudioClient, format: *const WAVEFORMATEX, rate: u32) -> Periods {
    let mut p = Periods { default: 0, fundamental: 0, min: 0, max: 0 };
    // SAFETY: plain out-parameters; `format` points to the client's own mix format.
    unsafe {
        let asked = c.cast::<IAudioClient3>().and_then(|c| c.GetSharedModeEnginePeriod(format, &mut p.default, &mut p.fundamental, &mut p.min, &mut p.max));
        if asked.is_err() || p.default == 0 {
            let mut hns = 0;
            let _ = c.GetDevicePeriod(Some(&mut hns), None);
            let n = hns_to_frames(if hns > 0 { hns } else { 100_000 }, rate);
            p = Periods { default: n, fundamental: 0, min: n, max: n };
        }
    }
    p
}

// ---- notifications ------------------------------------------------------------------------------

enum Job {
    Call(Box<dyn FnOnce(&mut Registry) + Send>),
    Event(DeviceEvent),
    ServiceDown,
    Quit,
}

/// Called by the system on its own threads. Must not block, and must not touch the enumerator:
/// everything is handed to the control thread.
#[implement(IMMNotificationClient)]
struct Watcher {
    jobs: Sender<Job>,
}

impl Watcher {
    fn tell(&self, e: DeviceEvent) -> windows::core::Result<()> {
        let _ = self.jobs.send(Job::Event(e));
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Watcher_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        self.tell(DeviceEvent::DevicesChanged)
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.tell(DeviceEvent::DevicesChanged)
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.tell(DeviceEvent::DevicesChanged)
    }
    fn OnDefaultDeviceChanged(&self, f: EDataFlow, role: ERole, _: &PCWSTR) -> windows::core::Result<()> {
        // One change arrives once per role; we follow the role `default_device` asks for.
        if role != eConsole {
            return Ok(());
        }
        self.tell(DeviceEvent::DefaultChanged(if f == eCapture { Direction::Input } else { Direction::Output }))
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, key: &PROPERTYKEY) -> windows::core::Result<()> {
        // Some drivers change private properties all the time.
        let is = |k: &PROPERTYKEY| k.fmtid == key.fmtid && k.pid == key.pid;
        if is(&PKEY_AudioEngine_DeviceFormat) || is(&PKEY_Device_FriendlyName) || is(&PKEY_Device_DeviceDesc) { self.tell(DeviceEvent::DevicesChanged) } else { Ok(()) }
    }
}

fn control_thread(rx: Receiver<Job>, jobs: Sender<Job>, subs: Subscribers) {
    // If this fails every call below fails with CO_E_NOTINITIALIZED and reports it.
    let _com = Com::enter();
    let mut r = Registry { jobs, enumerator: None, watcher: None, watch: false, adapters: HashMap::new() };
    let mut down: Option<Instant> = None;
    loop {
        let job = match rx.recv_timeout(if down.is_some() { SERVICE_PROBE } else { Duration::from_secs(3600) }) {
            Ok(j) => Some(j),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match job {
            Some(Job::Call(f)) => f(&mut r),
            Some(Job::Event(e)) => broadcast(&subs, e),
            Some(Job::ServiceDown) => {
                // Registrations do not survive the service; start over when it is back.
                r.release();
                down.get_or_insert_with(Instant::now);
            }
            Some(Job::Quit) => return,
            None => {}
        }
        if down.is_some_and(|t| t.elapsed() >= SERVICE_PROBE) {
            down = Some(Instant::now());
            if r.service_is_up() && r.enumerator().is_ok() {
                down = None;
                broadcast(&subs, DeviceEvent::ServiceRestarted);
            }
        }
    }
}

// ---- opening a stream ---------------------------------------------------------------------------

/// How one device is opened. The default is right for nearly everybody.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Bypass the manufacturer's effects (noise suppression, equaliser). Can lower the latency, but
    /// built-in microphones may sound worse without them. Ignored where unsupported.
    pub raw: bool,
    /// Take the device away from every other program for the lowest latency. Falls back to shared
    /// mode when that is not possible.
    pub exclusive: bool,
}

#[derive(Clone, Copy, Default)]
struct PerDevice {
    options: Options,
    /// Shortest period that has not caused trouble, frames.
    floor: u32,
}
type Table = Arc<Mutex<HashMap<String, PerDevice>>>;

struct Opened {
    client: IAudioClient,
    format: Format,
    /// Frames between two events, and what that would be without a low-latency stream.
    period: u32,
    default: u32,
    buffer: u32,
    /// IAudioClient::GetStreamLatency, seconds.
    latency: f64,
    exclusive: bool,
    raw: bool,
    /// Declared last, so it outlives the client, which signals it.
    event: Event,
}

impl Opened {
    /// The steps every mode shares after a successful Initialize.
    fn finish(client: IAudioClient, format: Format, period: Option<u32>, default: u32, exclusive: bool, raw: bool) -> Try<Self> {
        let event = Event::new()?;
        // SAFETY: the event outlives the client, see the field order.
        unsafe {
            client.SetEventHandle(event.0).at("IAudioClient::SetEventHandle")?;
            let buffer = client.GetBufferSize().at("IAudioClient::GetBufferSize")?;
            let latency = client.GetStreamLatency().unwrap_or(0) as f64 * 1e-7;
            Ok(Self { client, format, period: period.unwrap_or(buffer), default, buffer, latency, exclusive, raw, event })
        }
    }

    /// What the system adds beyond the one period we account for ourselves, seconds.
    fn beyond_period(&self) -> f64 {
        (self.latency - self.period as f64 / self.format.rate as f64).max(0.0)
    }
}

/// A client that has not been initialised. A failed Initialize can leave a client unusable, so every
/// attempt gets a fresh one.
fn fresh(d: &IMMDevice, raw: bool) -> Try<IAudioClient> {
    let c: IAudioClient = activate(d)?;
    match c.cast::<IAudioClient2>() {
        Ok(c2) => {
            // "Communications" would make Windows turn down every other program.
            let p = AudioClientProperties {
                cbSize: size_of::<AudioClientProperties>() as u32,
                bIsOffload: false.into(),
                eCategory: AudioCategory_Other,
                Options: if raw { AUDCLNT_STREAMOPTIONS_RAW } else { AUDCLNT_STREAMOPTIONS_NONE },
            };
            // SAFETY: the structure states its size.
            let r = unsafe { c2.SetClientProperties(&p) }.at("IAudioClient2::SetClientProperties");
            if raw { r? }
        }
        Err(e) if raw => return Err(Fail("IAudioClient2", code(e))),
        Err(_) => {}
    }
    Ok(c)
}

fn open_shared(d: &IMMDevice, raw: bool, asked: u32, notes: &mut Vec<String>) -> Try<Opened> {
    let first = fresh(d, raw)?;
    let (mix, parsed) = mix_format(&first)?;
    // SAFETY: valid as long as `mix`; packed fields are copied.
    let (channels, rate) = unsafe { ((*mix.0).nChannels, (*mix.0).nSamplesPerSec) };
    let periods = engine_periods(&first, mix.0, rate);
    let mut next = Some(first);
    let mut client = || next.take().map_or_else(|| fresh(d, raw), Ok);

    if let (Some(format), Some(mut period)) = (parsed, low_latency_period(asked, &periods)) {
        for attempt in 0..2 {
            let c = client()?;
            let c3 = c.cast::<IAudioClient3>().at("IAudioClient3")?;
            // SAFETY: `mix` is the client's own format and outlives the call.
            let f = match unsafe { c3.InitializeSharedAudioStream(AUDCLNT_STREAMFLAGS_EVENTCALLBACK, period, mix.0, None) }.at("IAudioClient3::InitializeSharedAudioStream") {
                Ok(()) => return Opened::finish(c, format, Some(period), periods.default, false, raw),
                Err(f) => f,
            };
            if classify(f.1).is_final() {
                return Err(f);
            }
            let running = (f.1 == hr::ENGINE_PERIODICITY_LOCKED && attempt == 0).then(|| current_period(&c3)).flatten();
            match running {
                // Another program has set the engine's period. Join it.
                Some(p) if p < periods.default => {
                    notes.push(format!("period {p} set by another program"));
                    period = p;
                }
                _ => {
                    notes.push(format!("no low latency: {}", hresult_name(f.1).unwrap_or("error")));
                    break;
                }
            }
        }
    }

    // The classic way: the engine's default period, in the engine's format.
    let c = client()?;
    let (format, ours);
    let (pointer, flags) = match parsed {
        Some(f) => {
            format = f;
            (mix.0.cast_const(), 0)
        }
        None => {
            // An unknown layout. Let Windows convert.
            format = Format::new(Sample::F32, channels, rate);
            ours = format.to_bytes();
            notes.push("converted by Windows".into());
            (ours.as_ptr().cast(), AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY)
        }
    };
    // SAFETY: `pointer` is a complete format that outlives the call.
    unsafe { c.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK | flags, 0, 0, pointer, None) }.at("IAudioClient::Initialize")?;
    Opened::finish(c, format, Some(periods.default), periods.default, false, raw)
}

fn current_period(c: &IAudioClient3) -> Option<u32> {
    let (mut p, mut n) = (null_mut(), 0);
    // SAFETY: plain out-parameters; the format is freed at the end.
    unsafe {
        let r = c.GetCurrentSharedModeEnginePeriod(&mut p, &mut n);
        let _free = CoMem(p);
        r.ok()?;
    }
    (n > 0).then_some(n)
}

fn open_exclusive(d: &IMMDevice, s: &IPropertyStore, asked: u32) -> Try<Opened> {
    let probe: IAudioClient = activate(d)?;
    let (_, mix) = mix_format(&probe)?;
    let chosen = device_format(s);
    let base = mix.or(chosen).ok_or(Fail("no usable device format", hr::UNSUPPORTED_FORMAT))?;
    let (mut default, mut minimum) = (0, 0);
    // SAFETY: plain out-parameters.
    unsafe { probe.GetDevicePeriod(Some(&mut default), Some(&mut minimum)) }.at("IAudioClient::GetDevicePeriod")?;
    let mut last = Fail("IAudioClient::IsFormatSupported", hr::UNSUPPORTED_FORMAT);
    for f in exclusive_candidates(&base, chosen) {
        let bytes = f.to_bytes();
        let p = bytes.as_ptr().cast::<WAVEFORMATEX>();
        // SAFETY: `p` is a complete WAVEFORMATEXTENSIBLE for all calls below. No closest match may be
        // asked for in exclusive mode.
        unsafe {
            if probe.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, p, None) != S_OK {
                continue;
            }
            // Event-driven exclusive streams need buffer and period to be equal.
            let start = |hns: i64| -> Try<(IAudioClient, Try<()>)> {
                let c: IAudioClient = activate(d)?;
                let r = c.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, hns, hns, p, None).at("IAudioClient::Initialize");
                Ok((c, r))
            };
            let (mut c, mut r) = start(exclusive_hns(asked, minimum, f.rate))?;
            if matches!(r, Err(Fail(_, hr::BUFFER_SIZE_NOT_ALIGNED))) {
                // The failed client knows the next size that fits. It must be gone before the retry.
                let n = c.GetBufferSize().at("IAudioClient::GetBufferSize")?;
                drop(c);
                (c, r) = start(frames_to_hns(n, f.rate))?;
            }
            match r {
                Ok(()) => return Opened::finish(c, f, None, hns_to_frames(default, f.rate), true, false),
                Err(f) if classify(f.1).is_final() => return Err(f),
                Err(f) => last = f,
            }
        }
    }
    Err(last)
}

fn open_device(d: &IMMDevice, asked: u32, o: Options, notes: &mut Vec<String>) -> Try<Opened> {
    let s = store(d)?;
    if o.exclusive {
        match open_exclusive(d, &s, asked) {
            Ok(x) => return Ok(x),
            // Shared mode may work where exclusive mode is forbidden or the device is in use.
            Err(f) if classify(f.1).is_final() && classify(f.1) != Fault::InUse => return Err(f),
            Err(f) => notes.push(format!("no exclusive mode: {}", hresult_name(f.1).unwrap_or("error"))),
        }
    }
    if o.raw && flag(&s, &PKEY_Devices_AudioDevice_RawProcessingSupported) {
        match open_shared(d, true, asked, notes) {
            Err(f) if !classify(f.1).is_final() => {}
            r => return r,
        }
    }
    if o.raw {
        notes.push("raw mode unsupported".into());
    }
    open_shared(d, false, asked, notes)
}

// ---- the stream's thread ------------------------------------------------------------------------

struct RenderCom {
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: Option<IAudioClock>,
    block: usize,
}

impl RenderPort for RenderCom {
    fn queued(&mut self) -> Hr<u32> {
        // SAFETY: plain call on an initialised client.
        unsafe { self.client.GetCurrentPadding() }.map_err(code)
    }
    fn position(&mut self) -> Hr<(u64, u64)> {
        let (mut p, mut t) = (0, 0);
        // SAFETY: plain out-parameters.
        unsafe { self.clock.as_ref().ok_or(-1)?.GetPosition(&mut p, Some(&mut t)) }.map_err(code)?;
        Ok((p, t))
    }
    fn write(&mut self, frames: u32, fill: &mut dyn FnMut(&mut [u8]) -> bool) -> Hr<()> {
        // SAFETY: GetBuffer hands out `frames` whole frames that are ours until ReleaseBuffer. `fill`
        // does not panic (it guards the callback), so the two calls always pair up.
        unsafe {
            let p = self.render.GetBuffer(frames).map_err(code)?;
            if p.is_null() {
                return Err(hr::BUFFER_ERROR);
            }
            let ok = fill(std::slice::from_raw_parts_mut(p, frames as usize * self.block));
            self.render.ReleaseBuffer(frames, if ok { 0 } else { FLAG_SILENT }).map_err(code)
        }
    }
}

struct CaptureCom {
    capture: IAudioCaptureClient,
    block: usize,
}

impl CapturePort for CaptureCom {
    fn next(&mut self, take: &mut dyn FnMut(&Packet)) -> Hr<bool> {
        let (mut p, mut frames, mut flags, mut position, mut qpc_hns) = (null_mut(), 0, 0, 0, 0);
        // SAFETY: as in `write`. An empty buffer is a success with zero frames (AUDCLNT_S_BUFFER_EMPTY),
        // and then nothing needs to be released.
        unsafe {
            self.capture.GetBuffer(&mut p, &mut frames, &mut flags, Some(&mut position), Some(&mut qpc_hns)).map_err(code)?;
            if frames == 0 {
                return Ok(false);
            }
            let data = if p.is_null() { &[][..] } else { std::slice::from_raw_parts(p, frames as usize * self.block) };
            if p.is_null() {
                flags |= FLAG_SILENT;
            }
            take(&Packet { data, frames, flags, position, qpc_hns });
            self.capture.ReleaseBuffer(frames).map_err(code)?;
        }
        Ok(true)
    }
}

enum Client {
    In(Box<dyn InputSink>, u32),
    Out(Box<dyn OutputSource>),
}

enum End {
    /// The stream was closed, or never started.
    Asked,
    Unstable,
    Fault(i32),
}

struct Setup {
    device: DeviceInfo,
    direction: Direction,
    asked: u32,
    options: Options,
    table: Table,
    jobs: Sender<Job>,
    subs: Subscribers,
    counters: Arc<Counters>,
    stop: Arc<Event>,
}

/// Waits for events and serves them until told to stop or the device is lost.
fn serve(s: &Setup, o: &Opened, mut pass: impl FnMut(f64) -> Hr<Verdict>) -> End {
    let handles = [s.stop.0, o.event.0];
    let mut strikes = 0;
    loop {
        // SAFETY: both handles are open.
        let w = unsafe { WaitForMultipleObjects(&handles, false, WAIT_MS) };
        let now = host_now();
        let r = if w == WAIT_OBJECT_0 {
            return End::Asked;
        } else if w.0 == WAIT_OBJECT_0.0 + 1 {
            pass(now)
        } else if w == WAIT_TIMEOUT {
            // The engine may simply stop signalling when a device goes away.
            // SAFETY: plain call.
            unsafe { o.client.GetCurrentPadding() }.map(|_| Verdict::Fine).map_err(code)
        } else {
            Err(code(Error::from_thread()))
        };
        match r {
            Ok(Verdict::Unstable) if o.period < o.default => return End::Unstable,
            Ok(_) => strikes = 0,
            Err(e) if classify(e) == Fault::Transient && strikes < MAX_STRIKES => {
                strikes += 1;
                s.counters.rejected.fetch_add(1, Relaxed);
            }
            Err(e) => return End::Fault(e),
        }
    }
}

/// Starts the stream with its callback and serves it. An error means it never started.
fn run(s: &Setup, o: &Opened, client: Client, started: &SyncSender<Try<()>>) -> Try<End> {
    let cfg = IoConfig { format: o.format, period: o.period, buffer: o.buffer, exclusive: o.exclusive };
    let start = || -> Try<()> {
        // SAFETY: plain call; the event handle is set and not signalled.
        unsafe { o.client.Start() }.at("IAudioClient::Start")?;
        let _ = started.send(Ok(()));
        Ok(())
    };
    match client {
        Client::In(sink, channel) => {
            // SAFETY: a service of an initialised capture client.
            let capture: IAudioCaptureClient = unsafe { o.client.GetService() }.at("IAudioClient::GetService(IAudioCaptureClient)")?;
            let mut port = CaptureCom { capture, block: o.format.block() };
            let mut io = CaptureIo::new(cfg, channel, sink, s.counters.clone(), host_now());
            start()?;
            Ok(serve(s, o, |now| io.pass(&mut port, now, host_now)))
        }
        Client::Out(source) => {
            // SAFETY: services of an initialised render client.
            let render: IAudioRenderClient = unsafe { o.client.GetService() }.at("IAudioClient::GetService(IAudioRenderClient)")?;
            let clock: Option<IAudioClock> = unsafe { o.client.GetService() }.ok();
            // The frequency never changes, so one question is enough.
            let frequency = clock.as_ref().and_then(|c| unsafe { c.GetFrequency() }.ok()).unwrap_or(0);
            // When a chat app opens its call, Windows turns every other program down by 80 %, and our
            // voice into the virtual microphone with it.
            // SAFETY: as above; the preference counts from the next start of the stream.
            let _ = unsafe { o.client.GetService::<IAudioSessionControl>().and_then(|c| c.cast::<IAudioSessionControl2>()).and_then(|c| c.SetDuckingPreference(true)) };
            let mut port = RenderCom { client: o.client.clone(), render, clock: clock.filter(|_| frequency > 0), block: o.format.block() };
            let mut io = RenderIo::new(cfg, source, frequency, o.beyond_period(), s.counters.clone(), host_now());
            io.prepare(&mut port).map_err(|e| Fail("IAudioRenderClient::GetBuffer", e))?;
            start()?;
            Ok(serve(s, o, |now| io.pass(&mut port, now, host_now)))
        }
    }
}

fn stream_info(s: &Setup, o: &Opened, notes: &[String]) -> StreamInfo {
    let rate = o.format.rate as f64;
    let beyond = (o.beyond_period() * rate).round() as u32;
    let safety_offset = match s.direction {
        // Event-driven exclusive streams alternate between two buffers.
        Direction::Output if o.exclusive => o.buffer,
        Direction::Output => Queue::new(o.period, o.buffer, rate).target().saturating_sub(o.period) + beyond,
        Direction::Input => beyond,
    };
    let range = s.device.endpoint(s.direction).map_or((0, 0), |e| e.buffer_range);
    let mode = if o.exclusive { "exclusive" } else if o.period < o.default { "shared, low latency" } else { "shared" };
    let mut detail = format!("{mode}{}, {} of {} frames, {:?}, {:.1} ms stream latency", if o.raw { ", raw" } else { "" }, o.period, o.buffer, o.format.sample, o.latency * 1e3);
    for n in notes {
        detail = detail + "; " + n;
    }
    StreamInfo {
        uid: s.device.uid.clone(),
        name: s.device.name.clone(),
        direction: s.direction,
        transport: s.device.transport,
        rate,
        clock_domain: 0,
        endpoint: Endpoint { channels: o.format.channels as u32, device_latency: 0, safety_offset, stream_latency: 0, buffer_frames: o.period, buffer_range: range },
        detail,
    }
}

fn io_thread(s: Setup, info: SyncSender<Try<StreamInfo>>, client: Receiver<Client>, started: SyncSender<Try<()>>) {
    let _com = match Com::enter() {
        Ok(c) => c,
        Err(f) => return drop(info.send(Err(f))),
    };
    let priority = ProAudio::enter(AVRT_PRIORITY_CRITICAL);
    let mut notes = Vec::new();
    if priority.is_none() {
        notes.push("no MMCSS priority".into());
    }
    let open = |notes: &mut Vec<String>| -> Try<_> {
        let d = find(&new_enumerator()?, &s.device.uid)?;
        Ok((open_device(&d, s.asked, s.options, notes)?, d))
    };
    let (o, device) = match open(&mut notes) {
        Ok(x) => x,
        Err(f) => return drop(info.send(Err(f))),
    };
    let _ = info.send(Ok(stream_info(&s, &o, &notes)));
    let Ok(client) = client.recv() else { return };
    let (period, default) = (o.period, o.default);
    let end = run(&s, &o, client, &started);
    // Release every audio interface before anybody opens the device again.
    // SAFETY: plain call; stopping a stream that is gone or never ran only returns an error.
    let _ = unsafe { o.client.Stop() };
    drop(o);
    drop(priority);
    let uid = s.device.uid.clone();
    let event = match end {
        Err(f) => return drop(started.send(Err(f))),
        Ok(End::Asked) => return,
        Ok(End::Unstable) => {
            s.table.lock().unwrap().entry(uid.clone()).or_default().floor = longer_period(period, default);
            DeviceEvent::FormatChanged(uid)
        }
        Ok(End::Fault(e)) => {
            if classify(e) == Fault::ServiceDown {
                let _ = s.jobs.send(Job::ServiceDown);
            }
            if is_active(&device) { DeviceEvent::FormatChanged(uid) } else { DeviceEvent::Died(uid) }
        }
    };
    broadcast(&s.subs, event);
}

/// Stops the thread and waits until it has released everything, callback included.
struct IoThread {
    stop: Arc<Event>,
    handle: Option<JoinHandle<()>>,
}
impl Drop for IoThread {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct WasapiStream {
    info: StreamInfo,
    counters: Arc<Counters>,
    _thread: IoThread,
}

impl Stream for WasapiStream {
    fn info(&self) -> &StreamInfo {
        &self.info
    }
    fn stats(&self) -> StreamStats {
        self.counters.stats()
    }
}

// ---- the backend --------------------------------------------------------------------------------

struct Hub {
    jobs: Sender<Job>,
    subs: Subscribers,
    table: Table,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Clone)]
pub struct Wasapi {
    hub: Arc<Hub>,
    pub worker_priority: WorkerPriority,
}

impl Default for Wasapi {
    fn default() -> Self {
        Self::new()
    }
}

impl Wasapi {
    pub fn new() -> Self {
        let (jobs, rx) = channel();
        let subs = Subscribers::default();
        let (j, s) = (jobs.clone(), subs.clone());
        // Without this thread every call reports an error.
        let thread = std::thread::Builder::new().name("audio-control".into()).spawn(move || control_thread(rx, j, s)).ok();
        Self { hub: Arc::new(Hub { jobs, subs, table: Table::default(), thread }), worker_priority: WorkerPriority::default() }
    }

    /// Changes how a device is opened. A running session reopens it at once.
    pub fn set_options(&self, uid: &str, options: Options) {
        let mut t = self.hub.table.lock().unwrap();
        // Another mode deserves another chance at the shortest period.
        t.insert(uid.into(), PerDevice { options, floor: 0 });
        drop(t);
        broadcast(&self.hub.subs, DeviceEvent::FormatChanged(uid.into()));
    }
    pub fn options(&self, uid: &str) -> Options {
        self.hub.table.lock().unwrap().get(uid).copied().unwrap_or_default().options
    }

    /// Runs `f` on the control thread and waits for the answer.
    fn call<T: Send + 'static>(&self, f: impl FnOnce(&mut Registry) -> Result<T> + Send + 'static) -> Result<T> {
        let (tx, rx) = sync_channel(1);
        let _ = self.hub.jobs.send(Job::Call(Box::new(move |r| drop(tx.send(f(r))))));
        let r = rx.recv().unwrap_or(Err(AudioError::Os("audio control thread", -1)));
        if matches!(&r, Err(AudioError::Os(_, c)) if classify(*c) == Fault::ServiceDown) {
            let _ = self.hub.jobs.send(Job::ServiceDown);
        }
        r
    }

    fn open(&self, cfg: &StreamConfig, d: Direction, make: impl FnOnce(&StreamInfo) -> Client) -> Result<Box<dyn Stream>> {
        let device = self.device(&cfg.uid)?;
        if device.endpoint(d).is_none() {
            return Err(AudioError::NoSuchDirection(cfg.uid.clone(), d));
        }
        let uid = device.uid.clone();
        let per = self.hub.table.lock().unwrap().get(&uid).copied().unwrap_or_default();
        let failed = |f: Fail| {
            if classify(f.1) == Fault::ServiceDown {
                let _ = self.hub.jobs.send(Job::ServiceDown);
            }
            audio_error(f.0, f.1, &uid, d)
        };
        let lost = |_| AudioError::Os("audio thread", -1);

        let (stop, counters) = (Arc::new(Event::new().map_err(failed)?), Arc::new(Counters::default()));
        let setup = Setup {
            device, direction: d, asked: cfg.buffer_frames.max(per.floor), options: per.options, table: self.hub.table.clone(), jobs: self.hub.jobs.clone(),
            subs: self.hub.subs.clone(), counters: counters.clone(), stop: stop.clone(),
        };
        let ((info_tx, info_rx), (client_tx, client_rx), (started_tx, started_rx)) = (sync_channel(1), sync_channel(1), sync_channel(1));
        let name = if d == Direction::Input { "audio-in" } else { "audio-out" };
        let handle = std::thread::Builder::new().name(name.into()).spawn(move || io_thread(setup, info_tx, client_rx, started_tx));
        // From here on dropping `thread` cleans up on every path. It waits for the thread, which may
        // wait for `client_tx`, so that must be gone first: declared later, dropped earlier.
        let thread = IoThread { stop, handle: Some(handle.map_err(|e| AudioError::Os("thread", e.raw_os_error().unwrap_or(-1)))?) };
        let client_tx = client_tx;
        let info = info_rx.recv().map_err(lost)?.map_err(failed)?;
        let _ = client_tx.send(make(&info));
        started_rx.recv().map_err(lost)?.map_err(failed)?;
        Ok(Box::new(WasapiStream { info, counters, _thread: thread }))
    }
}

impl Backend for Wasapi {
    fn now(&self) -> f64 {
        host_now()
    }
    fn sleep(&self, d: Duration) {
        // The standard library uses a high-resolution timer.
        std::thread::sleep(d);
    }
    fn devices(&self) -> Result<Vec<DeviceInfo>> {
        self.call(|r| Ok(r.active()?.iter().filter_map(|d| r.describe(d).ok()).collect()))
    }
    fn device(&self, uid: &str) -> Result<DeviceInfo> {
        let id = uid.to_string();
        self.call(move |r| r.device(&id))
    }
    fn default_device(&self, d: Direction) -> Result<Option<String>> {
        self.call(move |r| r.default_device(d))
    }
    fn cables(&self) -> Result<Vec<Cable>> {
        self.call(|r| Ok(r.cables()?))
    }
    fn open_input(&self, cfg: &StreamConfig, make: MakeInput<'_>) -> Result<Box<dyn Stream>> {
        self.open(cfg, Direction::Input, |i| Client::In(make(i), cfg.channel.min(i.endpoint.channels - 1)))
    }
    fn open_output(&self, cfg: &StreamConfig, make: MakeOutput<'_>) -> Result<Box<dyn Stream>> {
        self.open(cfg, Direction::Output, |i| Client::Out(make(i)))
    }
    fn spawn_worker(&self, name: &str, _period: f64, work: Box<dyn Work>) -> Result<Box<dyn Worker>> {
        let priority = self.worker_priority;
        // Below the IO threads, which must always be able to interrupt it.
        let enter = move || match priority {
            WorkerPriority::RealTime => ProAudio::enter(AVRT_PRIORITY_NORMAL),
            WorkerPriority::UserInteractive => {
                // SAFETY: affects only the calling thread.
                let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
                None
            }
        };
        Ok(Box::new(ThreadWorker::spawn(name, host_now, enter, work)?))
    }
    fn events(&self) -> Result<Receiver<DeviceEvent>> {
        let (tx, rx) = channel();
        self.hub.subs.lock().unwrap().push(tx);
        self.call(|r| Ok(r.register()?))?;
        Ok(rx)
    }
}
