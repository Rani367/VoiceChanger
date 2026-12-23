//! Windows. The same functions as in macos.rs. Everything that could be separated from Windows' own calls is in
//! cable.rs and setup.rs, with tests on every system. The tests here run on GitHub's Windows machines
//! (`.github/workflows/windows-app.yml`); docs/platform.md says what nobody has tried yet.

use super::{
    FOLDER, Folders, ID, Look, NAME, Outlet, Page, Window, cable, logs,
    setup::{Step, Stop, System},
};
use std::{
    cell::Cell,
    fs::{self, File, OpenOptions},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime},
};
use vc_audio::{Backend, Direction};
use vc_core::{Fact, Permission};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM},
        Media::Audio::{AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator},
        Security::{Cryptography::*, WinTrust::*},
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
            Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter},
            LibraryLoader::GetModuleHandleW,
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
            SystemInformation::GetSystemDirectoryW,
            Threading::*,
        },
        UI::{
            Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SetCurrentProcessExplicitAppUserModelID, ShellExecuteExW},
            WindowsAndMessaging::{
                AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics, MSG, RegisterClassW, SM_CXSMICON, SPI_GETCLIENTAREAANIMATION,
                SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WM_CLOSE, WM_ENDSESSION, WNDCLASSW,
            },
        },
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR, w},
};
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// `C:\Windows\System32`, asked from the system and not from a variable that anyone can set.
fn system_folder() -> PathBuf {
    let mut buffer = [0; 260];
    // SAFETY: the call writes into the buffer it is given.
    let n = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if n == 0 || n > buffer.len() { r"C:\Windows\System32".into() } else { String::from_utf16_lossy(&buffer[..n]).into() }
}

// ---- start ---------------------------------------------------------------------------------------

static LOGS: OnceLock<PathBuf> = OnceLock::new();

pub fn prepare(out: &Arc<Outlet>, folders: &Folders) {
    let _ = LOGS.set(folders.logs.clone());
    open_door(out);
    // SAFETY: plain calls; the filter is a function that lives as long as the program.
    unsafe {
        // One icon in the taskbar, the same as that of the shortcut.
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(ID));
        SetUnhandledExceptionFilter(Some(crashed));
    }
}

/// Where [`door`] passes on what it hears.
static DOOR: OnceLock<Arc<Outlet>> = OnceLock::new();

/// A window that nobody sees, on a thread of its own. Windows tells only windows that the computer shuts down, and the
/// window of the interface does not listen for that. Our installer finds it by its class, [`ID`], and closes it before it
/// replaces or removes the program. Either way the app fades its sound out, saves and ends.
fn open_door(out: &Arc<Outlet>) {
    let _ = DOOR.set(out.clone());
    let run = || {
        let class = HSTRING::from(ID);
        // SAFETY: calls as documented. The class and its name live as long as the program, and so does the window.
        unsafe {
            let here = GetModuleHandleW(None).unwrap_or_default().into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(door), hInstance: here, lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() });
            if let Err(e) = CreateWindowExW(Default::default(), &class, &class, Default::default(), 0, 0, 0, 0, None, None, Some(here), None) {
                return log::warn!("the app will not notice when the computer shuts down: {e}");
            }
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                DispatchMessageW(&m);
            }
        }
    };
    let _ = std::thread::Builder::new().name("door".into()).spawn(run);
}

unsafe extern "system" fn door(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let quit = || {
        if let Some(out) = DOOR.get() {
            log::info!("asked to end, by the installer or because the computer shuts down");
            out.window(Window::Quit)
        }
    };
    match message {
        WM_CLOSE => quit(),
        // As soon as this returns, Windows may end the program. It ends by itself, and this thread with it.
        WM_ENDSESSION if w.0 != 0 => {
            quit();
            std::thread::sleep(GOODBYE);
        }
        // SAFETY: what Windows gave is given back.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    LRESULT(0)
}
/// Time for the last words when the computer shuts down. Windows loses patience after five seconds.
const GOODBYE: Duration = Duration::from_secs(4);

/// Runs in the dying program: write where it happened, then let Windows go on as usual. No memory
/// dump, because that would contain sound.
unsafe extern "system" fn crashed(info: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: Windows passes valid pointers or none.
    let record = unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) };
    if let (Some(r), Some(folder)) = (record, LOGS.get()) {
        // SAFETY: plain call.
        let base = unsafe { GetModuleHandleW(None) }.map_or(0, |m| m.0 as usize);
        let place = (r.ExceptionAddress as usize).wrapping_sub(base);
        logs::note(folder, true, &format!("What: exception {:#010x}\nWhere: program start + {place:#x}\n", r.ExceptionCode.0));
    }
    0
}

