//! The only place that opens ONNX sessions: which file, which device, how many threads, what is cached.
//!
//! ONNX Runtime is loaded from a library file at a path the app names, so that a missing or wrong library is
//! an ordinary error and nothing is fetched while building. Engines describe a network with a [`GraphSpec`]
//! and get a [`Graph`]: a session with its tensors, whose `run` does not allocate on the Rust side.

use crate::{Result, VoiceError};
use ort::{
    AsPointer,
    environment::Environment,
    ep,
    memory::Allocator,
    session::{Session, builder::{AutoDevicePolicy, SessionBuilder}},
    value::{DynTensor, TensorElementType},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::{CString, c_char},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::UNIX_EPOCH,
};

/// Where a network runs. Names what the hardware is, so that one data file serves both systems.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Device {
    #[default]
    Cpu,
    /// CoreML on macOS, DirectML on Windows.
    Gpu,
    /// CoreML on Apple computers, nothing elsewhere.
    NeuralEngine,
    /// Needs the cargo feature `webgpu` and a library built with it.
    WebGpu,
}

/// A file in the model folder and what it must contain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    pub file: String,
    pub bytes: u64,
    /// Lower-case hexadecimal.
    pub sha256: String,
}

/// A network: its file, the names of its ends in the order the engine uses them, and how to run it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphSpec {
    #[serde(flatten)]
    pub model: ModelFile,
    #[serde(default)]
    pub device: Device,
    pub threads: usize,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    /// Names of the dimensions that [`Shape::free`] fixes, in that order. Only compilers need them.
    pub free: Vec<String>,
}

/// The sizes one engine setting gives to a network.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub inputs: Vec<Vec<usize>>,
    pub outputs: Vec<Vec<usize>>,
    pub free: Vec<usize>,
}

/// Files and folders this module uses.
#[derive(Clone, Debug)]
pub struct Places {
    /// The ONNX Runtime library, version 1.24 or newer: `libonnxruntime.dylib`, `onnxruntime.dll`. Always a full
    /// path: Windows has an old library of the same name in its own folder. `DirectML.dll` belongs beside the program.
    pub library: PathBuf,
    /// Contains one folder per engine: `rvc`, ...
    pub models: PathBuf,
    /// Compiled models and remembered checksums. May be deleted at any time.
    pub cache: PathBuf,
}

impl Places {
    /// The project's own folders, for tests and examples. `VC_ONNXRUNTIME`, `VC_MODELS` and `VC_CACHE`
    /// override them.
    pub fn of_project() -> Result<Self> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let library = var("VC_ONNXRUNTIME").or_else(|| python_library(&root)).ok_or_else(|| VoiceError::Model("no ONNX Runtime library in tools/ml/.venv; set VC_ONNXRUNTIME to one".into()))?;
        Ok(Self { library, models: var("VC_MODELS").unwrap_or_else(|| root.join("models/onnx")), cache: var("VC_CACHE").unwrap_or_else(|| root.join("target/vc-cache")) })
    }
}

/// The library inside the Python package that the tools use.
fn python_library(root: &Path) -> Option<PathBuf> {
    let venv = root.join("tools/ml/.venv");
    let entries = |p: &Path| fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let packages = entries(&venv.join("lib")).into_iter().map(|p| p.join("site-packages")).chain([venv.join("Lib/site-packages")]);
    packages.flat_map(|p| entries(&p.join("onnxruntime/capi"))).find(|p| {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        name == "onnxruntime.dll" || name.starts_with("libonnxruntime.")
    })
}

/// What was true of a file when its checksum was last found right.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    sha256: String,
    bytes: u64,
    modified: u128,
}

pub struct Runtime {
    environment: Environment,
    places: Places,
    verified: Mutex<BTreeMap<PathBuf, Stamp>>,
    /// Open sessions on the processor, by checksum and threads. Engines share them: ONNX Runtime allows calls
    /// from several threads there, and a second engine then costs little memory and no loading.
    shared: Mutex<BTreeMap<(String, usize), Weak<Session>>>,
    /// Runs first on every thread that computes. The app raises the thread's priority here.
    pub on_thread: fn(),
}

fn model<E: std::fmt::Display>(what: impl std::fmt::Display) -> impl FnOnce(E) -> VoiceError {
    move |e| VoiceError::Model(format!("{what}: {e}"))
}

