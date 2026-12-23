//! The graph for graphics processors: every operator runs there, the numbers are those of the processor, and when the
//! device is lost the voice goes on without it.
//!
//! Needs a model folder. The real one and the stand-in of `tools/ml/pc/stand_in.py` will both do: set `VC_MODELS`.
//! On Windows, `VC_SOFTWARE_GRAPHICS=1` takes Microsoft's software adapter (WARP) in place of a graphics card, which is
//! how this runs on test machines without one. Elsewhere the tests are ignored, because compiling takes a minute.

use std::sync::{Mutex, MutexGuard, OnceLock};
use vc_voice::{
    LiveEngine,
    runtime::{Device, GraphSpec, Places, Runtime, Shape, nearness},
    rvc::{Networks, Options, Plan, Rvc, spec::Role, tune},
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
        if !card::use_it() {
            println!("SKIPPED: no graphics card");
            return None;
        }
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
fn plan(networks: Networks) -> Plan {
    Plan { networks, size: "8_6".into(), threads: 1, wait: 0 }
}

/// The graph alone: the same file and the same input, on the device and on the processor. Two runs, because what the
/// graph remembers stays in the device's memory.
///
/// And nothing may be left to the processor without a word: the library does that with operators that the device does not
/// know, and then every block travels to the card and back several times.
#[test]
#[cfg_attr(not(windows), ignore = "compiles for a minute and needs a graphics processor")]
fn the_graph_gives_the_processors_numbers() {
    let Some((rvc, _turn)) = rvc() else { return };
    for size in SIZES {
        let (on_device, shape) = rvc.spec().graph(Role::Whole, size, Networks::Graphics, 1).unwrap();
        let on_processor = GraphSpec { device: Device::Cpu, ..on_device.clone() };
        let answers = [on_processor, on_device].map(|g| {
            #[cfg(windows)]
            let record = (g.device == Device::Gpu).then(card::record);
            let mut net = rvc.runtime().graph("rvc", &g, &shape).unwrap();
            let mut state = 1u32;
            let started = std::time::Instant::now();
            let sound: Vec<Vec<f32>> = (0..2)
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
            println!("{size} on {:?}: {:.0} ms per block", g.device, 500.0 * started.elapsed().as_secs_f32());
            #[cfg(windows)]
            if let Some(record) = record {
                // The library finishes it when the network is closed.
                drop(net);
                let (device, others) = record.read();
                println!("{size}: {device} pieces ran on the device, elsewhere {others:?}");
                // One piece in each of the two runs.
                assert!(device == 2 && others.is_empty(), "{size}: {device}, {others:?}");
            }
            sound
        });
        let near: Vec<f32> = answers[0].iter().zip(&answers[1]).map(|(a, b)| nearness(a, b)).collect();
        println!("{size}: {near:.0?} dB from the processor in two blocks at {:.0} dBFS", level(&answers[0][1]));
        assert!(near.iter().all(|n| *n > 25.0), "{size}: {near:?}");
    }
}

/// What a network makes of noise.
fn answer(rvc: &Rvc, folder: &str, g: &GraphSpec, shape: &Shape) -> vc_voice::Result<Vec<f32>> {
    let mut net = rvc.runtime().graph(folder, g, shape)?;
    let mut state = 1u32;
    for (i, size) in shape.inputs.iter().enumerate() {
        // The two times of a step of the flow lie between 0 and 1.
        let one = size.iter().product::<usize>() == 1;
        net.input(i).iter_mut().for_each(|y| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *y = if one { 0.5 } else { (state >> 8) as f32 / (1 << 23) as f32 - 1.0 };
        });
    }
    let started = std::time::Instant::now();
    net.run()?;
    println!("{} on {:?}: {:.0} ms", g.model.file, g.device, 1e3 * started.elapsed().as_secs_f32());
    Ok(net.output(0).to_vec())
}