pub fn started_at_login() -> bool {
    false
}

pub type MainMenu = ();
pub fn main_menu() -> MainMenu {}

pub fn allow_front(pid: u32) {
    // SAFETY: plain call.
    let _ = unsafe { AllowSetForegroundWindow(pid) };
}

// ---- the system ----------------------------------------------------------------------------------

pub fn version() -> String {
    let Ok(k) = LOCAL_MACHINE.open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") else { return "Windows".into() };
    let build = k.get_string("CurrentBuildNumber").unwrap_or_default();
    // The registry calls Windows 11 "Windows 10" as well.
    let name = if build.parse::<u32>().is_ok_and(|b| b >= 22_000) { "Windows 11" } else { "Windows" };
    format!("{name} {}, build {build}.{}, {}", k.get_string("DisplayVersion").unwrap_or_default(), k.get_u32("UBR").unwrap_or(0), std::env::consts::ARCH)
}

/// Battery Saver, called Energy Saver in newer versions.
pub fn saves_power() -> bool {
    let mut now = SYSTEM_POWER_STATUS::default();
    // SAFETY: the call fills the structure.
    unsafe { GetSystemPowerStatus(&mut now) }.is_ok() && now.SystemStatusFlag == 1
}

pub fn look() -> Look {
    let mut animation = windows::core::BOOL(1);
    // SAFETY: the call writes one BOOL.
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut animation).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    let accent = CURRENT_USER.open(r"Software\Microsoft\Windows\DWM").and_then(|k| k.get_u32("AccentColor")).ok();
    // Red is in the lowest byte.
    Look { reduced_motion: !animation.as_bool(), accent: accent.map(|c| [c as u8, (c >> 8) as u8, (c >> 16) as u8]) }
}

/// What the tray shows at the scale of the main display.
pub fn tray_pixels() -> u32 {
    // SAFETY: plain call.
    unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as u32
}

pub fn page(p: Page) -> &'static str {
    match p {
        Page::Microphone => "ms-settings:privacy-microphone",
        Page::Sound => "ms-settings:sound",
        Page::Login => "ms-settings:startupapps",
        Page::Cable => cable::PAGE,
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Without a grace period Windows does not force anything: programs with unsaved work can object.
pub fn restart_computer() -> Result<(), String> {
    let done = Command::new(system_folder().join("shutdown.exe")).args(["/r", "/t", "0"]).creation_flags(CREATE_NO_WINDOW).status();
    if done.is_ok_and(|s| s.success()) { Ok(()) } else { Err("Choose Restart in the Start menu.".into()) }
}

/// Windows keeps its reports for itself. Ours come from [`crashed`].
pub fn crash_reports() -> Vec<(SystemTime, PathBuf)> {
    Vec::new()
}

/// Windows slows programs down whose window is minimised or covered, which is how a voice changer lives
/// behind a game. This refuses that for the whole program for as long as it lives.
pub struct FullSpeed(());
impl FullSpeed {
    const ALL: u32 = PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    pub fn begin() -> Self {
        // In control of both, and neither is wanted.
        Self::set(Self::ALL);
        Self(())
    }
    fn set(control: u32) {
        let s = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: control, StateMask: 0 };
        // SAFETY: the structure matches class and size.
        if let Err(e) = unsafe { SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw const s).cast(), size_of_val(&s) as u32) } {
            log::warn!("Windows may slow the app down in the background: {e}");
        }
    }
}
impl Drop for FullSpeed {
    fn drop(&mut self) {
        // Windows decides again.
        Self::set(0);
    }
}

/// Ends the program, after everything has been saved. The usual end lets every library clean up first, and the one that runs
/// the voices may crash then if a thread is still in the middle of loading or computing.
pub fn leave(code: i32) -> ! {
    let _ = std::io::Write::flush(&mut std::io::stdout());
    // SAFETY: ends this program and nothing else.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
    std::process::exit(code)
}