impl Runtime {
    /// Loads the library. ONNX Runtime exists once per process: the first library stays.
    pub fn open(places: Places, on_thread: fn()) -> Result<Arc<Self>> {
        static ENVIRONMENT: OnceLock<std::result::Result<Environment, String>> = OnceLock::new();
        let environment = ENVIRONMENT
            .get_or_init(|| {
                let library = std::path::absolute(&places.library).map_err(|e| e.to_string())?;
                if !library.is_file() {
                    return Err(format!("there is no file {}", library.display()));
                }
                // Nothing goes to the network (docs/architecture.md, rule 6). Microsoft's builds report every start
                // and every model to mobile.events.data.microsoft.com, the first time before `with_telemetry` can
                // stop it. Only this variable, set before the library loads, keeps that code from starting.
                // SAFETY: macOS and Windows lock the environment, and Rust's own readers take part in that.
                unsafe { std::env::set_var("ORT_DISABLE_TELEMETRY", "1") };
                ort::init_from(library).map_err(|e| e.to_string())?.with_name("voice").with_telemetry(false).build().map_err(|e| e.to_string())
            })
            .clone()
            .map_err(|e| VoiceError::Model(format!("ONNX Runtime does not load: {e}")))?;
        let verified = fs::read(places.cache.join("verified.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Ok(Arc::new(Self { environment, places, verified: Mutex::new(verified), shared: Mutex::default(), on_thread }))
    }

    pub fn models(&self) -> &Path {
        &self.places.models
    }

    /// The full path of a file whose size and checksum are right. The checksum is computed once per file and
    /// then remembered by size and time of change, because hashing a gigabyte takes seconds.
    pub fn verified(&self, folder: &str, f: &ModelFile) -> Result<PathBuf> {
        let path = self.places.models.join(folder).join(&f.file);
        let info = fs::metadata(&path).map_err(model(path.display()))?;
        if info.len() != f.bytes {
            return Err(VoiceError::Model(format!("{} has {} bytes instead of {}", path.display(), info.len(), f.bytes)));
        }
        let modified = info.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |t| t.as_nanos());
        let stamp = Stamp { sha256: f.sha256.clone(), bytes: f.bytes, modified };
        let mut verified = self.verified.lock().unwrap_or_else(|e| e.into_inner());
        if verified.get(&path) != Some(&stamp) {
            let found = sha256(&path).map_err(model(path.display()))?;
            if found != f.sha256 {
                return Err(VoiceError::Model(format!("{} is damaged: its checksum is {found}", path.display())));
            }
            verified.insert(path.clone(), stamp);
            // Only saves time at the next start, so a failure does not matter.
            let _ = fs::create_dir_all(&self.places.cache).and_then(|()| fs::write(self.places.cache.join("verified.json"), serde_json::to_vec_pretty(&*verified)?));
        }
        Ok(path)
    }

    /// Where a system compiler keeps its result for exactly this network, size and device.
    fn compiled(&self, g: &GraphSpec, s: &Shape) -> PathBuf {
        let sizes: String = s.free.iter().map(|n| format!("-{n}")).collect();
        self.places.cache.join("compiled").join(format!("{}-{:?}{sizes}", &g.model.sha256[..16.min(g.model.sha256.len())], g.device))
    }

    /// False if opening this graph would start with a compilation, which takes up to minutes.
    pub fn is_compiled(&self, g: &GraphSpec, s: &Shape) -> bool {
        g.device == Device::Cpu || !cfg!(target_os = "macos") || fs::read_to_string(self.compiled(g, s).join("ready")).is_ok_and(|by| by == program_and_system())
    }

    /// Opens a network with fixed sizes. Its device is the one asked for, or an error: never a silent replacement.
    pub fn graph(&self, folder: &str, g: &GraphSpec, s: &Shape) -> Result<Graph> {
        let path = self.verified(folder, &g.model)?;
        let name = &g.model.file;
        let session = match g.device {
            Device::Cpu => {
                let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                let slot = shared.entry((g.model.sha256.clone(), g.threads)).or_default();
                match slot.upgrade() {
                    Some(open) => open,
                    None => {
                        let new = Arc::new(self.session(&path, g, s).map_err(model(name))?);
                        *slot = Arc::downgrade(&new);
                        new
                    }
                }
            }
            _ => Arc::new(self.session(&path, g, s).map_err(model(name))?),
        };
        let graph = Graph::new(session, g, s).map_err(|e| VoiceError::Model(format!("{name}: {e}")))?;
        if g.device != Device::Cpu {
            let _ = fs::write(self.compiled(g, s).join("ready"), program_and_system());
        }
        Ok(graph)
    }

    // The builder travels inside its errors; this runs once per network.
    #[allow(clippy::result_large_err)]
    fn session(&self, path: &Path, g: &GraphSpec, s: &Shape) -> std::result::Result<Session, String> {
        let text = |e: ort::Error<SessionBuilder>| e.to_string();
        let mut b = Session::builder(&self.environment)
            .map_err(|e| e.to_string())?
            // Without this line the crate picks a device by itself, on macOS always CoreML.
            .with_auto_device(AutoDevicePolicy::PreferCPU)
            .and_then(|b| b.with_intra_threads(g.threads))
            .and_then(|b| b.with_inter_threads(1))
            // Waiting threads must sleep: the matrix unit is shared, and games need the cores.
            .and_then(|b| b.with_intra_op_spinning(false))
            .map_err(text)?;
        if g.device != Device::Cpu {
            for (name, n) in g.free.iter().zip(&s.free) {
                b = b.with_dimension_override(name, *n as i64).map_err(text)?;
            }
            let cache = self.compiled(g, s);
            if !cache.join("ready").exists() {
                // Whatever is there comes from a compilation that did not finish.
                let _ = fs::remove_dir_all(&cache);
            }
            fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
            let provider = provider(g.device, &cache).ok_or_else(|| format!("{:?} is not available on this system", g.device))?;
            // DirectML allows neither memory patterns nor parallel execution.
            b = b.with_memory_pattern(!cfg!(windows)).and_then(|b| b.with_parallel_execution(false)).map_err(text)?;
            b = b.with_execution_providers([provider.error_on_failure()]).map_err(text)?;
        }
        b.commit_from_file(path).map_err(|e| e.to_string())
    }
}

/// macOS keeps the last step of a compilation in a cache of its own, one per program name and system version.
/// When either changes, opening a compiled network takes as long as the first time.
fn program_and_system() -> String {
    let program = std::env::current_exe().ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
    let system = fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").unwrap_or_default();
    format!("{program}\n{system}")
}

#[cfg(target_os = "macos")]
fn provider(d: Device, cache: &Path) -> Option<ep::ExecutionProviderDispatch> {
    use ep::coreml::{ComputeUnits, CoreML, ModelFormat};
    let units = match d {
        Device::Gpu => ComputeUnits::CPUAndGPU,
        Device::NeuralEngine => ComputeUnits::CPUAndNeuralEngine,
        _ => return web_gpu(d),
    };
    Some(CoreML::default().with_model_format(ModelFormat::MLProgram).with_compute_units(units).with_static_input_shapes(true).with_model_cache_dir(cache.display()).build())
}

#[cfg(windows)]
fn provider(d: Device, _: &Path) -> Option<ep::ExecutionProviderDispatch> {
    use ep::directml::{DirectML, PerformancePreference};
    match d {
        Device::Gpu => Some(DirectML::default().with_performance_preference(PerformancePreference::HighPerformance).build()),
        _ => web_gpu(d),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn provider(d: Device, _: &Path) -> Option<ep::ExecutionProviderDispatch> {
    web_gpu(d)
}

fn web_gpu(d: Device) -> Option<ep::ExecutionProviderDispatch> {
    #[cfg(feature = "webgpu")]
    if d == Device::WebGpu {
        return Some(ep::WebGPU::default().build());
    }
    let _ = d;
    None
}

fn sha256(path: &Path) -> io::Result<String> {
    let (mut file, mut hash) = (fs::File::open(path)?, Sha256::new());
    let mut part = vec![0; 1 << 20];
    loop {
        match io::Read::read(&mut file, &mut part)? {
            0 => return Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => hash.update(&part[..n]),
        }
    }
}

/// A network ready to run: write the inputs, `run`, read the outputs. All tensors live in main memory and keep
/// their contents between runs.
pub struct Graph {
    session: Arc<Session>,
    names: [Vec<CString>; 2],
    inputs: Vec<DynTensor>,
    outputs: Vec<DynTensor>,
    /// The same names and tensors as ONNX Runtime wants them.
    raw_names: [Vec<*const c_char>; 2],
    raw_inputs: Vec<*const ort::sys::OrtValue>,
    raw_outputs: Vec<*mut ort::sys::OrtValue>,
}

// SAFETY: the raw pointers lead to heap memory that this struct owns and never replaces, and `run` needs `&mut`.
// Only sessions on the processor are shared, where ONNX Runtime allows calls at the same time.
unsafe impl Send for Graph {}

impl Graph {
    fn new(session: Arc<Session>, g: &GraphSpec, s: &Shape) -> std::result::Result<Self, String> {
        let tensors = |kind: &str, ends: &[ort::value::Outlet], names: &[String], shapes: &[Vec<usize>]| {
            if names.len() != shapes.len() {
                return Err(format!("{} {kind}s are named, the engine uses {}", names.len(), shapes.len()));
            }
            names.iter().zip(shapes).map(|(name, shape)| tensor(kind, ends, name, shape)).collect::<std::result::Result<Vec<_>, _>>()
        };
        let mut inputs = tensors("input", session.inputs(), &g.inputs, &s.inputs)?;
        let mut outputs = tensors("output", session.outputs(), &g.outputs, &s.outputs)?;
        let c = |v: &[String]| v.iter().map(|n| CString::new(n.as_str()).map_err(|e| e.to_string())).collect::<std::result::Result<Vec<_>, _>>();
        let names = [c(&g.inputs)?, c(&g.outputs)?];
        Ok(Self {
            raw_names: names.each_ref().map(|v| v.iter().map(|n| n.as_ptr()).collect()),
            raw_inputs: inputs.iter_mut().map(|t| t.ptr()).collect(),
            raw_outputs: outputs.iter_mut().map(|t| t.ptr_mut()).collect(),
            session, names, inputs, outputs,
        })
    }

    /// The numbers of an input, by its place in [`GraphSpec::inputs`].
    ///
    /// Panics if the engine asks for a place that does not exist or holds whole numbers: a mistake in the engine.
    pub fn input(&mut self, i: usize) -> &mut [f32] {
        self.inputs[i].try_extract_tensor_mut().expect("an f32 input").1
    }
    pub fn input_i64(&mut self, i: usize) -> &mut [i64] {
        self.inputs[i].try_extract_tensor_mut().expect("an i64 input").1
    }
    pub fn output(&self, i: usize) -> &[f32] {
        self.outputs[i].try_extract_tensor().expect("an f32 output").1
    }
    /// Copies an output over an input: what a network remembers from one run to the next.
    pub fn feed_back(&mut self, output: usize, input: usize) {
        let from = self.outputs[output].try_extract_tensor::<f32>().expect("an f32 output").1;
        self.inputs[input].try_extract_tensor_mut::<f32>().expect("an f32 input").1.copy_from_slice(from);
    }

    pub fn run(&mut self) -> Result<()> {
        debug_assert_eq!(self.names[0].len(), self.raw_inputs.len());
        // The safe `Session::run` allocates names and results at every call.
        // SAFETY: the pointers are valid for as long as `self`, the lengths match them, `&mut self` keeps everyone
        // else away from the tensors, and ONNX Runtime writes into the given outputs because none of them is null.
        let status = unsafe {
            (ort::api().Run)(
                self.session.ptr().cast_mut(), std::ptr::null(), self.raw_names[0].as_ptr(), self.raw_inputs.as_ptr(), self.raw_inputs.len(), self.raw_names[1].as_ptr(),
                self.raw_outputs.len(), self.raw_outputs.as_mut_ptr(),
            )
        };
        // SAFETY: `status` comes from the call above and is used once.
        unsafe { ort::Error::result_from_status(status) }.map_err(|e| VoiceError::Internal(e.to_string()))
    }
}

/// A tensor of zeros for the end called `name`, after checking that the network accepts its size.
fn tensor(kind: &str, ends: &[ort::value::Outlet], name: &str, shape: &[usize]) -> std::result::Result<DynTensor, String> {
    let end = ends.iter().find(|e| e.name() == name).ok_or_else(|| format!("there is no {kind} `{name}`"))?;
    let (ty, wanted) = (end.dtype().tensor_type(), end.dtype().tensor_shape());
    let (Some(ty @ (TensorElementType::Float32 | TensorElementType::Int64)), Some(wanted)) = (ty, wanted) else {
        return Err(format!("{kind} `{name}` has a type the engine does not know"));
    };
    let fits = wanted.len() == shape.len() && wanted.iter().zip(shape).all(|(w, n)| *w < 0 || *w == *n as i64);
    if !fits {
        return Err(format!("{kind} `{name}` has the size {wanted:?}, the engine uses {shape:?}"));
    }
    let shape: Vec<i64> = shape.iter().map(|n| *n as i64).collect();
    DynTensor::new(&Allocator::default(), ty, shape).map_err(|e| e.to_string())
}