/// The two networks of the file engine that may run on the device. The app compares them itself, once, before it uses them, and
/// leaves to the processor what the device refuses. So an error is an answer from a real card, and only a wrong sound is a fault.
/// Microsoft's software adapter must take both.
#[test]
#[cfg_attr(not(windows), ignore = "compiles for a minute and needs a graphics processor")]
fn the_file_engines_networks_give_the_processors_numbers() {
    use vc_voice::chatterbox::{FOLDER, Role, Spec, spec::shape};
    let Some((rvc, _turn)) = rvc() else { return };
    let folder = rvc.runtime().models().join(FOLDER);
    let spec = Spec::of_folder(&folder).unwrap();
    for role in [Role::Vocoder, Role::Flow] {
        let (g, shape) = (spec.graph(role).clone(), shape(role));
        assert_eq!(g.device, Device::Gpu, "{role:?}");
        if !folder.join(&g.model.file).exists() {
            println!("SKIPPED: no {}", g.model.file);
            continue;
        }
        let run = |device: Device| {
            #[cfg(windows)]
            let record = (device == Device::Gpu).then(card::record);
            let y = answer(rvc, FOLDER, &GraphSpec { device, ..g.clone() }, &shape);
            #[cfg(windows)]
            if let (Some(record), Ok(_)) = (record, &y) {
                let (device, others) = record.read();
                println!("{role:?}: {device} pieces ran on the device, elsewhere {others:?}");
                assert!(device == 1 && others.is_empty(), "{role:?}: {device}, {others:?}");
            }
            y
        };
        let right = run(Device::Cpu).unwrap();
        match run(Device::Gpu) {
            Ok(y) => {
                let near = nearness(&right, &y);
                println!("{role:?}: {near:.0} dB from the processor at {:.0} dB", level(&right));
                assert!(near > 25.0, "{role:?}: {near}");
            }
            Err(e) => {
                println!("{role:?}: the device refuses it, so the processor does it. {e}");
                assert!(std::env::var_os("VC_SOFTWARE_GRAPHICS").is_none(), "{role:?}: {e}");
            }
        }
    }
}

/// For `tools/ml/pc/cuts.py`, which looks for the part of a network that a device refuses: opens every network of the list
/// `VC_CUTS`, and compares those that are to run with the processor.
#[test]
#[ignore = "a tool, and proves nothing"]
fn which_parts_the_device_accepts() {
    type Cut = (GraphSpec, Vec<Vec<usize>>, Vec<Vec<usize>>, bool);
    let Some(list) = std::env::var_os("VC_CUTS").map(std::path::PathBuf::from) else { return println!("SKIPPED: no list in VC_CUTS") };
    let Some((rvc, _turn)) = rvc() else { return };
    let cuts: Vec<Cut> = serde_json::from_slice(&std::fs::read(&list).unwrap()).unwrap();
    // They lie beside it.
    let folder = list.parent().unwrap().to_str().unwrap();
    for (g, inputs, outputs, run) in cuts {
        let shape = Shape { inputs, outputs, free: vec![] };
        let said = if run { answer(rvc, folder, &g, &shape).map(Some) } else { rvc.runtime().graph(folder, &g, &shape).map(|_| None) };
        let about = match said {
            Ok(None) => "ok".into(),
            Ok(Some(y)) => format!("ok, {:.0} dB", nearness(&answer(rvc, folder, &GraphSpec { device: Device::Cpu, ..g.clone() }, &shape).unwrap(), &y)),
            Err(e) => format!("refused: {}", e.to_string().replace(['\r', '\n'], " ")),
        };
        println!("CUT {} {about}", g.model.file);
    }
}

/// Speech through an engine that waits for its results, and milliseconds per block.
fn convert(rvc: &Rvc, p: &Plan, x: &[f32]) -> (Vec<f32>, f32) {
    let mut e = rvc.live_with(p, Options { patient: true, ..Options::default() }).unwrap();
    let (mut y, started) = (vec![0.0; x.len()], std::time::Instant::now());
    x.as_chunks::<480>().0.iter().zip(y.as_chunks_mut::<480>().0).for_each(|(x, y)| e.process(x, y));
    (y, 1e3 * started.elapsed().as_secs_f32() / (x.len() / 3840) as f32)
}