/// Prepares a thread of the voice engine, for [`vc_voice::runtime::Runtime::open`]. Not "Pro Audio" as
/// for the audio threads: Windows drops threads from there that compute for long.
pub fn compute_thread() {
    let high = THREAD_POWER_THROTTLING_STATE { Version: THREAD_POWER_THROTTLING_CURRENT_VERSION, ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 };
    // SAFETY: affects only this thread; the structure matches class and size.
    unsafe {
        let _ = SetThreadInformation(GetCurrentThread(), ThreadPowerThrottling, (&raw const high).cast(), size_of_val(&high) as u32);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
    vc_audio::common::flush_tiny_numbers();
}

// ---- open at login -------------------------------------------------------------------------------

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where the Task Manager writes that the user switched an entry off. Not documented.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub fn opens_at_login() -> bool {
    let entry = CURRENT_USER.open(RUN).is_ok_and(|k| k.get_string(FOLDER).is_ok());
    let off = CURRENT_USER.open(APPROVED).and_then(|k| k.get_bytes(FOLDER)).is_ok_and(|b| b.first().is_some_and(|x| x & 1 == 1));
    entry && !off
}

pub fn open_at_login(on: bool, app: &Path) -> Result<(), String> {
    let failed = |e| {
        log::warn!("login entry: {e}");
        "Windows did not change it. Try it in Settings, under Apps and Startup.".to_string()
    };
    let run = CURRENT_USER.create(RUN).map_err(failed)?;
    // The user's newest choice counts, whatever the Task Manager remembers.
    if let Ok(k) = CURRENT_USER.options().read().write().open(APPROVED) {
        let _ = k.remove_value(FOLDER);
    }
    if on {
        run.set_string(FOLDER, format!("\"{}\" --background", app.display())).map_err(failed)
    } else if run.get_string(FOLDER).is_ok() {
        run.remove_value(FOLDER).map_err(failed)
    } else {
        Ok(())
    }
}

// ---- microphone permission -----------------------------------------------------------------------

pub fn microphone() -> Permission {
    const SWITCH: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
    let read = |root: &Key, path: &str| root.open(path).and_then(|k| k.get_string("Value")).ok();
    let all = [read(LOCAL_MACHINE, SWITCH), read(CURRENT_USER, SWITCH), read(CURRENT_USER, &format!(r"{SWITCH}\NonPackaged"))];
    cable::microphone_allowed(all.each_ref().map(|s| s.as_deref()))
}

/// There is no question to ask yet: Windows has one switch for all desktop programs. When it starts to
/// ask, it does so at the first use of the microphone.
pub fn ask_microphone(out: Arc<Outlet>) {
    out.tell(Fact::Microphone(microphone()));
}

// ---- who listens ---------------------------------------------------------------------------------

/// The apps that record from this device now. `None`: there is no such device, or it cannot be asked.
pub fn listeners(uid: &str) -> Option<Vec<String>> {
    thread_local!(static READY: Cell<bool> = const { Cell::new(false) });
    // SAFETY: COM is used on this thread only, which keeps it until it ends. All objects are released
    // in this function, and the calls take plain values.
    unsafe {
        if !READY.replace(true) {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let manager: IAudioSessionManager2 = all.GetDevice(&HSTRING::from(uid)).ok()?.Activate(CLSCTX_ALL, None).ok()?;
        let sessions = manager.GetSessionEnumerator().ok()?;
        let mut names = Vec::new();
        for i in 0..sessions.GetCount().ok()? {
            let Ok(s) = sessions.GetSession(i) else { continue };
            if s.GetState() != Ok(AudioSessionStateActive) {
                continue;
            }
            let pid = s.cast::<IAudioSessionControl2>().and_then(|s| s.GetProcessId()).unwrap_or(0);
            if pid != std::process::id() {
                let name = program_of(pid).unwrap_or_else(|| "Another app".into());
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names.sort();
        Some(names)
    }
}

/// `Discord` for a process of Discord.exe.
fn program_of(pid: u32) -> Option<String> {
    let (mut buffer, mut n) = ([0u16; 1024], 1024);
    // SAFETY: the size belongs to the buffer, and the handle is closed once.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let done = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut n);
        let _ = CloseHandle(process);
        done.ok()?;
    }
    let path = PathBuf::from(String::from_utf16_lossy(&buffer[..n as usize]));
    Some(path.file_stem()?.to_string_lossy().into_owned())
}

// ---- the virtual microphone ----------------------------------------------------------------------

pub struct Installer {
    pub backend: Arc<dyn Backend>,
    /// Only macOS has a driver of our own.
    #[expect(dead_code)]
    pub driver: Option<PathBuf>,
    /// The package of VB-CABLE, if the user has it already.
    pub package: Option<PathBuf>,
}

fn run(l: cable::Line) -> Result<(), Option<i32>> {
    match Command::new(l.program).args(l.args).creation_flags(CREATE_NO_WINDOW).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => {
            log::warn!("loading VB-CABLE: {:?} {}", o.status.code(), String::from_utf8_lossy(&o.stderr));
            Err(o.status.code())
        }
        Err(e) => {
            log::warn!("loading VB-CABLE: {e}");
            Err(None)
        }
    }
}

/// Who signed this file, according to a certificate that Windows trusts and that nobody revoked.
fn publisher(path: &Path, file: &File) -> Option<String> {
    let name = wide(path);
    let mut info = WINTRUST_FILE_INFO { cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: PCWSTR(name.as_ptr()), hFile: HANDLE(file.as_raw_handle()), ..Default::default() };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32, dwUIChoice: WTD_UI_NONE, fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN, dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info }, dwStateAction: WTD_STATEACTION_VERIFY, ..Default::default()
    };
    let (none, mut action) = (Default::default(), WINTRUST_ACTION_GENERIC_VERIFY_V2);
    // SAFETY: `data` and what it points to live until the state is closed at the end; the pointers read
    // in between belong to that state and are checked.
    unsafe {
        let trusted = WinVerifyTrust(none, &mut action, (&raw mut data).cast()) == 0;
        let signer = || {
            let state = WTHelperProvDataFromStateData(data.hWVTStateData);
            let signer = WTHelperGetProvSignerFromChain(state.as_mut()?, 0, false, 0).as_ref()?;
            let leaf = signer.pasCertChain.as_ref()?;
            let mut text = [0u16; 256];
            let n = CertGetNameStringW(leaf.pCert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut text)) as usize;
            Some(String::from_utf16_lossy(&text[..n.saturating_sub(1)]))
        };
        let name = if trusted { signer() } else { None };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(none, &mut action, (&raw mut data).cast());
        name
    }
}

