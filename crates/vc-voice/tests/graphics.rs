//! The graph for graphics processors: every operator runs there, the numbers are those of the processor, and when the
//! device is lost the voice goes on without it.
//!
//! Needs a model folder. The real one and the stand-in of `tools/ml/pc/stand_in.py` will both do: set `VC_MODELS`.
//! On Windows, `VC_SOFTWARE_GRAPHICS=1` takes Microsoft's software adapter (WARP) in place of a graphics card, which is
//! how this runs on test machines without one. Elsewhere the tests are ignored, because compiling takes a minute.

use std::sync::{Mutex, MutexGuard, OnceLock};
use vc_voice::{
    runtime::{Device, GraphSpec, Places, Runtime, nearness},
    rvc::{Networks, Plan, Rvc, spec::Role, tune},
};

/// The engine, one test at a time.
fn rvc() -> Option<(&'static Rvc, MutexGuard<'static, ()>)> {
    static RVC: OnceLock<Option<Rvc>> = OnceLock::new();
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let open = || {
        let places = Places::of_project().ok()?;
        if !places.models.join("rvc/weights.bin").exists() {
            println!("SKIPPED: no models in {}", places.models.display());
            return None;
        }
        #[cfg(windows)]
        card::use_it();
        Some(Rvc::open(Runtime::open(places, || {}).unwrap()).unwrap())
    };
    Some((RVC.get_or_init(open).as_ref()?, turn))
}

const SIZES: [&str; 4] = ["4_3", "4_6", "8_6", "12_6"];

/// A gliding tone with overtones and pauses.
fn talk(seconds: f32) -> Vec<f32> {
    let mut phase = 0f64;
    (0..(48_000.0 * seconds) as usize)
        .map(|i| {
            let t = i as f64 / 48_000.0;
            phase += (130.0 + 20.0 * (t * 6.0).sin()) / 48_000.0;
            let open = if (t * 2.0).fract() < 0.8 { 0.12 } else { 0.0 };
            (1..30).map(|h| (std::f64::consts::TAU * phase * f64::from(h)).sin() / f64::from(h)).sum::<f64>() as f32 * open
        })
        .collect()
}
fn level(x: &[f32]) -> f32 {
    10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).max(1e-20).log10()
}
fn plan(networks: Networks, size: &str) -> Plan {
    Plan { networks, size: size.into(), threads: 1, wait: 0 }
}

/// Nothing may be left to the processor without a word: the library does that with operators that the device does not know,
/// and then every block travels to the card and back several times.
#[test]
#[cfg(windows)]
fn every_operator_runs_on_the_device() {
    let Some((rvc, _turn)) = rvc() else { return };
    for size in SIZES {
        let (g, shape) = rvc.spec().graph(Role::Whole, size, Networks::Graphics, 1).unwrap();
        let log = std::env::temp_dir().join(format!("vc-graphics-{}-{size}", std::process::id()));
        *card::PROFILE.lock().unwrap() = Some(log.clone());
        let mut net = rvc.runtime().graph("rvc", &g, &shape).unwrap();
        *card::PROFILE.lock().unwrap() = None;
        net.run().unwrap();
        // The library writes its record when the network is closed.
        drop(net);
        let folder = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().map(|f| f.path());
        let file = folder.into_iter().find(|p| p.to_string_lossy().starts_with(&*log.to_string_lossy())).expect("a record of the run");
        let record: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let _ = std::fs::remove_file(file);
        let mut ran = std::collections::BTreeMap::new();
        for e in record.as_array().unwrap().iter().filter(|e| e["name"].as_str().is_some_and(|n| n.ends_with("_kernel_time"))) {
            *ran.entry((e["args"]["provider"].as_str().unwrap_or("?").to_owned(), e["args"]["op_name"].as_str().unwrap_or("?").to_owned())).or_insert(0) += 1;
        }
        println!("{size}: {ran:?}");
        assert!(!ran.is_empty() && ran.keys().all(|(provider, _)| provider == "DmlExecutionProvider"), "{size}");
    }
}

/// The graph alone: the same file, the same input, on the device and on the processor. Several runs, because what the
/// graph remembers stays in the device's memory.
#[test]
#[cfg_attr(not(windows), ignore = "compiles for a minute and needs a graphics processor")]
fn the_graph_gives_the_processors_numbers() {
    let Some((rvc, _turn)) = rvc() else { return };
    for size in SIZES {
        let (on_device, shape) = rvc.spec().graph(Role::Whole, size, Networks::Graphics, 1).unwrap();
        let on_processor = GraphSpec { device: Device::Cpu, ..on_device.clone() };
        let answers = [on_processor, on_device].map(|g| {
            let mut net = rvc.runtime().graph("rvc", &g, &shape).unwrap();
            let mut state = 1u32;
            let started = std::time::Instant::now();
            let sound: Vec<Vec<f32>> = (0..4)
                .map(|_| {
                    for i in [0, 2, 3, 4] {
                        net.input(i).iter_mut().for_each(|y| {
                            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                            *y = ((state >> 8) as f32 / (1 << 23) as f32 - 1.0) * if i == 4 { 0.1 } else { 0.5 };
                        });
                    }
                    net.input_i64(1).fill(90);
                    net.input(5)[0] = 100.0;
                    net.run().unwrap();
                    net.output(0).to_vec()
                })
                .collect();
            println!("{size} on {:?}: {:.0} ms per block", g.device, 250.0 * started.elapsed().as_secs_f32());
            sound
        });
        let near: Vec<f32> = answers[0].iter().zip(&answers[1]).map(|(a, b)| nearness(a, b)).collect();
        println!("{size}: {near:.0?} dB from the processor in four blocks at {:.0} dBFS", level(&answers[0][3]));
        assert!(near.iter().all(|n| *n > 25.0), "{size}: {near:?}");
    }
}