/// The whole engine, with its threads: speech through the graphics processor against speech through the processor alone.
#[test]
#[cfg_attr(not(windows), ignore = "compiles for a minute and needs a graphics processor")]
fn the_engine_makes_the_same_sound() {
    let Some((rvc, _turn)) = rvc() else { return };
    // Eight blocks: the software adapter needs seconds for each.
    let speech = &talk(0.64);
    let (right, ms) = convert(rvc, &plan(tune::reference_plan("8_6").networks), speech);
    println!("processor: {:.0} dBFS, {ms:.0} ms per block", level(&right));
    for n in [Networks::Plain, Networks::Eight, Networks::Graphics] {
        let (y, ms) = convert(rvc, &plan(n), speech);
        let near = nearness(&right, &y);
        println!("{n:?}: {near:.0} dB from it, {ms:.0} ms per block");
        assert!(near > 18.0, "{n:?}: {near}");
    }
}

/// Milliseconds per block of every size at the pace of a microphone, for a real card: `tools/graphics-test.exe` in the folder for a
/// PC. The start-up test looks at the card only if the processor has too much to do.
#[test]
#[ignore = "measures, and proves nothing"]
fn how_long_a_block_takes() {
    let Some((rvc, _turn)) = rvc() else { return };
    let x = talk(5.0);
    for size in SIZES {
        let s = rvc.spec().size(size).unwrap();
        let mut e = rvc.live_with(&Plan { size: size.into(), wait: 2 * s.block, ..plan(Networks::Graphics) }, Options::default()).unwrap();
        e.warm_up().unwrap();
        let (mut ms, mut y, start) = (Vec::new(), [0.0; 480], std::time::Instant::now());
        for (i, x) in x.as_chunks::<480>().0.iter().enumerate() {
            std::thread::sleep((start + std::time::Duration::from_millis(10 * i as u64)).saturating_duration_since(std::time::Instant::now()));
            e.process(x, &mut y);
            // The first results are those of the warm-up.
            if i >= 4 * s.block && (i + 1) % s.block == 0 && e.times().work() > 0.0 {
                ms.push((1e3 * e.times().decoder, 1e3 * e.times().work()));
            }
        }
        ms.sort_by(|a, b| a.1.total_cmp(&b.1));
        let at = |part: f32| ms.get(((ms.len() as f32 - 1.0) * part) as usize).copied().unwrap_or_default();
        println!("card, {size}: half of the blocks under {:.1} ms, 19 of 20 under {:.1} ms, of {} ms; of the middle one {:.1} ms on the card; {} missed", at(0.5).1, at(0.95).1, 10 * s.block, at(0.5).0, e.misses());
    }
}

/// The card goes away in the middle of a word: silence, the engine gives up, and the next one runs on the processor.
#[test]
#[cfg(windows)]
#[ignore = "takes the device away from all other tests, so it runs alone"]
fn a_lost_device_does_not_cost_the_voice() {
    use std::{panic::{AssertUnwindSafe, catch_unwind}, time::Duration};
    use vc_voice::{NeuralStudio, Quality, Studio};

    let mut places = Places::of_project().unwrap();
    if !places.models.join("rvc/weights.bin").exists() {
        return println!("SKIPPED: no models in {}", places.models.display());
    }
    places.cache = std::env::temp_dir().join(format!("vc-lost-{}", std::process::id()));
    if !card::use_it() {
        return println!("SKIPPED: no graphics card");
    }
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

    // Eight blocks. The first sound comes after three.
    let x = talk(0.64);
    // At a pace that this device keeps up with, however slow it is.
    let (_, ms) = convert(studio.rvc(), &plan_now(&studio), &x[..7680]);
    println!("{ms:.0} ms per block on the device");
    let call = Duration::from_secs_f32(1.3 * ms / 8000.0);
    let speak = |e: &mut dyn LiveEngine, call: Duration| -> Result<Vec<f32>, ()> {
        let mut y = vec![0.0; x.len()];
        for (x, y) in x.as_chunks::<480>().0.iter().zip(y.as_chunks_mut::<480>().0) {
            std::thread::sleep(call);
            catch_unwind(AssertUnwindSafe(|| e.process(x, y))).map_err(drop)?;
        }
        Ok(y)
    };
    let mut e = studio.live(Quality::Best).unwrap();
    e.set_voice(&studio.voices()[30]).unwrap();
    let y = speak(&mut *e, call).expect("the device works");
    println!("on the device: {:.0} dBFS, {} blocks missed", level(&y[15_360..]), e.misses());
    assert!(level(&y[15_360..]) > -70.0);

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
    let (_, ms) = convert(studio.rvc(), &plan_now(&studio), &x);
    let again = speak(&mut *e, Duration::from_secs_f32(1.3 * ms / 8000.0)).expect("the processor works");
    println!("on the processor: {:.0} dBFS, {} blocks missed", level(&again[15_360..]), e.misses());
    assert!(level(&again[15_360..]) > -70.0);
    drop(e);
    let _ = std::fs::remove_dir_all(cache);
}
#[cfg(windows)]
fn plan_now(s: &vc_voice::NeuralStudio) -> Plan {
    Plan { wait: 0, ..s.plan(vc_voice::Quality::Best) }
}