/// The entry of VB-CABLE in the list of installed programs: its setup, if the entry names it.
fn registered() -> Option<Option<PathBuf>> {
    [r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"].iter().find_map(|path| {
        let list = LOCAL_MACHINE.open(path).ok()?;
        list.keys().ok()?.find_map(|k| {
            let get = |name: &str| list.open(&k).and_then(|e| e.get_string(name)).unwrap_or_default();
            cable::is_installed_entry(&k, &get("DisplayName")).then(|| cable::setup_in(&get("UninstallString")))
        })
    })
}

impl Installer {
    /// The setup program: loaded, or taken from the package that the user chose.
    fn setup(&self, step: &mut dyn FnMut(Step)) -> Result<PathBuf, Stop> {
        let failed = |why: &str| Stop::Failed(why.into());
        let folder = std::env::temp_dir().join(format!("{ID}-cable"));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).map_err(|_| failed("The file could not be saved. Is the disk full?"))?;
        let package = match &self.package {
            Some(p) if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) => return Ok(p.clone()),
            Some(p) => p.clone(),
            None => {
                step(Step::Download);
                let zip = folder.join("cable.zip");
                run(cable::fetch(&system_folder(), &zip)).map_err(|code| Stop::Failed(cable::fetch_error(code)))?;
                zip
            }
        };
        run(cable::unpack(&system_folder(), &package, &folder)).map_err(|_| failed("This package cannot be opened. Get a new one from VB-Audio's page."))?;
        let files: Vec<String> = fs::read_dir(&folder).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        // An x64 program on an ARM computer sees itself on x64, so ask for the real thing.
        let arm = std::env::var("PROCESSOR_ARCHITEW6432").or(std::env::var("PROCESSOR_ARCHITECTURE")).is_ok_and(|a| a.eq_ignore_ascii_case("ARM64"));
        let setup = cable::setup_among(files.iter().map(String::as_str), arm);
        setup.map(|f| folder.join(f)).ok_or_else(|| failed("This package does not contain the setup of VB-CABLE."))
    }

    /// Starts the setup if it is genuine, and waits until the microphone is there, or gone, or the setup is closed.
    fn run(&mut self, setup: &Path, step: &mut dyn FnMut(Step), there: bool) -> Result<(), Stop> {
        // While this is open, nobody can exchange the file between the check and the start.
        let held = OpenOptions::new().read(true).share_mode(1).open(setup).map_err(|_| Stop::Failed("The setup of VB-CABLE cannot be read.".into()))?;
        match publisher(setup, &held) {
            Some(name) if cable::is_genuine(&name) => {}
            Some(name) => return Err(Stop::Failed(format!("This file is from {name}, not from VB-Audio. It was not started. Get VB-CABLE from its page and install it there."))),
            None => return Err(Stop::Failed("Windows cannot confirm that this file is from VB-Audio. It was not started. Get VB-CABLE from its page and install it there.".into())),
        }
        step(Step::YourTurn);
        let process = self.start(setup)?;
        // The microphone may come or go while the setup still shows its last message.
        // SAFETY: the handle is ours and closed once.
        while !process.is_invalid() && unsafe { WaitForSingleObject(process, 1000) } != WAIT_OBJECT_0 && self.present() != there {}
        let _ = unsafe { CloseHandle(process) };
        Ok(())
    }

    /// Starts it as administrator. Windows asks the user and shows the publisher once more.
    fn start(&self, setup: &Path) -> Result<HANDLE, Stop> {
        let (file, folder) = (wide(setup), wide(setup.parent().unwrap_or(setup)));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_NOCLOSEPROCESS, lpVerb: w!("runas"), lpFile: PCWSTR(file.as_ptr()), lpDirectory: PCWSTR(folder.as_ptr()),
            nShow: SW_SHOWNORMAL.0, ..Default::default()
        };
        // SAFETY: the structure and its strings live until the call returns.
        match unsafe { ShellExecuteExW(&mut info) } {
            Ok(()) => Ok(info.hProcess),
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Err(Stop::Cancelled),
            Err(e) => {
                log::warn!("the setup of VB-CABLE does not start: {e}");
                Err(Stop::Failed("Windows did not start the setup of VB-CABLE.".into()))
            }
        }
    }
}