/// The whole engine, with its threads: speech through the graphics processor against speech through the processor alone.
#[test]
#[cfg_attr(not(windows), ignore = "compiles for a minute and needs a graphics processor")]
fn the_engine_makes_the_same_sound() {
    let Some((rvc, _turn)) = rvc() else { return };
    let speech = &talk(0.96);
    let (right, ms) = tune::convert_check(rvc, &tune::reference_plan("8_6"), speech).unwrap();
    println!("processor: {:.0} dBFS, {ms:.0} ms per block", level(&right));
    let others = if cfg!(windows) { vec![Networks::Eight, Networks::Graphics] } else { vec![Networks::Plain, Networks::Eight, Networks::Graphics] };
    for n in others {
        let (y, ms) = tune::convert_check(rvc, &plan(n, "8_6"), speech).unwrap();
        let near = nearness(&right, &y);
        println!("{n:?}: {near:.0} dB from it, {ms:.0} ms per block");
        assert!(near > 18.0, "{n:?}: {near}");
    }
}

/// The card goes away in the middle of a word: silence, the engine gives up, and the next one runs on the processor.
#[test]
#[cfg(windows)]
#[ignore = "takes the device away from all other tests, so it runs alone"]
fn a_lost_device_does_not_cost_the_voice() {
    use std::{panic::{AssertUnwindSafe, catch_unwind}, time::Duration};
    use vc_voice::{LiveEngine, NeuralStudio, Quality, Studio};

    let mut places = Places::of_project().unwrap();
    if !places.models.join("rvc/weights.bin").exists() {
        return println!("SKIPPED: no models in {}", places.models.display());
    }
    places.cache = std::env::temp_dir().join(format!("vc-lost-{}", std::process::id()));
    card::use_it();
    let cache = places.cache.clone();
    // What the start-up test leaves where the card is the best choice.
    let key = {
        let s = NeuralStudio::open(places.clone(), || {}).unwrap();
        format!("{}; models {}", s.rvc().runtime().computer(), s.rvc().spec().version())
    };
    let plan = |n: &str| format!(r#"{{"networks": "{n}", "size": "8_6", "threads": 1, "wait": 16}}"#);
    let (g, p) = (plan("graphics"), plan("plain"));
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("tuning.json"), format!(r#"{{"key": {key:?}, "tuning": {{"plans": [{g}, {g}, {g}], "loads": [0.5, 0.5, 0.5], "steady": true, "processor": {p}, "measured": [], "refused": []}}, "tries": 1, "trying": null, "banned": []}}"#)).unwrap();
    let studio = NeuralStudio::open(places, || {}).unwrap();
    assert_eq!(studio.plan(Quality::Best).networks, Networks::Graphics);

    let x = talk(1.6);
    // At a pace that this device keeps up with, however slow it is.
    let (_, ms) = tune::convert_check(studio.rvc(), &plan_of(&studio), &x[..48_000]).unwrap();
    println!("{ms:.0} ms per block on the device");
    let call = Duration::from_secs_f32(1.3 * ms / 8000.0);
    let speak = |e: &mut dyn LiveEngine, call: Duration| -> Result<Vec<f32>, ()> {
        let mut y = vec![0.0; x.len()];
        for (x, y) in x.chunks_exact(480).zip(y.chunks_exact_mut(480)) {
            std::thread::sleep(call);
            catch_unwind(AssertUnwindSafe(|| e.process(x, y))).map_err(drop)?;
        }
        Ok(y)
    };
    let mut e = studio.live(Quality::Best).unwrap();
    e.set_voice(&studio.voices()[30]).unwrap();
    let y = speak(&mut *e, call).expect("the device works");
    println!("on the device: {:.0} dBFS, {} blocks missed", level(&y[48_000..]), e.misses());
    assert!(level(&y[48_000..]) > -70.0);

    card::lose();
    // The words that were ready may still be heard. Then an error, and never the own voice.
    assert!(speak(&mut *e, call).is_err(), "the engine did not notice");
    let gone = std::time::Instant::now();
    drop(e);
    println!("closed after {:.1} s", gone.elapsed().as_secs_f32());
    assert!(studio.rvc().graphics_failed());
    let mut e = studio.live(Quality::Best).unwrap();
    println!("the next engine: {:?}, ready after {:.1} s", studio.plan(Quality::Best), gone.elapsed().as_secs_f32());
    assert_eq!(studio.plan(Quality::Best).networks, Networks::Plain);
    e.set_voice(&studio.voices()[30]).unwrap();
    let (_, ms) = tune::convert_check(studio.rvc(), &plan_of(&studio), &x[..48_000]).unwrap();
    let again = speak(&mut *e, Duration::from_secs_f32(1.3 * ms / 8000.0)).expect("the processor works");
    println!("on the processor: {:.0} dBFS, {} blocks missed", level(&again[48_000..]), e.misses());
    assert!(level(&again[48_000..]) > -70.0);
    drop(e);
    let _ = std::fs::remove_dir_all(cache);
}
#[cfg(windows)]
fn plan_of(s: &vc_voice::NeuralStudio) -> Plan {
    Plan { wait: 0, ..s.plan(vc_voice::Quality::Best) }
}

#[cfg(windows)]
mod card {
    //! DirectML as the app reaches it, or on Microsoft's software adapter, which the library's own search passes over.

    use ort::{AsPointer, session::builder::SessionBuilder};
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, path::PathBuf, sync::{Mutex, OnceLock}};
    use windows::{
        Win32::{
            Graphics::{
                Direct3D::D3D_FEATURE_LEVEL_11_0,
                Direct3D12::{D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_COMMAND_QUEUE_FLAG_DISABLE_GPU_TIMEOUT, D3D12CreateDevice, ID3D12CommandQueue, ID3D12Device, ID3D12Device5},
                Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4, IDXGIFactory6, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE},
            },
            System::LibraryLoader::{GetProcAddress, LoadLibraryW},
        },
        core::{GUID, HRESULT, HSTRING, IUnknown, Interface, s},
    };

    struct Card {
        device: ID3D12Device,
        queue: ID3D12CommandQueue,
        dml: IUnknown,
    }
    // SAFETY: devices and queues of Direct3D 12 and DirectML may be used from every thread.
    unsafe impl Send for Card {}
    unsafe impl Sync for Card {}

    /// `IDMLDevice`
    const DML: GUID = GUID::from_u128(0x6dbd6437_96fd_423f_a98c_ae5e7c2a573f);
    /// Where the next network writes what ran on which device.
    pub static PROFILE: Mutex<Option<PathBuf>> = Mutex::new(None);

    fn card() -> &'static Card {
        static CARD: OnceLock<Card> = OnceLock::new();
        CARD.get_or_init(|| {
            // SAFETY: calls as documented; the bindings check every pointer, and the library stays loaded.
            unsafe {
                let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
                let software = std::env::var_os("VC_SOFTWARE_GRAPHICS").is_some();
                let adapter: IDXGIAdapter1 = if software { factory.EnumWarpAdapter() } else { factory.cast::<IDXGIFactory6>().unwrap().EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }.unwrap();
                println!("adapter: {}", String::from_utf16_lossy(&adapter.GetDesc1().unwrap().Description).trim_end_matches('\0'));
                let mut device: Option<ID3D12Device> = None;
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
                let device = device.unwrap();
                let wanted = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, Flags: D3D12_COMMAND_QUEUE_FLAG_DISABLE_GPU_TIMEOUT, ..Default::default() };
                let queue = device.CreateCommandQueue(&wanted).unwrap();
                // The one that ships, and not the old one of the system.
                let ours = vc_voice::runtime::Places::of_project().unwrap().library.with_file_name("DirectML.dll");
                let library = LoadLibraryW(&HSTRING::from(ours.as_os_str())).expect("DirectML.dll beside onnxruntime.dll");
                type Create = unsafe extern "system" fn(*mut c_void, i32, *const GUID, *mut *mut c_void) -> HRESULT;
                let create = std::mem::transmute::<unsafe extern "system" fn() -> isize, Create>(GetProcAddress(library, s!("DMLCreateDevice")).expect("DMLCreateDevice"));
                let mut dml = std::ptr::null_mut();
                create(device.as_raw(), 0, &DML, &mut dml).ok().unwrap();
                Card { device, queue, dml: IUnknown::from_raw(dml) }
            }
        })
    }

    fn add(b: &mut SessionBuilder) -> ort::Result<()> {
        let api = ort::ep::directml::api().ok_or_else(|| ort::Error::new("this library has no DirectML"))?;
        let card = card();
        if let Some(path) = &*PROFILE.lock().unwrap() {
            let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: the library copies the text.
            unsafe { ort::Error::result_from_status((ort::api().EnableProfiling)(b.ptr_mut(), path.as_ptr())) }?;
        }
        // SAFETY: device and queue live as long as the program.
        unsafe { ort::Error::result_from_status((api.SessionOptionsAppendExecutionProvider_DML1)(b.ptr_mut(), card.dml.as_raw(), card.queue.as_raw())) }
    }

    pub fn use_it() {
        let _ = vc_voice::runtime::OTHER_GRAPHICS.set(add);
    }

    /// What a driver crash or a card that is pulled out does to everybody who uses the device.
    pub fn lose() {
        // SAFETY: plain calls.
        unsafe {
            card().device.cast::<ID3D12Device5>().unwrap().RemoveDevice();
            println!("the device is gone: {:?}", card().device.GetDeviceRemovedReason());
        }
    }
}