#[cfg(windows)]
mod card {
    //! DirectML as the app reaches it, or on Microsoft's software adapter, which the library's own search passes over.

    use ort::{AsPointer, session::builder::SessionBuilder};
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, path::PathBuf, sync::{Mutex, OnceLock, atomic::{AtomicUsize, Ordering::Relaxed}}};
    use windows::{
        Win32::{
            Graphics::{
                Direct3D::D3D_FEATURE_LEVEL_11_0,
                Direct3D12::{D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_COMMAND_QUEUE_FLAG_DISABLE_GPU_TIMEOUT, D3D12CreateDevice, ID3D12CommandQueue, ID3D12Device, ID3D12Device5},
                Dxgi::{CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIFactory6},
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
    static RECORD: Mutex<Option<PathBuf>> = Mutex::new(None);

    pub struct Record(PathBuf);

    /// The next network that is opened writes down what runs where.
    pub fn record() -> Record {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let start = std::env::temp_dir().join(format!("vc-graphics-{}-{}", std::process::id(), COUNT.fetch_add(1, Relaxed)));
        *RECORD.lock().unwrap() = Some(start.clone());
        Record(start)
    }

    impl Record {
        /// How many pieces of the network ran on the device, and the names of all others.
        pub fn read(self) -> (usize, Vec<String>) {
            let start = self.0.to_string_lossy().into_owned();
            let path = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().map(|f| f.path()).find(|p| p.to_string_lossy().starts_with(&start)).expect("a record of the run");
            let all: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let _ = std::fs::remove_file(path);
            let ran = all.as_array().unwrap().iter().filter(|e| e["name"].as_str().is_some_and(|n| n.ends_with("_kernel_time")));
            let (device, others): (Vec<_>, Vec<_>) = ran.map(|e| &e["args"]).partition(|a| a["provider"] == "DmlExecutionProvider");
            (device.len(), others.iter().map(|a| a["op_name"].to_string()).collect())
        }
    }

    /// The fastest card, or the software adapter if that is wanted.
    fn adapter() -> windows::core::Result<IDXGIAdapter1> {
        // SAFETY: plain calls.
        unsafe {
            let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            if std::env::var_os("VC_SOFTWARE_GRAPHICS").is_some() { factory.EnumWarpAdapter() } else { factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }
        }
    }

    fn card() -> &'static Card {
        static CARD: OnceLock<Card> = OnceLock::new();
        CARD.get_or_init(|| {
            // SAFETY: calls as documented; the bindings check every pointer, and the library stays loaded.
            unsafe {
                let adapter = adapter().unwrap();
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
        if let Some(path) = RECORD.lock().unwrap().take() {
            let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: the library copies the text.
            unsafe { ort::Error::result_from_status((ort::api().EnableProfiling)(b.ptr_mut(), path.as_ptr())) }?;
        }
        // SAFETY: device and queue live as long as the program.
        unsafe { ort::Error::result_from_status((api.SessionOptionsAppendExecutionProvider_DML1)(b.ptr_mut(), card.dml.as_raw(), card.queue.as_raw())) }
    }

    /// False if there is only the software adapter and nobody asked for it.
    pub fn use_it() -> bool {
        let _ = vc_voice::runtime::OTHER_GRAPHICS.set(add);
        // SAFETY: plain call.
        let about = adapter().and_then(|a| unsafe { a.GetDesc1() });
        // Without a driver for its display, a computer shows the software adapter like a card, and only its number tells.
        let software = about.is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || (d.VendorId, d.DeviceId) == (0x1414, 0x8c));
        !software || std::env::var_os("VC_SOFTWARE_GRAPHICS").is_some()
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