impl System for Installer {
    fn install(&mut self, step: &mut dyn FnMut(Step)) -> Result<(), Stop> {
        let setup = self.setup(step)?;
        step(Step::Check);
        self.run(&setup, step, true)?;
        if self.present() || registered().is_some() {
            Ok(())
        } else {
            Err(Stop::Failed("VB-CABLE is not installed yet. Choose \"Install Driver\" in its setup window.".into()))
        }
    }
    /// Its own setup removes it, too. The core sees when the device is gone.
    fn remove(&mut self) -> Result<(), Stop> {
        if let Some(Some(setup)) = registered() && setup.is_file() {
            return self.run(&setup, &mut |_| {}, false);
        }
        match opener::open("ms-settings:appsfeatures") {
            Ok(()) => Err(Stop::Cancelled),
            Err(_) => Err(Stop::Failed("Remove VB-CABLE in Settings, under Apps.".into())),
        }
    }
    /// Restarting the sound service needs an administrator and cuts off every call. A restart of the
    /// computer is what VB-Audio asks for anyway.
    fn restart_audio(&mut self) -> Result<(), Stop> {
        Err(Stop::Failed(format!("Restart the computer. {NAME} finds the microphone afterwards.")))
    }
    fn present(&mut self) -> bool {
        self.backend.cables().is_ok_and(|c| c.iter().any(|c| c.known))
    }
    fn defaults(&mut self) -> [Option<String>; 2] {
        let name = |d| self.backend.default_device(d).ok().flatten().and_then(|uid| self.backend.device(&uid).ok()).map(|i| i.name);
        [name(Direction::Output), name(Direction::Input)]
    }
    fn driver(&mut self) -> Option<Fact> {
        None
    }
    fn wait(&mut self, d: Duration) {
        std::thread::sleep(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SendMessageW, WM_QUERYENDSESSION};

    #[test]
    fn the_system_answers() {
        println!("{}; tray {} pixels; {:?}; microphone {:?}", version(), tray_pixels(), look(), microphone());
        assert!(version().starts_with("Windows") && version().contains(", build 2"));
        assert!((16..=64).contains(&tray_pixels()));
        for program in ["curl.exe", "tar.exe", "shutdown.exe"] {
            assert!(system_folder().join(program).is_file(), "{program}");
        }
        // Neither may fail on a thread that is new to it.
        std::thread::spawn(compute_thread).join().unwrap();
        drop(FullSpeed::begin());
        assert_eq!(listeners("no such device"), None);
    }

    #[test]
    fn programs_are_known_by_name() {
        let own = std::env::current_exe().unwrap();
        assert_eq!(program_of(std::process::id()).as_deref(), own.file_stem().unwrap().to_str());
        assert_eq!(program_of(0), None);
    }

    #[test]
    fn a_program_without_a_signature_has_no_publisher() {
        let own = std::env::current_exe().unwrap();
        assert_eq!(publisher(&own, &File::open(&own).unwrap()), None);
    }

    /// The installer and a computer that shuts down.
    #[test]
    fn the_app_ends_when_it_is_asked_from_outside() {
        let (out, asked) = (Arc::new(Outlet::default()), Arc::new(Mutex::new(0)));
        let count = asked.clone();
        out.connect(|_| {}, move |w| *count.lock().unwrap() += i32::from(w == Window::Quit));
        open_door(&out);
        let class = HSTRING::from(ID);
        // SAFETY: plain calls.
        let find = || unsafe { FindWindowW(&class, None) }.ok();
        let window = (0..500).find_map(|_| find().or_else(|| { std::thread::sleep(Duration::from_millis(10)); None })).expect("a window to talk to");
        let say = |message, w| unsafe { SendMessageW(window, message, Some(WPARAM(w)), Some(LPARAM(0))) };
        assert_eq!(say(WM_QUERYENDSESSION, 0).0, 1, "nobody holds the computer up");
        say(WM_ENDSESSION, 0);
        assert_eq!(*asked.lock().unwrap(), 0, "the shutdown was called off");
        say(WM_CLOSE, 0);
        assert_eq!(*asked.lock().unwrap(), 1);
        say(WM_ENDSESSION, 1);
        assert_eq!(*asked.lock().unwrap(), 2);
    }

    /// What `docs/platform.md` could not know: whose name is in the certificate of today's package.
    #[test]
    #[ignore = "loads VB-CABLE's package from vb-audio.com and only looks at it"]
    fn the_real_package_is_genuine() {
        let installer = Installer { backend: Arc::new(vc_audio::NativeBackend::new()), driver: None, package: None };
        let setup = installer.setup(&mut |step| println!("{}", step.line())).unwrap();
        let name = publisher(&setup, &File::open(&setup).unwrap());
        println!("{} is signed by {name:?}", setup.file_name().unwrap().to_string_lossy());
        assert!(cable::is_genuine(&name.expect("a signature that Windows trusts")));
    }

    /// After its own setup has run: the app must see it, and know how to remove it.
    #[test]
    #[ignore = "wants a computer with VB-CABLE"]
    fn an_installed_cable_is_known() {
        let mut installer = Installer { backend: Arc::new(vc_audio::NativeBackend::new()), driver: None, package: None };
        println!("in the list of apps: {:?}; seen as a device: {}; defaults {:?}", registered(), installer.present(), installer.defaults());
        let setup = registered().expect("an entry in the list of apps").expect("the setup in that entry");
        assert!(setup.is_file() && cable::is_genuine(&publisher(&setup, &File::open(&setup).unwrap()).unwrap()));
    }

    #[test]
    #[ignore = "writes the login entry of this user and takes it away again"]
    fn the_login_entry() {
        assert!(!opens_at_login(), "there is one already");
        let app = Path::new(r"C:\Program Files\a b\voice-changer.exe");
        open_at_login(true, app).unwrap();
        assert!(opens_at_login());
        assert_eq!(CURRENT_USER.open(RUN).unwrap().get_string(FOLDER).unwrap(), format!("\"{}\" --background", app.display()));
        open_at_login(false, app).unwrap();
        open_at_login(false, app).unwrap();
        assert!(!opens_at_login());
    }
}
